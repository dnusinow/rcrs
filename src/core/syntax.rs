#[path = "syntax/layout.rs"]
mod layout;

// Used by the source formatter; ordinary parsing skips layout capture.
use layout::{Capture, HereDocument, PartKind, SimplePart, Stage, Statement};
#[allow(unused_imports)]
pub(super) use layout::{FormatParse, Group, GroupKind, SliceKind, SourceSlice, parse_for_format};

use std::{collections::HashSet, fmt, ops::Range};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dialect {
    #[default]
    Plan9Port,
    Rakitzis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub span: Range<usize>,
    pub message: String,
    incomplete: bool,
    syntax_context: Option<(usize, String)>,
}

impl SyntaxError {
    pub fn new(span: Range<usize>, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            incomplete: false,
            syntax_context: None,
        }
    }

    fn incomplete(offset: usize, message: impl Into<String>) -> Self {
        let mut error = Self::new(offset..offset, message);
        error.incomplete = true;
        error
    }

    pub fn is_incomplete(&self) -> bool {
        self.incomplete
    }

    pub fn syntax_context(&self) -> Option<(usize, &str)> {
        self.syntax_context
            .as_ref()
            .map(|(line, token)| (*line, token.as_str()))
    }

    pub fn rakitzis_message(&self, interactive: bool) -> String {
        match (&self.syntax_context, interactive) {
            (Some(_), true) => "syntax error".to_owned(),
            (Some((line, token)), false) => format!("line {line}: syntax error near {token}"),
            (None, _) => self.message.clone(),
        }
    }
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.span.is_empty() {
            write!(output, "{}", self.message)
        } else {
            write!(output, "byte {}: {}", self.span.start + 1, self.message)
        }
    }
}

impl std::error::Error for SyntaxError {}

pub fn display_text(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for chunk in bytes.utf8_chunks() {
        for ch in chunk.valid().chars() {
            match ch {
                '\n' => text.push_str("\\n"),
                '\r' => text.push_str("\\r"),
                '\t' => text.push_str("\\t"),
                ch if ch.is_control() && ch.is_ascii() => {
                    write!(text, "\\x{:02x}", u32::from(ch)).expect("writing to String");
                }
                ch if ch.is_control() => {
                    write!(text, "\\u{{{:x}}}", u32::from(ch)).expect("writing to String");
                }
                ch => text.push(ch),
            }
        }
        for byte in chunk.invalid() {
            write!(text, "\\x{byte:02x}").expect("writing to String");
        }
    }
    text
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Word(Vec<u8>, bool),
    Unpack(UnpackMode),
    Op(Op),
    Redirect(Redirect),
    Pipe(i32, i32),
    DataPipe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnpackMode {
    OneLevel,
    Recursive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Newline,
    Semi,
    Background,
    And,
    Or,
    LeftBrace,
    RightBrace,
    LeftParen,
    RightParen,
    Comma,
    Colon,
    Eq,
    Concat,
    Var,
    Count,
    Join,
    Substitute,
    SplitSubstitute,
    Not,
    Subshell,
    Match,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redirect {
    pub kind: RedirectKind,
    pub fd: i32,
    pub source: Option<i32>,
    pub here: Option<(Vec<u8>, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectKind {
    Read,
    Write,
    Append,
    ReadWrite,
    Here,
    HereString,
    Dup,
    Close,
}

impl RedirectKind {
    pub fn input(self) -> bool {
        matches!(
            self,
            Self::Read | Self::ReadWrite | Self::Here | Self::HereString
        )
    }
}

pub fn lex(source: &[u8], dialect: Dialect) -> Result<Vec<Token>, SyntaxError> {
    lex_with_data(source, dialect, false)
}

pub fn lex_with_data(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<Vec<Token>, SyntaxError> {
    if structured_data && (source.contains(&b',') || source.windows(2).any(|bytes| bytes == b"{{"))
    {
        let parsed = parse_source(source, dialect, true, SourceMode::Tokens, None);
        if let Some(error) = parsed.lex_errors.into_iter().next() {
            return Err(error);
        }
        return Ok(parsed.tokens);
    }
    let mut tokens = Vec::new();
    lex_into(
        source,
        dialect,
        structured_data,
        false,
        &mut tokens,
        None,
        &HashSet::new(),
        &HashSet::new(),
        0,
        None,
    )?;
    Ok(tokens)
}

/// A double-brace candidate is a collection until the parser establishes
/// that it starts adjacent ordinary command groups. At a collection's own
/// depth punctuation separates expressions; embedded rc syntax lexes normally.
struct CollectionDepth {
    nesting: usize,
    path: bool,
}

struct ProfileCapture<'a, 'b> {
    scan: ProfileScanner<'a>,
    blocks: &'b mut Vec<ProfileDeclaration>,
}

#[allow(clippy::too_many_arguments)]
fn lex_into(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
    legacy_collections: bool,
    tokens: &mut Vec<Token>,
    mut profile_capture: Option<ProfileCapture<'_, '_>>,
    ordinary_braces: &HashSet<usize>,
    path_parens: &HashSet<usize>,
    source_offset: usize,
    mut capture: Option<&mut Capture>,
) -> Result<(), SyntaxError> {
    let mut here: Vec<usize> = Vec::new();
    let mut i = 0;
    let mut var = false;
    let mut nesting = 0usize;
    let mut collections: Vec<CollectionDepth> = Vec::new();
    while i < source.len() {
        let start = i;
        let ch = source[i];
        i += 1;
        let next = source.get(i).copied();
        let after_var = std::mem::take(&mut var);
        if let Some(profile) = &mut profile_capture
            && nesting == 0
            && ch == b'{'
            && next == Some(b'{')
            && let Some(command) = profile_prefix(tokens)
        {
            // Native document punctuation (such as $, <, and |) is literal.
            // Keep its span as one opaque argument for the rc parser to check
            // the surrounding statement.
            let length = (profile.scan)(&source[start..]).map_err(|error| {
                SyntaxError::new(start..i + 1, format!("config preferences: {error}"))
            })?;
            i = start + length;
            profile.blocks.push((command..i, start..i));
            tokens.push(Token {
                kind: TokenKind::Word(Vec::new(), true),
                // The interior starts beyond the preceding command word,
                // even when the opening braces immediately follow it.
                span: start + 1..i,
            });
            continue;
        }
        let collection = collections.last().filter(|level| level.nesting == nesting);
        let collection_punctuation = collection.is_some();
        let collection_colon =
            collection_punctuation && collection.is_some_and(|level| !level.path);
        if structured_data
            && !legacy_collections
            && ch == b'{'
            && next == Some(b'{')
            && !ordinary_braces.contains(&(source_offset + start))
        {
            tokens.push(Token {
                kind: TokenKind::Op(Op::LeftBrace),
                span: start..i,
            });
            tokens.push(Token {
                kind: TokenKind::Op(Op::LeftBrace),
                span: i..i + 1,
            });
            i += 1;
            nesting += 2;
            collections.push(CollectionDepth {
                nesting,
                path: false,
            });
            continue;
        }
        // The passive profile migration parser must classify executable v1
        // source without changing that source or admitting it in native mode.
        if legacy_collections
            && source[start..].starts_with(b"words{")
            && starts_shell_word(tokens, start)
        {
            i = start + b"words".len();
            tokens.push(Token {
                kind: TokenKind::Unpack(UnpackMode::Recursive),
                span: start..i,
            });
            continue;
        }
        if structured_data && !legacy_collections && starts_shell_word(tokens, start) {
            let unpack = if source[start..].starts_with(b"**{") {
                Some((UnpackMode::Recursive, 2))
            } else if source[start..].starts_with(b"*{") {
                Some((UnpackMode::OneLevel, 1))
            } else {
                None
            };
            if let Some((mode, length)) = unpack {
                i = start + length;
                tokens.push(Token {
                    kind: TokenKind::Unpack(mode),
                    span: start..i,
                });
                // The opening brace belongs to unpack even when the operand
                // starts immediately with its own double-brace collection.
                tokens.push(Token {
                    kind: TokenKind::Op(Op::LeftBrace),
                    span: i..i + 1,
                });
                i += 1;
                nesting += 1;
                continue;
            }
        }
        let op = match ch {
            0 => return Err(SyntaxError::new(start..i, "NUL in source")),
            b' ' | b'\t' | b'\r' => continue,
            b'\\' if next == Some(b'\n') => {
                i += 1;
                if i == source.len() {
                    return Err(SyntaxError::incomplete(
                        i,
                        "escaped newline requires more input",
                    ));
                }
                if let Some(capture) = &mut capture {
                    capture.trivia.push(SourceSlice {
                        span: start..i,
                        kind: SliceKind::Continuation,
                    });
                }
                continue;
            }
            b'#' => {
                while i < source.len() && source[i] != b'\n' {
                    i += 1;
                }
                if let Some(capture) = &mut capture {
                    let end = if source.get(i) == Some(&b'\n') && source[i - 1] == b'\r' {
                        i - 1
                    } else {
                        i
                    };
                    capture.trivia.push(SourceSlice {
                        span: start..end,
                        kind: SliceKind::Comment,
                    });
                }
                continue;
            }
            b'\n' => {
                let newline = i;
                for redirect in here.drain(..) {
                    let marker = here_marker(tokens, redirect)?;
                    let body_start = i;
                    let body_end = loop {
                        if i >= source.len() {
                            return Err(SyntaxError::incomplete(i, "heredoc incomplete"));
                        }
                        let line_start = i;
                        let end = source[i..]
                            .iter()
                            .position(|byte| *byte == b'\n')
                            .map_or(source.len(), |offset| i + offset);
                        i = end.saturating_add(1).min(source.len());
                        if source[line_start..end] == marker.0 {
                            break line_start;
                        }
                    };
                    if let Some(capture) = &mut capture {
                        capture.here_documents.push(HereDocument {
                            redirect: tokens[redirect].span.clone(),
                            delimiter: tokens[redirect + 1].span.clone(),
                            newline: (start - usize::from(start > 0 && source[start - 1] == b'\r'))
                                ..newline,
                            body: body_start..body_end,
                            terminator: body_end..i,
                        });
                    }
                    if let TokenKind::Redirect(redirect) = &mut tokens[redirect].kind {
                        redirect.here = Some((source[body_start..body_end].to_vec(), marker.1));
                    }
                }
                tokens.push(Token {
                    kind: TokenKind::Op(Op::Newline),
                    span: start..newline,
                });
                continue;
            }
            b',' if collection_punctuation => Op::Comma,
            b':' if collection_colon => Op::Colon,
            b';' => Op::Semi,
            b'&' if next == Some(b'&') => {
                i += 1;
                Op::And
            }
            b'&' => Op::Background,
            b'|' if next == Some(b'|') => {
                i += 1;
                Op::Or
            }
            b'|' if structured_data && next == Some(b'>') => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::DataPipe,
                    span: start..i,
                });
                continue;
            }
            b'{' => Op::LeftBrace,
            b'}' => Op::RightBrace,
            b'(' => Op::LeftParen,
            b')' => Op::RightParen,
            b'=' => Op::Eq,
            b'^' => Op::Concat,
            b'!' => Op::Not,
            b'@' => Op::Subshell,
            b'~' if !(structured_data
                && starts_shell_word(tokens, start)
                && (next == Some(b'/')
                    || tokens.last().is_some_and(|token| {
                        matches!(
                            &token.kind,
                            TokenKind::Redirect(redirect) if redirect.kind == RedirectKind::Here
                        )
                    }))) =>
            {
                Op::Match
            }
            b'$' => {
                var = true;
                match next {
                    Some(b'#') => {
                        i += 1;
                        Op::Count
                    }
                    Some(b'"') => {
                        i += 1;
                        Op::Join
                    }
                    Some(b'^') if dialect == Dialect::Rakitzis => {
                        i += 1;
                        Op::Join
                    }
                    _ => Op::Var,
                }
            }
            b'`' if next == Some(b'`') => {
                i += 1;
                Op::SplitSubstitute
            }
            b'`' => Op::Substitute,
            b'\'' | b'"' if ch == b'\'' || structured_data => {
                let mut word = Vec::new();
                loop {
                    let Some(&byte) = source.get(i) else {
                        return Err(SyntaxError::incomplete(
                            i,
                            if dialect == Dialect::Rakitzis {
                                "eof in quoted string"
                            } else {
                                "unclosed quote"
                            },
                        ));
                    };
                    i += 1;
                    if byte == ch {
                        if source.get(i) != Some(&ch) {
                            break;
                        }
                        i += 1;
                    }
                    word.push(byte);
                }
                tokens.push(Token {
                    kind: TokenKind::Word(word, true),
                    span: start..i,
                });
                continue;
            }
            b'<' | b'>' | b'|' => {
                let mut kind = match (ch, next) {
                    (b'<', Some(b'<')) => {
                        i += 1;
                        if structured_data && source.get(i) == Some(&b'<') {
                            return Err(SyntaxError::new(
                                start..i + 1,
                                "here strings require classic Rakitzis rc compatibility",
                            ));
                        }
                        if dialect == Dialect::Rakitzis && source.get(i) == Some(&b'<') {
                            i += 1;
                            RedirectKind::HereString
                        } else {
                            RedirectKind::Here
                        }
                    }
                    (b'<', Some(b'>')) => {
                        i += 1;
                        RedirectKind::ReadWrite
                    }
                    (b'>', Some(b'>')) => {
                        i += 1;
                        RedirectKind::Append
                    }
                    (b'<', _) => RedirectKind::Read,
                    _ => RedirectKind::Write,
                };
                let default = i32::from(!kind.input());
                let mut fd = default;
                let mut from = None;
                if source.get(i) == Some(&b'[') {
                    i += 1;
                    fd = descriptor(source, &mut i, "expected digit after '['")?;
                    if source.get(i) == Some(&b'=') {
                        i += 1;
                        if source.get(i) == Some(&b']') && ch != b'|' {
                            kind = RedirectKind::Close;
                        } else {
                            let message = if source.get(i) == Some(&b']') {
                                "expected digit after '='"
                            } else {
                                "expected digit or ']' after '='"
                            };
                            from = Some(descriptor(source, &mut i, message)?);
                            kind = RedirectKind::Dup;
                        }
                        delimiter(source, &mut i, b']', "expected ']' after digit")?;
                    } else {
                        delimiter(source, &mut i, b']', "expected '=' or ']' after digit")?;
                    }
                }
                let kind = if ch == b'|' {
                    match (dialect, from) {
                        (Dialect::Plan9Port, Some(other)) => TokenKind::Pipe(other, fd),
                        _ => TokenKind::Pipe(fd, from.unwrap_or(0)),
                    }
                } else {
                    if kind == RedirectKind::Here {
                        here.push(tokens.len());
                    }
                    TokenKind::Redirect(Redirect {
                        kind,
                        fd,
                        source: from,
                        here: None,
                    })
                };
                tokens.push(Token {
                    kind,
                    span: start..i,
                });
                continue;
            }
            _ => {
                while i < source.len()
                    && if after_var && var_byte(ch) {
                        var_byte(source[i])
                    } else {
                        !word_delimiter(source[i])
                            && !(structured_data && source[i] == b'"')
                            && !(collection_punctuation && source[i] == b',')
                            && !(collection_colon && source[i] == b':')
                            && !(source[i] == b'\\' && source.get(i + 1) == Some(&b'\n'))
                    }
                {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Word(source[start..i].to_vec(), false),
                    span: start..i,
                });
                continue;
            }
        };
        match op {
            Op::LeftBrace | Op::LeftParen => {
                nesting += 1;
                if op == Op::LeftParen && path_parens.contains(&(source_offset + start)) {
                    collections.push(CollectionDepth {
                        nesting,
                        path: true,
                    });
                }
            }
            Op::RightBrace | Op::RightParen => {
                nesting = nesting.saturating_sub(1);
                if collections
                    .last()
                    .is_some_and(|level| level.nesting > nesting)
                {
                    collections.pop();
                }
            }
            _ => {}
        }
        tokens.push(Token {
            kind: TokenKind::Op(op),
            span: start..i,
        });
    }
    if let Some(redirect) = here.first().copied() {
        if tokens.get(redirect + 1).is_some() {
            here_marker(tokens, redirect)?;
        }
        return Err(SyntaxError::incomplete(source.len(), "heredoc incomplete"));
    }
    Ok(())
}

fn profile_prefix(tokens: &[Token]) -> Option<usize> {
    let [prior @ .., command, subcommand] = tokens else {
        return None;
    };
    if !matches!(&command.kind, TokenKind::Word(word, false) if word == b"config")
        || !matches!(&subcommand.kind, TokenKind::Word(word, false) if word == b"preferences")
        || !prior.last().is_none_or(|token| {
            matches!(
                token.kind,
                TokenKind::Op(Op::Newline | Op::Semi | Op::Background)
            )
        })
    {
        return None;
    }
    Some(command.span.start)
}

fn starts_shell_word(tokens: &[Token], start: usize) -> bool {
    tokens.last().is_none_or(|previous| {
        previous.span.end != start
            || !matches!(
                previous.kind,
                TokenKind::Word(..)
                    | TokenKind::Op(Op::Var | Op::Count | Op::Join | Op::RightBrace)
            )
    })
}

fn descriptor(source: &[u8], i: &mut usize, message: &'static str) -> Result<i32, SyntaxError> {
    let start = *i;
    while source.get(*i).is_some_and(u8::is_ascii_digit) {
        *i += 1;
    }
    if start == *i {
        return Err(scan_error(source, *i, message));
    }
    std::str::from_utf8(&source[start..*i])
        .unwrap()
        .parse()
        .map_err(|_| SyntaxError::new(start..*i, "descriptor too large"))
}

fn delimiter(
    source: &[u8],
    i: &mut usize,
    delimiter: u8,
    message: &'static str,
) -> Result<(), SyntaxError> {
    if source.get(*i) == Some(&delimiter) {
        *i += 1;
        Ok(())
    } else {
        Err(scan_error(source, *i, message))
    }
}

fn scan_error(source: &[u8], index: usize, message: &'static str) -> SyntaxError {
    if index == source.len() {
        SyntaxError::incomplete(index, message)
    } else {
        SyntaxError::new(index..index + 1, message)
    }
}

fn here_marker(tokens: &[Token], redirect: usize) -> Result<(Vec<u8>, bool), SyntaxError> {
    let Some(marker) = tokens.get(redirect + 1) else {
        return Err(SyntaxError::incomplete(
            tokens[redirect].span.end,
            "heredoc incomplete",
        ));
    };
    if let TokenKind::Word(word, quoted) = &marker.kind
        && !tokens.get(redirect + 2).is_some_and(|next| {
            next.span.start == marker.span.end
                && matches!(
                    next.kind,
                    TokenKind::Word(..)
                        | TokenKind::Op(
                            Op::Var | Op::Count | Op::Join | Op::Concat | Op::Substitute
                        )
                )
        })
    {
        Ok((word.clone(), *quoted))
    } else {
        Err(SyntaxError::new(
            0..0,
            "eof-marker not a single literal word",
        ))
    }
}

pub(crate) fn var_byte(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || ch == b'_' || ch == b'*' || ch >= 128
}

fn word_delimiter(ch: u8) -> bool {
    b" \t\r\n;{}()&|^=<>`$'".contains(&ch)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scalar {
    Null,
    Bool(bool),
    Number(String),
}

impl Scalar {
    pub fn as_rcrs_literal(&self) -> &str {
        match self {
            Self::Null => "null",
            Self::Bool(true) => "true",
            Self::Bool(false) => "false",
            Self::Number(number) => number.as_str(),
        }
    }
}

/// Recognize the typed scalar spellings shared by executable structured
/// literals and passive native documents. Other tokens remain strings.
pub fn parse_scalar(token: &str) -> Option<Scalar> {
    match token {
        "null" => Some(Scalar::Null),
        "true" => Some(Scalar::Bool(true)),
        "false" => Some(Scalar::Bool(false)),
        _ if is_json_number(token) => Some(Scalar::Number(token.to_owned())),
        _ => None,
    }
}

fn is_json_number(token: &str) -> bool {
    let bytes = token.as_bytes();
    let mut i = 0;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            i += 1;
            while matches!(bytes.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
        }
        _ => return false,
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let frac_start = i;
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
        if i == frac_start {
            return false;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp_start = i;
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len()
}

#[derive(Clone, Debug)]
pub(crate) struct Word {
    pub span: Range<usize>,
    pub kind: WordKind,
}

#[derive(Clone, Debug)]
pub(crate) enum WordKind {
    Literal(Vec<u8>, bool),
    Home(Vec<u8>),
    Scalar(Scalar),
    Lambda(Box<Command>),
    Unpack(UnpackMode, UnpackOperand),
    List(Vec<Word>),
    Vector(Vec<Word>),
    Dict(Vec<(Word, Word)>),
    Concat(Box<Word>, Box<Word>),
    Variable(Op, Box<Word>, Option<Vec<Subscript>>),
    ResultGroup(Box<Command>),
    Substitute(Option<Box<Word>>, Box<Command>),
    ProcessSubstitute(RedirectKind, Box<Command>),
}

#[derive(Clone, Debug)]
pub(crate) enum Subscript {
    Positions(Vec<Word>),
    Path(Vec<Word>),
}

impl Subscript {
    pub(crate) fn words(&self) -> &[Word] {
        match self {
            Self::Positions(words) | Self::Path(words) => words,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum UnpackOperand {
    Value(Box<Word>),
    Call(Box<Command>),
}

#[derive(Clone, Debug)]
pub(crate) enum Command {
    Simple(Vec<Word>, Vec<(Redirect, Option<Word>)>),
    List(Vec<Command>),
    Assign(Word, Word, Option<Box<Command>>),
    Redirect(Box<Command>, Vec<(Redirect, Option<Word>)>),
    If(Box<Command>, Box<Command>, Option<Box<Command>>),
    IfNot(Box<Command>),
    For(Word, Option<Vec<Word>>, Box<Command>),
    While(Box<Command>, Box<Command>),
    Switch(Word, Vec<Command>),
    Function(Vec<Word>, Option<Box<Command>>, Range<usize>),
    NameFunction(Word, Word, Range<usize>),
    Namespace(Word, Box<Command>),
    Match(Word, Vec<Word>),
    And(Box<Command>, Box<Command>),
    Or(Box<Command>, Box<Command>),
    Pipe(Box<Command>, i32, i32, Box<Command>),
    DataPipe(Box<Command>, Box<Command>),
    Not(Box<Command>),
    Subshell(Box<Command>),
    Background(Box<Command>),
}

pub fn check(source: &[u8], dialect: Dialect) -> Result<(), SyntaxError> {
    check_with_data(source, dialect, false)
}

pub fn check_with_data(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<(), SyntaxError> {
    parse_with_data(source, dialect, structured_data).map(|_| ())
}

/// Locate an optional standalone top-level profile declaration. Both spans
/// are byte offsets: the first covers the command and the second its dictionary.
pub type ProfileDeclaration = (Range<usize>, Range<usize>);

/// Scan a host-specific profile dictionary starting at byte 0, returning its
/// byte length (including closing braces) or a diagnostic string.
pub type ProfileScanner<'a> = &'a dyn Fn(&[u8]) -> Result<usize, String>;

/// Result of probing a source file for a profile declaration, distinguishing a
/// valid syntax tree (even if profile-block placement validation fails) from a
/// lex or parse error.
pub enum ProfileProbe {
    Parsed {
        first_dictionary: Option<Range<usize>>,
        result: Result<Option<ProfileDeclaration>, SyntaxError>,
    },
    SyntaxError(SyntaxError),
}

pub fn profile_declaration_with(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
    scan_dictionary: ProfileScanner<'_>,
) -> Result<Option<ProfileDeclaration>, SyntaxError> {
    validate_profile_declaration(parse_source(
        source,
        dialect,
        structured_data,
        SourceMode::Profile,
        Some(scan_dictionary),
    ))
}

pub fn probe_profile_declaration(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
    legacy_collections: bool,
    scan_dictionary: ProfileScanner<'_>,
) -> ProfileProbe {
    let mode = if legacy_collections {
        SourceMode::LegacyProfile
    } else {
        SourceMode::Profile
    };
    let parsed = parse_source(
        source,
        dialect,
        structured_data,
        mode,
        Some(scan_dictionary),
    );
    if let Some(error) = parsed.lex_errors.into_iter().next() {
        return ProfileProbe::SyntaxError(error);
    }
    let tree = match parsed.tree {
        Ok(tree) => tree,
        Err(error) => return ProfileProbe::SyntaxError(error),
    };
    let first_dictionary = parsed
        .profile_blocks
        .first()
        .map(|(_, dictionary)| dictionary.clone());
    let result = validate_profile_blocks(&tree, &parsed.profile_blocks)
        .map(|()| parsed.profile_blocks.into_iter().next());
    ProfileProbe::Parsed {
        first_dictionary,
        result,
    }
}

fn validate_profile_declaration(
    parsed: ParsedSource,
) -> Result<Option<ProfileDeclaration>, SyntaxError> {
    if let Some(error) = parsed.lex_errors.into_iter().next() {
        return Err(error);
    }
    let tree = parsed.tree?;
    validate_profile_blocks(&tree, &parsed.profile_blocks)?;
    Ok(parsed.profile_blocks.into_iter().next())
}

fn validate_profile_blocks(
    tree: &Command,
    blocks: &[ProfileDeclaration],
) -> Result<(), SyntaxError> {
    let Command::List(commands) = tree else {
        unreachable!()
    };
    for (command, dictionary) in blocks {
        let standalone = commands.iter().any(|node| match node {
            Command::Simple(words, redirects) if redirects.is_empty() => {
                matches!(words.as_slice(), [first, second, argument]
                    if first.span.start == command.start
                    && matches!(&first.kind, WordKind::Literal(word, false) if word == b"config")
                    && matches!(&second.kind, WordKind::Literal(word, false) if word == b"preferences")
                    && argument.span == (dictionary.start + 1..dictionary.end))
            }
            _ => false,
        });
        if !standalone {
            return Err(SyntaxError::new(
                command.clone(),
                "config preferences must be a standalone top-level profile declaration",
            ));
        }
    }
    if let Some((span, _)) = blocks.get(1) {
        return Err(SyntaxError::new(
            span.clone(),
            "duplicate config preferences declaration",
        ));
    }
    Ok(())
}

/// Pipe operator joining two stages in a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StagePipe {
    Data,
    Byte,
}

/// Byte span and completeness of a single pipeline stage in a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelineStage {
    pub index: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub complete: bool,
    pub pipe_before: Option<StagePipe>,
    pub operator_start: Option<usize>,
    pub operator_end: Option<usize>,
}

/// Compute pipeline stage spans for the statement containing `cursor_byte` using
/// the real lexer/parser so quotes, heredocs, blocks, and `lam{...}` bodies never
/// split stages falsely. Also returns the stage index containing `cursor_byte`.
pub fn pipeline_stages(
    source: &str,
    cursor_byte: usize,
    dialect: Dialect,
    structured_data: bool,
) -> (Vec<PipelineStage>, Option<usize>) {
    let cursor = cursor_byte.min(source.len());
    let tokens = tokens_for_analysis(source.as_bytes(), dialect, structured_data);
    if tokens.is_empty() {
        return (Vec::new(), None);
    }

    struct RawStatement {
        tokens: Vec<Token>,
        region_start: usize,
        region_end: usize,
    }

    let mut statements: Vec<RawStatement> = Vec::new();
    let mut current: Vec<Token> = Vec::new();
    let mut region_start = 0usize;
    let mut depth = 0usize;

    for token in tokens {
        let is_sep = depth == 0
            && match &token.kind {
                TokenKind::Op(Op::Semi | Op::Background | Op::And | Op::Or) => true,
                TokenKind::Op(Op::Newline) => {
                    let prev_continues = current
                        .iter()
                        .rev()
                        .find(|t| !matches!(t.kind, TokenKind::Op(Op::Newline)))
                        .is_some_and(|t| {
                            matches!(
                                t.kind,
                                TokenKind::Pipe(..)
                                    | TokenKind::DataPipe
                                    | TokenKind::Op(Op::And | Op::Or | Op::Not | Op::Match)
                            )
                        });
                    !prev_continues
                }
                _ => false,
            };

        if is_sep {
            if current
                .iter()
                .any(|t| !matches!(t.kind, TokenKind::Op(Op::Newline)))
            {
                let end = if matches!(token.kind, TokenKind::Op(Op::Newline)) {
                    token.span.end
                } else {
                    token.span.start
                };
                statements.push(RawStatement {
                    tokens: std::mem::take(&mut current),
                    region_start,
                    region_end: end,
                });
            } else {
                current.clear();
            }
            region_start = token.span.end;
            continue;
        }

        match &token.kind {
            TokenKind::Op(Op::LeftBrace | Op::LeftParen) => depth += 1,
            TokenKind::Op(Op::RightBrace | Op::RightParen) => depth = depth.saturating_sub(1),
            _ => {}
        }
        current.push(token);
    }

    if current
        .iter()
        .any(|t| !matches!(t.kind, TokenKind::Op(Op::Newline)))
    {
        statements.push(RawStatement {
            tokens: current,
            region_start,
            region_end: source.len(),
        });
    }

    if statements.is_empty() {
        return (Vec::new(), None);
    }

    let chosen_index = statements
        .iter()
        .position(|stmt| stmt.region_start <= cursor && cursor <= stmt.region_end)
        .unwrap_or(statements.len() - 1);
    let chosen = &statements[chosen_index];

    let stmt_first = chosen
        .tokens
        .iter()
        .find(|t| !matches!(t.kind, TokenKind::Op(Op::Newline)))
        .map_or(0, |t| t.span.start);
    let stmt_last = chosen
        .tokens
        .iter()
        .rfind(|t| !matches!(t.kind, TokenKind::Op(Op::Newline)))
        .map_or(stmt_first, |t| t.span.end)
        .min(source.len());
    // Include any heredoc body consumed on the newline after this statement.
    let stmt_check_end = statements
        .get(chosen_index + 1)
        .and_then(|next| {
            next.tokens
                .iter()
                .find(|t| !matches!(t.kind, TokenKind::Op(Op::Newline)))
                .map(|t| t.span.start)
        })
        .unwrap_or(source.len())
        .max(stmt_last)
        .min(source.len());
    let check_end = if statements.get(chosen_index + 1).is_some()
        && chosen.region_end < stmt_check_end
        && source.as_bytes().get(chosen.region_end.saturating_sub(1)) != Some(&b'\n')
    {
        chosen.region_end.min(source.len()).max(stmt_last)
    } else {
        stmt_check_end
    };
    let stmt_slice = &source[stmt_first..check_end];
    let whole_complete = check_with_data(stmt_slice.as_bytes(), dialect, structured_data).is_ok();

    struct RawStage {
        first_token: Option<usize>,
        last_token: Option<usize>,
        pipe_before: Option<StagePipe>,
        operator_start: Option<usize>,
        operator_end: Option<usize>,
    }

    let mut raw_stages = vec![RawStage {
        first_token: None,
        last_token: None,
        pipe_before: None,
        operator_start: None,
        operator_end: None,
    }];
    let mut stage_depth = 0usize;

    for token in &chosen.tokens {
        if stage_depth == 0 && matches!(token.kind, TokenKind::Pipe(..) | TokenKind::DataPipe) {
            let pipe = match token.kind {
                TokenKind::DataPipe => StagePipe::Data,
                TokenKind::Pipe(..) => StagePipe::Byte,
                _ => unreachable!(),
            };
            raw_stages.push(RawStage {
                first_token: None,
                last_token: None,
                pipe_before: Some(pipe),
                operator_start: Some(token.span.start),
                operator_end: Some(token.span.end),
            });
            continue;
        }
        match &token.kind {
            TokenKind::Op(Op::LeftBrace | Op::LeftParen) => stage_depth += 1,
            TokenKind::Op(Op::RightBrace | Op::RightParen) => {
                stage_depth = stage_depth.saturating_sub(1);
            }
            _ => {}
        }
        if !matches!(token.kind, TokenKind::Op(Op::Newline)) {
            let current_stage = raw_stages.last_mut().expect("stage exists");
            if current_stage.first_token.is_none() {
                current_stage.first_token = Some(token.span.start);
            }
            current_stage.last_token = Some(token.span.end.min(source.len()));
        }
    }

    let mut stages = Vec::with_capacity(raw_stages.len());
    for (index, raw) in raw_stages.iter().enumerate() {
        let (start_byte, end_byte, non_empty) = match (raw.first_token, raw.last_token) {
            (Some(start), Some(end)) => (start, end, true),
            _ => {
                let anchor = raw
                    .operator_end
                    .map(|end| {
                        let rest = &source[end.min(source.len())..];
                        let ws = rest
                            .bytes()
                            .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                            .count();
                        (end + ws).min(source.len())
                    })
                    .unwrap_or(source.len());
                (anchor, anchor, false)
            }
        };
        let complete = if !non_empty {
            false
        } else if whole_complete {
            true
        } else {
            source.get(start_byte..end_byte).is_some_and(|slice| {
                check_with_data(slice.as_bytes(), dialect, structured_data).is_ok()
            })
        };
        stages.push(PipelineStage {
            index,
            start_byte,
            end_byte,
            complete,
            pipe_before: raw.pipe_before,
            operator_start: raw.operator_start,
            operator_end: raw.operator_end,
        });
    }

    let stage_index = stages
        .iter()
        .rposition(|stage| stage.operator_end.is_none_or(|end| cursor >= end))
        .or(Some(0));

    (stages, stage_index)
}

/// Extract and validate a complete, finite native `|>` prefix through the stage
/// containing `cursor_byte`. Rejects classic mode, incomplete prefixes, byte
/// pipes, I/O redirections, and compound/control-flow commands.
pub fn inspectable_data_pipeline_prefix(
    source: &str,
    cursor_byte: usize,
    dialect: Dialect,
    structured_data: bool,
) -> Result<(String, usize), String> {
    if !structured_data {
        return Err("inspect-through-cursor requires native structured-data mode".into());
    }
    let (stages, stage_index) = pipeline_stages(source, cursor_byte, dialect, true);
    let Some(idx) = stage_index else {
        return Err("no pipeline stage at cursor".into());
    };
    if stages.is_empty() {
        return Err("no pipeline stage at cursor".into());
    }
    for stage in &stages[..=idx] {
        if !stage.complete {
            return Err(format!("stage {} is incomplete", stage.index));
        }
        if stage.pipe_before == Some(StagePipe::Byte) {
            return Err(
                "inspect-through-cursor supports finite native |> pipelines only (byte pipe '|' is not supported)"
                    .into(),
            );
        }
    }
    let prefix = source
        .get(stages[0].start_byte..stages[idx].end_byte)
        .ok_or_else(|| "invalid stage byte range".to_owned())?;
    let parsed = parse_with_data(prefix.as_bytes(), dialect, true)
        .map_err(|error| format!("prefix is not a valid pipeline: {error}"))?;
    let Command::List(commands) = parsed else {
        return Err("inspect-through-cursor supports finite native |> pipelines only".into());
    };
    let [single] = commands.as_slice() else {
        return Err("inspect-through-cursor supports a single pipeline statement".into());
    };
    validate_native_data_pipeline(single)?;
    Ok((prefix.to_owned(), idx))
}

fn validate_native_data_pipeline(command: &Command) -> Result<(), String> {
    match command {
        Command::Simple(words, redirects) => {
            if words.is_empty() {
                return Err("pipeline stage has no command".into());
            }
            if !redirects.is_empty() {
                return Err(
                    "inspect-through-cursor does not run stages with I/O redirections".into(),
                );
            }
            Ok(())
        }
        Command::DataPipe(left, right) => {
            validate_native_data_pipeline(left)?;
            validate_native_data_pipeline(right)
        }
        Command::Pipe(..) => Err(
            "inspect-through-cursor supports finite native |> pipelines only (byte pipe '|' is not supported)"
                .into(),
        ),
        _ => Err(
            "inspect-through-cursor supports finite native |> pipelines of simple commands only"
                .into(),
        ),
    }
}

/// Find the last argument's original spelling without evaluating a history entry.
pub fn last_argument(source: &str, dialect: Dialect, structured_data: bool) -> Option<&str> {
    fn argument(command: &Command) -> Option<&Word> {
        match command {
            Command::Simple(words, _) if words.len() > 1 => words.last(),
            Command::List(commands) => commands.iter().rev().find_map(argument),
            Command::And(left, right)
            | Command::Or(left, right)
            | Command::Pipe(left, _, _, right)
            | Command::DataPipe(left, right) => argument(right).or_else(|| argument(left)),
            Command::Assign(_, value, body) => body.as_deref().and_then(argument).or_else(|| {
                if let WordKind::ResultGroup(producer) = &value.kind {
                    argument(producer)
                } else {
                    None
                }
            }),
            Command::NameFunction(_, value, _) => {
                if let WordKind::ResultGroup(producer) = &value.kind {
                    argument(producer)
                } else {
                    None
                }
            }
            Command::Redirect(body, _)
            | Command::Namespace(_, body)
            | Command::Not(body)
            | Command::Subshell(body)
            | Command::Background(body) => argument(body),
            _ => None,
        }
    }
    let command = parse_with_data(source.as_bytes(), dialect, structured_data).ok()?;
    source.get(argument(&command)?.span.clone())
}

/// Find two adjacent arguments around the cursor for a source-preserving edit.
pub fn adjacent_arguments(
    source: &str,
    cursor: usize,
    dialect: Dialect,
    structured_data: bool,
) -> Option<(Range<usize>, Range<usize>)> {
    let command = parse_with_data(source.as_bytes(), dialect, structured_data).ok()?;
    in_simple_command(&command, &|words| {
        let arguments = words.get(1..)?;
        let right = arguments.iter().position(|word| cursor <= word.span.end)?;
        let right = if right == 0 { 1 } else { right };
        let left = &arguments[right - 1].span;
        let right = &arguments.get(right)?.span;
        if cursor < left.start || cursor > right.end {
            return None;
        }
        source
            .get(left.end..right.start)?
            .bytes()
            .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'))
            .then(|| (left.clone(), right.clone()))
    })
}

/// Locate a complete, bare command word at the cursor.
pub fn command_literal_at_end(
    source: &str,
    cursor: usize,
    dialect: Dialect,
    structured_data: bool,
) -> Option<Range<usize>> {
    let command = match parse_with_data(source.as_bytes(), dialect, structured_data) {
        Ok(command) => command,
        Err(error) if error.is_incomplete() => {
            // A command in a block on the continuation prompt is often valid
            // long before the user types the closing brace.
            let tokens = lex_with_data(source.as_bytes(), dialect, structured_data).ok()?;
            let open = tokens
                .into_iter()
                .fold(0usize, |open, token| match token.kind {
                    TokenKind::Op(Op::LeftBrace) => open + 1,
                    TokenKind::Op(Op::RightBrace) => open.saturating_sub(1),
                    _ => open,
                });
            if open == 0 {
                return None;
            }
            let closed = format!("{source}\n{}", "}".repeat(open));
            parse_with_data(closed.as_bytes(), dialect, structured_data).ok()?
        }
        Err(_) => return None,
    };
    in_simple_command(&command, &|words| {
        let word = words.first()?;
        (word.span.end == cursor && matches!(word.kind, WordKind::Literal(_, false)))
            .then(|| word.span.clone())
    })
}

fn in_simple_command<T>(command: &Command, find: &impl Fn(&[Word]) -> Option<T>) -> Option<T> {
    let visit = |command| in_simple_command(command, find);
    match command {
        Command::Simple(words, _) => find(words),
        Command::List(commands) | Command::Switch(_, commands) => commands.iter().find_map(visit),
        Command::And(left, right)
        | Command::Or(left, right)
        | Command::Pipe(left, _, _, right)
        | Command::DataPipe(left, right)
        | Command::While(left, right) => visit(left).or_else(|| visit(right)),
        Command::If(condition, yes, no) => visit(condition)
            .or_else(|| visit(yes))
            .or_else(|| no.as_deref().and_then(visit)),
        Command::Assign(_, value, body) => {
            let producer = if let WordKind::ResultGroup(producer) = &value.kind {
                visit(producer)
            } else {
                None
            };
            producer.or_else(|| body.as_deref().and_then(visit))
        }
        Command::NameFunction(_, value, _) => {
            if let WordKind::ResultGroup(producer) = &value.kind {
                visit(producer)
            } else {
                None
            }
        }
        Command::Redirect(body, _)
        | Command::IfNot(body)
        | Command::For(_, _, body)
        | Command::Function(_, Some(body), _)
        | Command::Namespace(_, body)
        | Command::Not(body)
        | Command::Subshell(body)
        | Command::Background(body) => visit(body),
        _ => None,
    }
}

pub(super) fn parse(source: &[u8], dialect: Dialect) -> Result<Command, SyntaxError> {
    parse_with_data(source, dialect, false)
}

pub(super) fn parse_with_data(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<Command, SyntaxError> {
    let parsed = parse_source(source, dialect, structured_data, SourceMode::Strict, None);
    if let Some(error) = parsed.lex_errors.into_iter().next() {
        return Err(error);
    }
    parsed.tree
}

/// Parse for tooling, retaining the syntax tree around recoverable command errors.
pub(crate) fn parse_for_analysis(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> (Command, Vec<SyntaxError>) {
    let parsed = parse_source(source, dialect, structured_data, SourceMode::Analysis, None);
    let tree = parsed.tree.unwrap_or(Command::List(Vec::new()));
    let mut errors = parsed.lex_errors;
    let lexer_incomplete = errors.iter().any(SyntaxError::is_incomplete);
    errors.extend(
        parsed
            .parser_errors
            .into_iter()
            .filter(|error| !lexer_incomplete || !error.is_incomplete()),
    );
    errors.sort_by_key(|error| error.span.start);
    errors.dedup_by(|a, b| a.span == b.span && a.is_incomplete() == b.is_incomplete());
    (tree, errors)
}

pub(crate) fn tokens_for_analysis(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Vec<Token> {
    if structured_data && (source.contains(&b',') || source.windows(2).any(|bytes| bytes == b"{{"))
    {
        parse_source(source, dialect, true, SourceMode::Analysis, None).tokens
    } else {
        analysis_lex(
            source,
            dialect,
            structured_data,
            &HashSet::new(),
            &HashSet::new(),
        )
        .0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceMode {
    Strict,
    Format,
    Profile,
    LegacyProfile,
    Tokens,
    Analysis,
}

struct ParsedSource {
    tokens: Vec<Token>,
    lex_errors: Vec<SyntaxError>,
    tree: Result<Command, SyntaxError>,
    parser_errors: Vec<SyntaxError>,
    profile_blocks: Vec<ProfileDeclaration>,
    capture: Option<Capture>,
}

fn parse_source(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
    mode: SourceMode,
    profile_scanner: Option<ProfileScanner<'_>>,
) -> ParsedSource {
    let mut ordinary_braces = HashSet::new();
    let mut path_parens = HashSet::new();
    loop {
        let mut profile_blocks = Vec::new();
        let mut capture = (mode == SourceMode::Format).then(Capture::default);
        let (tokens, lex_errors) = if mode == SourceMode::Analysis {
            analysis_lex(
                source,
                dialect,
                structured_data,
                &ordinary_braces,
                &path_parens,
            )
        } else {
            let mut tokens = Vec::new();
            let profile_capture = profile_scanner
                .filter(|_| {
                    matches!(
                        mode,
                        SourceMode::Format | SourceMode::Profile | SourceMode::LegacyProfile
                    )
                })
                .map(|scan| ProfileCapture {
                    scan,
                    blocks: &mut profile_blocks,
                });
            let result = lex_into(
                source,
                dialect,
                structured_data,
                mode == SourceMode::LegacyProfile,
                &mut tokens,
                profile_capture,
                &ordinary_braces,
                &path_parens,
                0,
                capture.as_mut(),
            );
            (tokens, result.err().into_iter().collect())
        };
        let mut parser_errors = Vec::new();
        let mut parser = Parser {
            source,
            tokens,
            index: 0,
            eof: source.len(),
            dialect,
            structured_data,
            legacy_collections: mode == SourceMode::LegacyProfile,
            recovery: matches!(mode, SourceMode::Tokens | SourceMode::Analysis)
                .then_some(&mut parser_errors),
            depth: 0,
            ordinary_braces: &ordinary_braces,
            discovered_group: None,
            path_parens: &path_parens,
            discovered_paths: HashSet::new(),
            else_boundary: false,
            capture: capture.as_mut(),
        };
        let tree = parser.list(None);
        if let Some(start) = parser.discovered_group {
            // The parser has seen the actual command context. Re-lex the
            // ambiguous pair with ordinary shell grammar, including comments,
            // before accepting its tree or any diagnostics from that passage.
            ordinary_braces.insert(start);
            continue;
        }
        if !parser.discovered_paths.is_empty() {
            path_parens.extend(parser.discovered_paths);
            continue;
        }
        return ParsedSource {
            tokens: parser.tokens,
            lex_errors,
            tree,
            parser_errors,
            profile_blocks,
            capture,
        };
    }
}

fn analysis_lex(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
    ordinary_braces: &HashSet<usize>,
    path_parens: &HashSet<usize>,
) -> (Vec<Token>, Vec<SyntaxError>) {
    let mut errors = Vec::new();
    let mut tokens = Vec::new();
    let mut offset = 0;
    loop {
        let mut segment = Vec::new();
        let mut result = lex_into(
            &source[offset..],
            dialect,
            structured_data,
            false,
            &mut segment,
            None,
            ordinary_braces,
            path_parens,
            offset,
            None,
        );
        if let Err(error) = &mut result
            && error.message == "heredoc incomplete"
            && let Some(index) = segment.iter().position(|token| {
                matches!(
                    &token.kind, TokenKind::Redirect(redirect)
                        if redirect.kind == RedirectKind::Here && redirect.here.is_none()
                )
            })
            && let Ok((marker, _)) = here_marker(&segment, index)
        {
            error.message = format!("expected heredoc delimiter {}", display_text(&marker));
        }
        tokens.extend(segment.into_iter().map(|mut token| {
            token.span = token.span.start + offset..token.span.end + offset;
            token
        }));
        let Err(mut error) = result else { break };
        error.span = error.span.start + offset..error.span.end + offset;
        let recover = !error.is_incomplete();
        let end = error.span.end;
        errors.push(error);
        if !recover {
            break;
        }
        let Some(newline) = source[end..].iter().position(|&byte| byte == b'\n') else {
            break;
        };
        offset = end + newline + 1;
        tokens.push(Token {
            kind: TokenKind::Op(Op::Newline),
            span: offset - 1..offset,
        });
    }
    (tokens, errors)
}

struct Parser<'a> {
    source: &'a [u8],
    tokens: Vec<Token>,
    index: usize,
    eof: usize,
    dialect: Dialect,
    structured_data: bool,
    legacy_collections: bool,
    recovery: Option<&'a mut Vec<SyntaxError>>,
    depth: usize,
    ordinary_braces: &'a HashSet<usize>,
    discovered_group: Option<usize>,
    path_parens: &'a HashSet<usize>,
    discovered_paths: HashSet<usize>,
    else_boundary: bool,
    capture: Option<&'a mut Capture>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&TokenKind> {
        self.tokens.get(self.index).map(|token| &token.kind)
    }

    fn span(&self) -> Range<usize> {
        self.tokens
            .get(self.index)
            .map_or(self.eof..self.eof, |token| token.span.clone())
    }

    fn error(&self, message: &'static str) -> SyntaxError {
        let mut error = if self.peek().is_some() {
            SyntaxError::new(self.span(), message)
        } else {
            SyntaxError::incomplete(self.eof, message)
        };
        if self.recovery.is_none()
            && self.dialect == Dialect::Rakitzis
            && let Some(token) = self
                .tokens
                .iter()
                .take(self.index + 1)
                .rev()
                .find(|token| token.kind != TokenKind::Op(Op::Newline))
        {
            let line = 1 + self.source[..token.span.start]
                .iter()
                .filter(|byte| **byte == b'\n')
                .count();
            let spelling = String::from_utf8_lossy(&self.source[token.span.clone()]);
            error.syntax_context = Some((line, spelling.into_owned()));
        }
        error
    }

    fn take(&mut self, op: Op) -> bool {
        if self.peek() == Some(&TokenKind::Op(op)) {
            if op == Op::LeftBrace {
                self.discover_ordinary_group();
            }
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn discover_ordinary_group(&mut self) {
        if !self.legacy_collections && self.at_collection() {
            let start = self.span().start;
            if !self.ordinary_braces.contains(&start)
                && self.discovered_group.is_none()
                && self.group_has_collection_punctuation()
            {
                self.discovered_group = Some(start);
            }
        }
    }

    /// With no collection separators at this candidate's own level, the
    /// ordinary and collection lexers have made identical token decisions.
    fn group_has_collection_punctuation(&self) -> bool {
        let mut nesting = 0usize;
        for token in &self.tokens[self.index + 2..] {
            match token.kind {
                TokenKind::Op(Op::LeftBrace | Op::LeftParen) => nesting += 1,
                TokenKind::Op(Op::RightBrace | Op::RightParen) if nesting == 0 => break,
                TokenKind::Op(Op::RightBrace | Op::RightParen) => nesting -= 1,
                TokenKind::Op(Op::Comma | Op::Colon) if nesting == 0 => return true,
                _ => {}
            }
        }
        false
    }

    fn expect(&mut self, op: Op, message: &'static str) -> Result<(), SyntaxError> {
        self.take(op)
            .then_some(())
            .ok_or_else(|| self.error(message))
    }

    fn at_keyword(&self, keyword: &[u8]) -> bool {
        matches!(self.peek(), Some(TokenKind::Word(text, false)) if text == keyword)
            && !self.tokens.get(self.index + 1).is_some_and(|next| {
                next.span.start == self.span().end
                    && matches!(
                        next.kind,
                        TokenKind::Word(..)
                            | TokenKind::Op(
                                Op::Var | Op::Count | Op::Join | Op::Concat | Op::Substitute
                            )
                    )
            })
    }

    fn keyword(&mut self, keyword: &[u8]) -> bool {
        if self.at_keyword(keyword) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn reserved(&mut self, keyword: &[u8]) -> bool {
        if matches!(self.peek(), Some(TokenKind::Word(text, false)) if text == keyword) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn newline(&mut self) {
        while self.take(Op::Newline) {}
    }

    fn recover(
        &mut self,
        error: SyntaxError,
        start: usize,
        close: Option<Op>,
    ) -> Result<(), SyntaxError> {
        let Some(errors) = &mut self.recovery else {
            return Err(error);
        };
        if !error.is_incomplete() || !errors.iter().any(SyntaxError::is_incomplete) {
            errors.push(error);
        }
        if self.index == start && self.peek().is_some() {
            self.index += 1;
        }
        while let Some(token) = self.peek() {
            if matches!(
                token,
                TokenKind::Op(Op::Newline | Op::Semi | Op::Background)
            ) || close.is_some_and(|op| *token == TokenKind::Op(op))
            {
                break;
            }
            self.index += 1;
        }
        self.take(Op::Background);
        Ok(())
    }

    fn without_else_boundary<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, SyntaxError>,
    ) -> Result<T, SyntaxError> {
        let previous = std::mem::replace(&mut self.else_boundary, false);
        let result = parse(self);
        self.else_boundary = previous;
        result
    }

    fn list(&mut self, close: Option<Op>) -> Result<Command, SyntaxError> {
        self.without_else_boundary(|parser| parser.list_inner(close))
    }

    fn grouped_list(&mut self, close: Op, kind: GroupKind) -> Result<Command, SyntaxError> {
        let open = self.index - 1;
        let body = self.list(Some(close))?;
        self.record_group(kind, open, 1);
        Ok(body)
    }

    fn record_group(&mut self, kind: GroupKind, open: usize, delimiter_count: usize) {
        if let Some(capture) = &mut self.capture {
            let close = self.index - delimiter_count;
            if close > open {
                capture.groups.push(layout::Group {
                    kind,
                    open: self.tokens[open].span.start
                        ..self.tokens[open + delimiter_count - 1].span.end,
                    close: self.tokens[close].span.start..self.tokens[self.index - 1].span.end,
                });
            }
        }
    }

    fn list_inner(&mut self, close: Option<Op>) -> Result<Command, SyntaxError> {
        let mut commands = Vec::new();
        loop {
            if self.take(Op::Newline) || self.take(Op::Semi) {
                continue;
            }
            if let Some(close) = close
                && self.take(close)
            {
                return Ok(Command::List(commands));
            }
            if self.peek().is_none() && (close.is_none() || self.recovery.is_some()) {
                if let Some(close) = close {
                    let expected = match close {
                        Op::RightBrace => "expected }",
                        Op::RightParen => "expected )",
                        _ => "expected closing delimiter",
                    };
                    self.recover(self.error(expected), self.index, Some(close))?;
                }
                return Ok(Command::List(commands));
            }
            let start = self.index;
            let mut command = match self.command(0) {
                Ok(command) => command,
                Err(error) => {
                    self.recover(error, start, close)?;
                    continue;
                }
            };
            if let Some(capture) = &mut self.capture {
                let separator = self.tokens.get(self.index).and_then(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Op(Op::Semi | Op::Newline | Op::Background)
                    )
                    .then(|| token.span.clone())
                });
                capture.statements.push(Statement {
                    span: self.tokens[start].span.start..self.tokens[self.index - 1].span.end,
                    separator,
                });
            }
            if self.take(Op::Background) {
                command = Command::Background(Box::new(command));
            } else if !self.take(Op::Semi) && !self.take(Op::Newline) {
                let message = if let Some(close) = close {
                    if self.take(close) {
                        commands.push(command);
                        return Ok(Command::List(commands));
                    }
                    if self.recovery.is_some() && self.peek().is_none() {
                        match close {
                            Op::RightBrace => "expected }",
                            Op::RightParen => "expected )",
                            _ => "expected closing delimiter",
                        }
                    } else {
                        "expected command separator or closing delimiter"
                    }
                } else if self.peek().is_none() {
                    commands.push(command);
                    return Ok(Command::List(commands));
                } else {
                    "expected command separator"
                };
                self.recover(self.error(message), start, close)?;
            }
            commands.push(command);
        }
    }

    fn bounded_depth<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, SyntaxError>,
    ) -> Result<T, SyntaxError> {
        if self.depth >= 64 {
            return Err(self.error("syntax nesting limit exceeded"));
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn command(&mut self, min: u8) -> Result<Command, SyntaxError> {
        self.bounded_depth(|parser| parser.command_inner(min))
    }

    fn command_inner(&mut self, min: u8) -> Result<Command, SyntaxError> {
        let start = self.index;
        let left = self.prefix()?;
        self.command_tail(left, min, start)
    }

    fn command_tail(
        &mut self,
        mut left: Command,
        min: u8,
        start: usize,
    ) -> Result<Command, SyntaxError> {
        let mut operators = 0;
        loop {
            let (priority, operator) = match self.peek() {
                Some(TokenKind::Op(op @ (Op::And | Op::Or))) => (1, TokenKind::Op(*op)),
                Some(TokenKind::Pipe(from, to)) => (3, TokenKind::Pipe(*from, *to)),
                Some(TokenKind::DataPipe) => (4, TokenKind::DataPipe),
                _ => break,
            };
            if priority < min {
                break;
            }
            operators += 1;
            if operators > 128 {
                return Err(self.error("syntax operator chain limit exceeded"));
            }
            let operator_index = self.index;
            let operator_span = self.span();
            self.index += 1;
            self.newline();
            let right_start = self.span().start;
            let right = if operator == TokenKind::DataPipe {
                // A leading redirect on a data stage belongs to that stage.
                // Parse it before the ordinary prefix grammar can capture the chain.
                let leading = self.redirects()?;
                let command = self.command(priority + 1)?;
                self.with_data_stage_redirects(command, leading, right_start)
            } else {
                self.command(priority + 1)?
            };
            if matches!(operator, TokenKind::Pipe(..) | TokenKind::DataPipe)
                && let Some(capture) = &mut self.capture
            {
                capture.stages.push(Stage {
                    left: self.tokens[start].span.start..self.tokens[operator_index - 1].span.end,
                    operator: operator_span.clone(),
                    right: right_start..self.tokens[self.index - 1].span.end,
                });
            }
            left = match operator {
                TokenKind::Op(Op::And) => Command::And(Box::new(left), Box::new(right)),
                TokenKind::Op(Op::Or) => Command::Or(Box::new(left), Box::new(right)),
                TokenKind::Pipe(from, to) => {
                    Command::Pipe(Box::new(left), from, to, Box::new(right))
                }
                TokenKind::DataPipe => {
                    if let Command::Redirect(body, redirects) = left {
                        left = self.with_data_stage_redirects(
                            *body,
                            redirects,
                            self.tokens[start].span.start,
                        );
                    }
                    if !matches!(left, Command::DataPipe(..) | Command::Simple(..))
                        || !matches!(right, Command::Simple(..))
                    {
                        return Err(SyntaxError::new(
                            operator_span,
                            "expected simple commands on both sides of the data pipe",
                        ));
                    }
                    Command::DataPipe(Box::new(left), Box::new(right))
                }
                _ => unreachable!(),
            };
        }
        Ok(left)
    }

    fn with_data_stage_redirects(
        &mut self,
        command: Command,
        leading: Vec<(Redirect, Option<Word>)>,
        start: usize,
    ) -> Command {
        if !leading.is_empty()
            && let Some(capture) = &mut self.capture
        {
            let mut head = &command;
            while let Command::DataPipe(left, _) = head {
                head = left;
            }
            if let Command::Simple(words, _) = head
                && let Some(word) = words.first()
            {
                capture.attach_stage_redirects(start, word.span.start);
            }
        }
        with_data_stage_redirects(command, leading)
    }

    fn control_body(&mut self) -> Result<Command, SyntaxError> {
        let before_newline = self.index;
        self.newline();
        let start = self.index;
        let indent = start > before_newline && self.peek() != Some(&TokenKind::Op(Op::LeftBrace));
        let body = self.command(0)?;
        if indent && let Some(capture) = &mut self.capture {
            capture
                .control_bodies
                .push(self.tokens[before_newline].span.end..self.tokens[self.index - 1].span.end);
        }
        Ok(body)
    }

    fn prefix(&mut self) -> Result<Command, SyntaxError> {
        if self.take(Op::LeftBrace) {
            let body = self.grouped_list(Op::RightBrace, GroupKind::Block)?;
            let redirects = self.redirects()?;
            return Ok(if redirects.is_empty() {
                body
            } else {
                Command::Redirect(Box::new(body), redirects)
            });
        }
        if self.take(Op::Not) {
            return Ok(Command::Not(Box::new(self.command(2)?)));
        }
        if self.take(Op::Subshell) {
            return Ok(Command::Subshell(Box::new(self.command(2)?)));
        }
        if self.take(Op::Match) {
            let subject = self.word()?;
            return Ok(Command::Match(subject, self.words()?));
        }
        if self.reserved(b"if") {
            if (self.structured_data || self.dialect == Dialect::Plan9Port) && self.keyword(b"not")
            {
                return Ok(Command::IfNot(Box::new(self.control_body()?)));
            }
            let condition = self.condition()?;
            let previous = std::mem::replace(
                &mut self.else_boundary,
                self.structured_data && !self.legacy_collections,
            );
            let yes = self.control_body();
            self.else_boundary = previous;
            let yes = yes?;
            let mut no = None;
            if self.structured_data || self.dialect == Dialect::Rakitzis {
                let before = self.index;
                if !self.structured_data || self.legacy_collections {
                    self.newline();
                }
                if if self.structured_data && !self.legacy_collections {
                    self.keyword(b"else")
                } else {
                    self.reserved(b"else")
                } {
                    no = Some(Box::new(self.control_body()?));
                } else {
                    self.index = before;
                }
            }
            return Ok(Command::If(Box::new(condition), Box::new(yes), no));
        }
        if self.reserved(b"while") {
            let condition = self.condition()?;
            return Ok(Command::While(
                Box::new(condition),
                Box::new(self.control_body()?),
            ));
        }
        if self.reserved(b"for") {
            self.expect(Op::LeftParen, "expected for header")?;
            let open = self.index - 1;
            let name = self.word()?;
            let values = if self.reserved(b"in") {
                Some(self.without_else_boundary(Self::words)?)
            } else {
                None
            };
            self.expect(Op::RightParen, "expected ) after for header")?;
            self.record_group(GroupKind::ForHeader, open, 1);
            return Ok(Command::For(name, values, Box::new(self.control_body()?)));
        }
        if self.reserved(b"switch") {
            let word = self.word()?;
            self.newline();
            self.expect(Op::LeftBrace, "expected switch body")?;
            let Command::List(commands) = self.grouped_list(Op::RightBrace, GroupKind::Switch)?
            else {
                unreachable!()
            };
            return Ok(Command::Switch(word, commands));
        }
        let start = self.span().start;
        if self.keyword(b"fn") {
            let mut names = Vec::new();
            while self.peek() != Some(&TokenKind::Op(Op::LeftBrace))
                && self.can_word()
                && !self.at_end()
            {
                names.push(self.word()?);
            }
            if self.structured_data && !self.legacy_collections && self.take(Op::Eq) {
                if names.len() != 1 {
                    return Err(self.error("fn assignment requires one name"));
                }
                let name = names.pop().unwrap();
                let value = self.assignment_value()?;
                return Ok(Command::NameFunction(
                    name,
                    value,
                    start..self.tokens[self.index - 1].span.end,
                ));
            }
            let body = if self.take(Op::LeftBrace) {
                Some(Box::new(
                    self.grouped_list(Op::RightBrace, GroupKind::Function)?,
                ))
            } else {
                None
            };
            let end = self.tokens[self.index - 1].span.end;
            return Ok(Command::Function(names, body, start..end));
        }
        let redirects = self.redirects()?;
        if !redirects.is_empty() {
            let cmd = if self.at_end() {
                Command::List(Vec::new())
            } else {
                self.command(
                    if self.structured_data || self.dialect == Dialect::Rakitzis {
                        4
                    } else {
                        2
                    },
                )?
            };
            return Ok(if matches!(cmd, Command::DataPipe(..)) {
                self.with_data_stage_redirects(cmd, redirects, start)
            } else {
                Command::Redirect(Box::new(cmd), redirects)
            });
        }
        let first = self.word()?;
        if self.structured_data
            && !self.legacy_collections
            && matches!(&first.kind, WordKind::Literal(name, false) if name == b"namespace")
            && self.can_word()
            && !self.at_end()
        {
            let before = self.index;
            let checkpoint = self.capture.as_ref().map(|capture| capture.checkpoint());
            let name = self.word()?;
            if self.take(Op::LeftBrace) {
                let body = Command::Namespace(
                    name,
                    Box::new(self.grouped_list(Op::RightBrace, GroupKind::Block)?),
                );
                let redirects = self.redirects()?;
                return Ok(if redirects.is_empty() {
                    body
                } else {
                    Command::Redirect(Box::new(body), redirects)
                });
            }
            self.index = before;
            if let (Some(capture), Some(checkpoint)) = (&mut self.capture, checkpoint) {
                capture.rewind(checkpoint);
            }
        }
        self.simple_prefix(first)
    }

    fn simple_prefix(&mut self, first: Word) -> Result<Command, SyntaxError> {
        if self.take(Op::Eq) {
            let value = self.assignment_value()?;
            let body = if self.at_end() {
                None
            } else {
                Some(Box::new(self.command(2)?))
            };
            return Ok(Command::Assign(first, value, body));
        }
        let mut words = vec![first];
        let mut redirects = Vec::new();
        let mut redirect_spans = self.capture.as_ref().map(|_| Vec::new());
        while !self.at_end() {
            let start = self.index;
            if let Some(redirection) = self.redirect()? {
                redirects.push(redirection);
                if let Some(spans) = &mut redirect_spans {
                    spans.push(self.tokens[start].span.start..self.tokens[self.index - 1].span.end);
                }
            } else if self.peek() == Some(&TokenKind::Op(Op::Eq))
                && self.dialect == Dialect::Rakitzis
            {
                let span = self.span();
                self.index += 1;
                let mut word = Word {
                    span: span.clone(),
                    kind: WordKind::Literal(b"=".to_vec(), true),
                };
                if let Some(previous) = words.pop_if(|previous| previous.span.end == span.start) {
                    word = concatenate(previous, word);
                }
                if self.can_word() && self.span().start == span.end {
                    word = concatenate(word, self.word()?);
                }
                words.push(word);
            } else if self.can_word() {
                words.push(self.word()?);
            } else {
                break;
            }
        }
        if let (Some(capture), Some(spans)) = (&mut self.capture, redirect_spans) {
            let mut parts: Vec<_> = words
                .iter()
                .map(|word| SimplePart {
                    span: word.span.clone(),
                    kind: PartKind::Word,
                })
                .chain(spans.into_iter().map(|span| SimplePart {
                    span,
                    kind: PartKind::Redirect,
                }))
                .collect();
            parts.sort_unstable_by_key(|part| part.span.start);
            capture.simple_commands.push(parts);
        }
        Ok(Command::Simple(words, redirects))
    }

    fn assignment_value(&mut self) -> Result<Word, SyntaxError> {
        if self.structured_data
            && !self.legacy_collections
            && !self.at_collection()
            && self.peek() == Some(&TokenKind::Op(Op::LeftBrace))
        {
            let start = self.span().start;
            self.take(Op::LeftBrace);
            let command = self.grouped_list(Op::RightBrace, GroupKind::Result)?;
            Ok(Word {
                span: start..self.tokens[self.index - 1].span.end,
                kind: WordKind::ResultGroup(Box::new(command)),
            })
        } else {
            self.word()
        }
    }

    fn at_lambda(&self) -> bool {
        self.structured_data
            && matches!(
                self.tokens.get(self.index..self.index + 2),
                Some([keyword, brace])
                    if matches!(&keyword.kind, TokenKind::Word(text, false) if text == b"lam")
                        && brace.kind == TokenKind::Op(Op::LeftBrace)
                        && keyword.span.end == brace.span.start
            )
    }

    fn at_collection(&self) -> bool {
        self.structured_data
            && matches!(
                self.tokens.get(self.index..self.index + 2),
                Some([first, second])
                    if first.kind == TokenKind::Op(Op::LeftBrace)
                        && second.kind == TokenKind::Op(Op::LeftBrace)
                        && first.span.end == second.span.start
            )
    }

    fn collection_close(&mut self) -> Result<bool, SyntaxError> {
        if !self.take(Op::RightBrace) {
            return Ok(false);
        }
        if self.tokens[self.index - 1].span.end != self.span().start {
            return Err(self.error("expected adjacent closing braces"));
        }
        self.expect(Op::RightBrace, "expected second closing brace")?;
        Ok(true)
    }

    fn collection(&mut self) -> Result<WordKind, SyntaxError> {
        self.newline();
        if self.legacy_collections {
            let mut entries = Vec::new();
            while !self.collection_close()? {
                let key = self.word()?;
                self.newline();
                entries.push((key, self.word()?));
                self.newline();
            }
            return Ok(WordKind::Dict(entries));
        }
        if self.collection_close()? {
            return Ok(WordKind::Vector(Vec::new()));
        }
        if self.take(Op::Colon) {
            self.newline();
            if !self.collection_close()? {
                return Err(self.error("expected closing braces after empty dictionary"));
            }
            return Ok(WordKind::Dict(Vec::new()));
        }
        let mut items = Vec::new();
        let mut entries = Vec::new();
        loop {
            let item = self.word()?;
            self.newline();
            if self.take(Op::Colon) {
                if !items.is_empty() {
                    return Err(self.error("cannot mix vector and dictionary entries"));
                }
                self.newline();
                entries.push((item, typed_scalar(self.word()?)));
            } else {
                if !entries.is_empty() {
                    return Err(self.error("expected colon after dictionary key"));
                }
                items.push(typed_scalar(item));
            }
            self.newline();
            if self.collection_close()? {
                break;
            }
            self.expect(Op::Comma, "expected comma or closing braces")?;
            self.newline();
            if self.collection_close()? {
                break;
            }
        }
        Ok(if entries.is_empty() {
            WordKind::Vector(items)
        } else {
            WordKind::Dict(entries)
        })
    }

    fn unpack_operand(&mut self) -> Result<UnpackOperand, SyntaxError> {
        self.without_else_boundary(|parser| {
            parser.newline();
            let span = parser.span();
            let collection = parser.at_collection();
            // A single expression reading a value must not dispatch its words.
            // Reuse a parsed leading word in a producing call: reparsing it
            // would double the work at every nested unpack operand.
            let command = if collection
                || parser.at_lambda()
                || matches!(
                    parser.peek(),
                    Some(
                        TokenKind::Op(Op::Var | Op::Count | Op::Join | Op::LeftParen)
                            | TokenKind::Unpack(_)
                            | TokenKind::Word(_, true)
                    )
                ) {
                let start = parser.index;
                let word = parser.word()?;
                let after_word = parser.index;
                parser.newline();
                if parser.peek() == Some(&TokenKind::Op(Op::RightBrace)) {
                    return Ok(UnpackOperand::Value(Box::new(word)));
                }
                parser.index = after_word;
                if collection {
                    return Err(SyntaxError::new(
                        span,
                        "expected a value or a simple producing command",
                    ));
                }
                parser.bounded_depth(|parser| {
                    let left = parser.simple_prefix(word)?;
                    parser.command_tail(left, 3, start)
                })?
            } else {
                parser.command(3)?
            };
            if !is_simple_call(&command) {
                return Err(SyntaxError::new(
                    span,
                    "expected a value or a simple producing command",
                ));
            }
            Ok(UnpackOperand::Call(Box::new(command)))
        })
    }

    fn at_end(&self) -> bool {
        matches!(
            self.peek(),
            None | Some(
                TokenKind::Pipe(..)
                    | TokenKind::DataPipe
                    | TokenKind::Op(
                        Op::Newline
                            | Op::Semi
                            | Op::Background
                            | Op::And
                            | Op::Or
                            | Op::RightBrace
                            | Op::RightParen
                    )
            )
        ) || (self.structured_data && self.else_boundary && self.at_keyword(b"else"))
            || ((!self.structured_data || self.legacy_collections)
                && self.dialect == Dialect::Rakitzis
                && matches!(self.peek(), Some(TokenKind::Word(text, false)) if text == b"else"))
    }

    fn condition(&mut self) -> Result<Command, SyntaxError> {
        self.expect(Op::LeftParen, "expected condition in parentheses")?;
        self.grouped_list(Op::RightParen, GroupKind::Condition)
    }

    fn redirects(&mut self) -> Result<Vec<(Redirect, Option<Word>)>, SyntaxError> {
        let mut list = Vec::new();
        while let Some(redirect) = self.redirect()? {
            list.push(redirect);
        }
        Ok(list)
    }

    fn process_substitution(&self) -> bool {
        matches!(
            self.peek(),
            Some(TokenKind::Redirect(Redirect {
                kind: RedirectKind::Read | RedirectKind::Write,
                ..
            }))
        ) && matches!(self.tokens.get(self.index + 1), Some(next) if next.kind == TokenKind::Op(Op::LeftBrace) && next.span.start == self.span().end)
    }

    fn redirect(&mut self) -> Result<Option<(Redirect, Option<Word>)>, SyntaxError> {
        let Some(TokenKind::Redirect(redirect)) = self.peek().cloned() else {
            return Ok(None);
        };
        if self.process_substitution() {
            return Ok(None);
        }
        let start = self.index;
        self.index += 1;
        let word = if matches!(redirect.kind, RedirectKind::Dup | RedirectKind::Close) {
            None
        } else {
            Some(self.word()?)
        };
        if let Some(capture) = &mut self.capture {
            capture
                .redirects
                .push(self.tokens[start].span.start..self.tokens[self.index - 1].span.end);
        }
        Ok(Some((redirect, word)))
    }

    fn can_word(&self) -> bool {
        matches!(
            self.peek(),
            Some(
                TokenKind::Word(..)
                    | TokenKind::Unpack(_)
                    | TokenKind::Op(
                        Op::LeftParen
                            | Op::Var
                            | Op::Count
                            | Op::Join
                            | Op::Substitute
                            | Op::SplitSubstitute
                            | Op::Not
                            | Op::Subshell
                            | Op::Match
                    )
            )
        ) || self.at_collection()
            || self.process_substitution()
    }

    fn words(&mut self) -> Result<Vec<Word>, SyntaxError> {
        let mut words = Vec::new();
        while self.can_word() && !self.at_end() {
            words.push(self.word()?);
        }
        Ok(words)
    }

    fn word(&mut self) -> Result<Word, SyntaxError> {
        self.bounded_depth(Self::word_inner)
    }

    fn word_inner(&mut self) -> Result<Word, SyntaxError> {
        let match_token = self.peek() == Some(&TokenKind::Op(Op::Match));
        let mut word = self.atom(true)?;
        if self.structured_data {
            if match_token
                && !(self.can_word()
                    && self.span().start == word.span.end
                    && self.peek() != Some(&TokenKind::Op(Op::LeftParen)))
            {
                word.kind = WordKind::Home(Vec::new());
            } else if let WordKind::Literal(path, false) = &word.kind
                && let Some(suffix) = path.strip_prefix(b"~")
                && suffix.starts_with(b"/")
            {
                word.kind = WordKind::Home(suffix.to_vec());
            }
        }
        let mut parts = 0;
        loop {
            if !self.take(Op::Concat)
                && !(self.can_word()
                    && self.span().start == word.span.end
                    && !self.at_collection()
                    && (self.dialect == Dialect::Plan9Port && ends_in_substitute(&word)
                        || !matches!(
                            self.tokens[self.index - 1].kind,
                            TokenKind::Op(Op::RightBrace | Op::RightParen)
                        ))
                    && self.peek() != Some(&TokenKind::Op(Op::LeftParen)))
            {
                break;
            }
            parts += 1;
            if parts > 128 {
                return Err(self.error("syntax concatenation limit exceeded"));
            }
            word = concatenate(word, self.atom(true)?);
        }
        Ok(word)
    }

    // The ordinary lexer initially preserves comma bytes in words. Only
    // the parser knows which parentheses belong to a variable subscript.
    // Discover candidate groups once, then lex them with path separators.
    fn subscript_has_comma(&self) -> bool {
        let mut nesting = 0usize;
        for token in &self.tokens[self.index..] {
            match &token.kind {
                TokenKind::Op(Op::LeftBrace | Op::LeftParen) => nesting += 1,
                TokenKind::Op(Op::RightBrace | Op::RightParen) if nesting == 0 => break,
                TokenKind::Op(Op::RightBrace | Op::RightParen) => nesting -= 1,
                TokenKind::Word(bytes, false) if nesting == 0 && bytes.contains(&b',') => {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn subscript(&mut self, native: bool) -> Result<Subscript, SyntaxError> {
        if !native {
            return self.words().map(Subscript::Positions);
        }
        let mut items = Vec::new();
        let mut path = false;
        self.newline();
        while self.can_word() && !self.at_end() {
            items.push(self.word()?);
            self.newline();
            if self.take(Op::Comma) {
                if !path && items.len() != 1 {
                    return Err(self.error("expected comma-separated path components"));
                }
                path = true;
                self.newline();
            } else if path || !self.can_word() {
                break;
            }
        }
        if path {
            Ok(Subscript::Path(
                items.into_iter().map(typed_scalar).collect(),
            ))
        } else {
            Ok(Subscript::Positions(items))
        }
    }

    fn atom(&mut self, value_position: bool) -> Result<Word, SyntaxError> {
        self.bounded_depth(|parser| parser.atom_inner(value_position))
    }

    fn atom_inner(&mut self, value_position: bool) -> Result<Word, SyntaxError> {
        let open = self.index;
        let start = self.span().start;
        let Some(token) = self.tokens.get(self.index).cloned() else {
            return Err(self.error("expected word"));
        };
        let can_process = self.process_substitution();
        let lambda = value_position && self.at_lambda();
        let collection = self.at_collection();
        self.index += 1;
        let kind = match token.kind {
            TokenKind::Word(..) if lambda => {
                self.expect(Op::LeftBrace, "expected lambda body")?;
                WordKind::Lambda(Box::new(
                    self.grouped_list(Op::RightBrace, GroupKind::Lambda)?,
                ))
            }
            TokenKind::Op(Op::LeftBrace) if collection => {
                self.index += 1;
                let kind = self.collection()?;
                self.record_group(GroupKind::Collection, open, 2);
                kind
            }
            TokenKind::Unpack(mode) if value_position => {
                self.expect(Op::LeftBrace, "expected unpack operand")?;
                let operand = self.unpack_operand()?;
                self.newline();
                self.expect(Op::RightBrace, "expected } after unpack operand")?;
                self.record_group(GroupKind::Unpack, open + 1, 1);
                WordKind::Unpack(mode, operand)
            }
            TokenKind::Word(text, quoted) => WordKind::Literal(text, quoted),
            TokenKind::Op(Op::Match) => WordKind::Literal(b"~".to_vec(), true),
            TokenKind::Op(Op::Not) => WordKind::Literal(b"!".to_vec(), true),
            TokenKind::Op(Op::Subshell) => WordKind::Literal(b"@".to_vec(), true),
            TokenKind::Op(Op::LeftParen) => {
                let mut items = Vec::new();
                loop {
                    self.newline();
                    if self.take(Op::RightParen) {
                        break;
                    }
                    items.push(self.word()?);
                }
                self.record_group(GroupKind::WordList, open, 1);
                WordKind::List(items)
            }
            TokenKind::Op(op @ (Op::Var | Op::Count | Op::Join)) => {
                let name = self.atom(false)?;
                let native = self.structured_data && !self.legacy_collections;
                let mut subscripts = Vec::new();
                let mut end = name.span.end;
                while self.span().start == end && self.peek() == Some(&TokenKind::Op(Op::LeftParen))
                {
                    let open = self.index;
                    let start = self.span().start;
                    self.index += 1;
                    if native && !self.path_parens.contains(&start) && self.subscript_has_comma() {
                        self.discovered_paths.insert(start);
                    }
                    let subscript =
                        self.without_else_boundary(|parser| parser.subscript(native))?;
                    self.expect(Op::RightParen, "expected ) after subscript")?;
                    self.record_group(
                        match &subscript {
                            Subscript::Path(_) => GroupKind::PathSubscript,
                            Subscript::Positions(_) => GroupKind::Subscript,
                        },
                        open,
                        1,
                    );
                    subscripts.push(subscript);
                    end = self.tokens[self.index - 1].span.end;
                    if !native {
                        break;
                    }
                }
                let subscript = (!subscripts.is_empty()).then_some(subscripts);
                WordKind::Variable(op, Box::new(name), subscript)
            }
            TokenKind::Op(op @ (Op::Substitute | Op::SplitSubstitute)) => {
                if op == Op::SplitSubstitute && self.structured_data && !self.legacy_collections {
                    return Err(SyntaxError::new(
                        token.span,
                        "double backquotes are only supported in --rc-compat; bind ifs in a scoped block such as ifs=$nl { ... }",
                    ));
                }
                let separator = if op == Op::SplitSubstitute {
                    Some(Box::new(self.word()?))
                } else {
                    None
                };
                let body = if self.take(Op::LeftBrace) {
                    self.grouped_list(Op::RightBrace, GroupKind::Substitution)?
                } else if !self.structured_data && self.dialect == Dialect::Rakitzis {
                    Command::Simple(vec![self.atom(true)?], Vec::new())
                } else {
                    return Err(self.error("expected command substitution body"));
                };
                WordKind::Substitute(separator, Box::new(body))
            }
            TokenKind::Redirect(redirect) if can_process => {
                self.expect(Op::LeftBrace, "expected process substitution body")?;
                WordKind::ProcessSubstitute(
                    redirect.kind,
                    Box::new(self.grouped_list(Op::RightBrace, GroupKind::ProcessSubstitution)?),
                )
            }
            _ => return Err(SyntaxError::new(token.span, "expected word")),
        };
        Ok(Word {
            kind,
            span: start..self.tokens[self.index - 1].span.end,
        })
    }
}

fn is_simple_call(command: &Command) -> bool {
    match command {
        Command::Simple(..) => true,
        Command::Redirect(body, _) => is_simple_call(body),
        Command::DataPipe(left, right) => is_simple_call(left) && is_simple_call(right),
        _ => false,
    }
}

fn with_data_stage_redirects(
    command: Command,
    mut leading: Vec<(Redirect, Option<Word>)>,
) -> Command {
    if leading.is_empty() {
        return command;
    }
    match command {
        Command::Simple(words, mut trailing) => {
            leading.append(&mut trailing);
            Command::Simple(words, leading)
        }
        Command::DataPipe(left, right) => {
            Command::DataPipe(Box::new(with_data_stage_redirects(*left, leading)), right)
        }
        command => Command::Redirect(Box::new(command), leading),
    }
}

fn ends_in_substitute(word: &Word) -> bool {
    match &word.kind {
        WordKind::Substitute(..) => true,
        WordKind::Concat(_, right) => ends_in_substitute(right),
        _ => false,
    }
}

fn typed_scalar(mut word: Word) -> Word {
    if let WordKind::Literal(bytes, false) = &word.kind
        && let Ok(text) = std::str::from_utf8(bytes)
        && let Some(scalar) = parse_scalar(text)
    {
        word.kind = WordKind::Scalar(scalar);
    }
    word
}

fn concatenate(left: Word, right: Word) -> Word {
    let span = left.span.start..right.span.end;
    Word {
        span,
        kind: WordKind::Concat(Box::new(left), Box::new(right)),
    }
}

#[cfg(test)]
mod structured_tests {
    use super::*;

    #[test]
    fn editor_command_lookup_enters_result_groups() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let source = "v={read json config.json}";
            assert_eq!(last_argument(source, dialect, true), Some("config.json"));
            assert_eq!(command_literal_at_end(source, 7, dialect, true), Some(3..7));
            assert_eq!(
                adjacent_arguments(source, 12, dialect, true),
                Some((8..12, 13..24))
            );
        }
    }

    #[test]
    fn native_paths_and_result_groups_round_trip() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let source = b"fn f { v={ { parse json null } }; echo $cfg(server, ports, 2)(1 2) $cfg('a,b',) $cfg($key) $cfg(`{printf '%s' a,b},) (ordinary,word) }";
            let tree = parse_with_data(source, dialect, true).unwrap();
            let Command::List(commands) = tree else {
                panic!()
            };
            let [Command::Function(_, Some(body), _)] = commands.as_slice() else {
                panic!()
            };
            let rendered = super::super::format::function_body(body, dialect);
            let mut redefinition = b"fn f ".to_vec();
            redefinition.extend(rendered);
            let tree = parse_with_data(&redefinition, dialect, true).unwrap();
            let Command::List(commands) = tree else {
                panic!()
            };
            let [Command::Function(_, Some(reparsed), _)] = commands.as_slice() else {
                panic!()
            };
            assert_eq!(
                super::super::format::function_body(body, dialect),
                super::super::format::function_body(reparsed, dialect)
            );
            assert!(check_with_data(b"echo $cfg(one two, three)", dialect, true).is_err());
            let mut nested = "key".to_owned();
            for _ in 0..26 {
                nested = format!("$cfg({nested},another)");
            }
            check_with_data(format!("echo {nested}").as_bytes(), dialect, true).unwrap();
        }
    }

    #[test]
    fn native_collection_delimiters_and_typing() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            for source in [
                b"cfg={{one, {{key1: v11}}, three,}}".as_slice(),
                b"cfg={{:}}",
                b"cfg={{}}",
                b"get {{port}} {{host: localhost, port: 80}}",
                b"cfg={{port: (80), host: $hostname,}}",
                b"cfg={{\n# comment\nserver: {{port: 80}},\n}}",
                b"cfg={{'a,b': 'https://example.org:443'}}",
                b"cfg={{`{printf '%s' a:b,c}, (a:b,c), lam{ echo a:b,c }}}",
                b"cfg={{443, $port, '443', 4^43, true, null}}",
            ] {
                check_with_data(source, dialect, true)
                    .unwrap_or_else(|err| panic!("{source:?}: {err}"));
                assert!(check_with_data(source, dialect, false).is_err());
            }
            for source in [
                b"{{echo nested}}".as_slice(),
                b"fn echo_nested {{echo nested}}",
                b"switch (x) {{case x; echo nested}}",
                b"site=https://example.org:443; echo a,b",
            ] {
                check_with_data(source, dialect, true).unwrap();
                check_with_data(source, dialect, false).unwrap();
            }
            for source in [
                b"cfg={{,a}}".as_slice(),
                b"cfg={{a,,b}}",
                b"cfg={{one, key: value}}",
                b"cfg={{key: value, one}}",
                b"cfg={{key:}}",
                b"cfg={{a b}}",
                b"cfg={{a} }",
            ] {
                assert!(
                    check_with_data(source, dialect, true).is_err(),
                    "{source:?}"
                );
            }
            for source in [
                b"cfg={{".as_slice(),
                b"cfg={{host",
                b"cfg={{host: localhost}",
                b"cfg={{a,",
            ] {
                let error = check_with_data(source, dialect, true).unwrap_err();
                assert!(error.is_incomplete(), "{source:?}: {error}");
            }
            let parsed = parse_with_data(
                b"fn sample { yield {{443, $port, '443', 4^43, true, null}} }",
                dialect,
                true,
            )
            .unwrap();
            let printed = super::super::format::function_body(&parsed, dialect);
            assert!(
                printed
                    .windows(b"{{443, $port, '443', 4^43, true, null}}".len())
                    .any(|part| part == b"{{443, $port, '443', 4^43, true, null}}"),
                "{printed:?}"
            );
            check_with_data(&printed, dialect, true).unwrap();
        }
    }

    #[test]
    fn contextual_punctuation_tokens_match_analysis_and_execution() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let source = b"to json {{key:~}}; {{echo a,b a:b a,#}}; to json {{a,# ignore '\n b}}";
            let tokens = lex_with_data(source, dialect, true).unwrap();
            assert_eq!(tokens_for_analysis(source, dialect, true), tokens);
            let (_, errors) = parse_for_analysis(source, dialect, true);
            assert!(errors.is_empty(), "{errors:?}");
            check_with_data(source, dialect, true).unwrap();
            let spelling = |token: &Token| &source[token.span.clone()];
            assert!(
                tokens
                    .iter()
                    .any(|token| token.kind == TokenKind::Op(Op::Colon) && spelling(token) == b":")
            );
            assert!(
                tokens
                    .iter()
                    .any(|token| token.kind == TokenKind::Op(Op::Comma) && spelling(token) == b",")
            );
            for expected in [b"a,b".as_slice(), b"a:b", b"a,#"] {
                assert!(tokens.iter().any(
                    |token| matches!(&token.kind, TokenKind::Word(word, false) if word == expected)
                        && spelling(token) == expected
                ));
            }
            for source in [
                b"if (true) echo **{get else {{else: value}}} else echo wrong".as_slice(),
                b"if (true) for (x in else) echo $x else echo wrong",
                b"if (true) echo $x(else) else echo wrong",
            ] {
                check_with_data(source, dialect, true).unwrap();
            }
        }
    }

    #[test]
    fn underscores_are_ordinary_variable_names() {
        let Command::List(commands) = parse_with_data(
            b"echo $files $_files $__hiddenvar $___hiddenvar $'_hiddenvar'",
            Dialect::Plan9Port,
            true,
        )
        .unwrap() else {
            panic!("expected top-level list")
        };
        let [Command::Simple(words, _)] = commands.as_slice() else {
            panic!("expected simple command")
        };
        for (word, expected) in words[1..].iter().zip([
            b"files".as_slice(),
            b"_files",
            b"__hiddenvar",
            b"___hiddenvar",
            b"_hiddenvar",
        ]) {
            assert!(
                matches!(&word.kind, WordKind::Variable(Op::Var, name, _) if matches!(&name.kind, WordKind::Literal(name, _) if name==expected))
            );
        }
    }

    #[test]
    fn data_pipes_require_simple_stages_and_bind_tighter_than_byte_pipes() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let command = parse_with_data(
                b"read json settings.json|> get (server port) |> to json",
                dialect,
                true,
            )
            .unwrap();
            let Command::List(commands) = command else {
                panic!("expected top-level list");
            };
            assert!(matches!(
                commands.as_slice(),
                [Command::DataPipe(left, right)]
                    if matches!(left.as_ref(), Command::DataPipe(..))
                        && matches!(right.as_ref(), Command::Simple(..))
            ));
            let mixed = parse_with_data(
                b":read json settings.json |> :to rcrs | cat | :read rcrs - |> :to json",
                dialect,
                true,
            )
            .unwrap();
            assert!(matches!(
                mixed,
                Command::List(commands) if matches!(commands.as_slice(),
                    [Command::Pipe(left, 1, 0, right)]
                        if matches!(left.as_ref(), Command::Pipe(first, 1, 0, _)
                            if matches!(first.as_ref(), Command::DataPipe(..)))
                        && matches!(right.as_ref(), Command::DataPipe(..))
                )
            ));
            assert!(check_with_data(b":parse json 42 |> { echo bad }", dialect, true).is_err());
            check_with_data(b"{ parse json 42 |> to rcrs } | cat", dialect, true).unwrap();
            check_with_data(b"parse json 42 |> >log type |> to rcrs", dialect, true).unwrap();
            check_with_data(b"echo '|>' | cat", dialect, true).unwrap();
            assert!(
                !lex(b"echo |>cat", dialect)
                    .unwrap()
                    .iter()
                    .any(|token| token.kind == TokenKind::DataPipe)
            );
        }
    }

    #[test]
    fn leading_redirections_belong_to_their_data_pipe_stage() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let Command::List(commands) = parse_with_data(
                b">first producer >second |> >middle type |> to rcrs >last",
                dialect,
                true,
            )
            .unwrap() else {
                panic!("expected top-level command list");
            };
            let [Command::DataPipe(pair, last)] = commands.as_slice() else {
                panic!("{dialect:?}: expected top-level data pipe, got {commands:?}");
            };
            let Command::DataPipe(first, middle) = pair.as_ref() else {
                panic!("{dialect:?}: expected two earlier stages, got {pair:?}");
            };
            for (stage, expected) in [
                (first, &[b"first".as_slice(), b"second"][..]),
                (middle, &[b"middle".as_slice()][..]),
                (last, &[b"last".as_slice()][..]),
            ] {
                let Command::Simple(_, redirects) = stage.as_ref() else {
                    panic!("{dialect:?}: expected simple stage, got {stage:?}");
                };
                assert_eq!(redirects.len(), expected.len());
                for ((_, target), path) in redirects.iter().zip(expected) {
                    assert!(matches!(
                        target,
                        Some(Word { kind: WordKind::Literal(bytes, false), .. }) if bytes == path
                    ));
                }
            }
        }
    }

    #[test]
    fn data_pipe_spelling_preserves_classic_and_spaced_byte_redirects() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let data = lex_with_data(b"producer|>consumer", dialect, true).unwrap();
            assert_eq!(data[1].kind, TokenKind::DataPipe);
            let classic = lex(b"producer |>out cat", dialect).unwrap();
            assert!(matches!(classic[1].kind, TokenKind::Pipe(..)));
            assert!(matches!(classic[2].kind, TokenKind::Redirect(..)));
            let colon = lex_with_data(b"echo literal:|cat", dialect, true).unwrap();
            assert!(matches!(&colon[1].kind, TokenKind::Word(word, false) if word == b"literal:"));
            assert!(matches!(colon[2].kind, TokenKind::Pipe(..)));

            let command = parse_with_data(b"echo hi | >out cat", dialect, true).unwrap();
            let printed = super::super::format::function_body(&command, dialect);
            let tokens = lex_with_data(&printed, dialect, true).unwrap();
            assert!(
                tokens
                    .iter()
                    .any(|token| matches!(token.kind, TokenKind::Pipe(..)))
            );
            assert!(!tokens.iter().any(|token| token.kind == TokenKind::DataPipe));
            check_with_data(&printed, dialect, true).unwrap();
        }
    }

    #[test]
    fn a_lambda_body_is_one_word_in_a_value_position() {
        let command =
            parse_with_data(b"map lam{ yield $1 } (one two)", Dialect::Plan9Port, true).unwrap();
        let Command::List(commands) = command else {
            panic!("expected top-level list");
        };
        let [Command::Simple(words, _)] = commands.as_slice() else {
            panic!("expected one simple command");
        };
        assert!(matches!(
            words.as_slice(),
            [
                Word {
                    kind: WordKind::Literal(..),
                    ..
                },
                Word {
                    kind: WordKind::Lambda(_),
                    ..
                },
                Word {
                    kind: WordKind::List(_),
                    ..
                },
            ]
        ));
    }

    #[test]
    fn lambda_adjacency_preserves_scoped_assignments() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            for (source, structured) in [
                (b"f=lam { echo $f }".as_slice(), true),
                (b"f=lam{ echo $f }".as_slice(), false),
            ] {
                let Command::List(commands) = parse_with_data(source, dialect, structured).unwrap()
                else {
                    panic!("expected top-level list");
                };
                assert!(matches!(
                    commands.as_slice(),
                    [Command::Assign(_, Word { kind: WordKind::Literal(text, false), .. }, Some(_))]
                        if text == b"lam"
                ));
            }

            let command = parse_with_data(b"f=lam{ echo $1 }", dialect, true).unwrap();
            let printed = super::super::format::function_body(&command, dialect);
            assert!(printed.windows(4).any(|part| part == b"lam{"));
            let Command::List(commands) = command else {
                panic!("expected top-level list");
            };
            assert!(matches!(
                commands.as_slice(),
                [Command::Assign(
                    _,
                    Word {
                        kind: WordKind::Lambda(_),
                        ..
                    },
                    None
                )]
            ));

            let Command::List(commands) =
                parse_with_data(b"f=$lam{ echo $f }", dialect, true).unwrap()
            else {
                panic!("expected top-level list");
            };
            assert!(matches!(
                commands.as_slice(),
                [Command::Assign(_, Word { kind: WordKind::Variable(Op::Var, name, None), .. }, Some(_))]
                    if matches!(&name.kind, WordKind::Literal(text, false) if text == b"lam")
            ));
        }
    }
}

#[cfg(test)]
#[test]
fn transpose_argument_spans_do_not_cross_redirections_or_pipes() {
    let source = "echo 'first arg'   second >/tmp/output third | echo final";
    let cursor = source.find("second").unwrap();
    let (first, second) = adjacent_arguments(source, cursor, Dialect::Plan9Port, true).unwrap();
    assert_eq!(&source[first], "'first arg'");
    assert_eq!(&source[second], "second");
    for word in ["/tmp/output", "third", "final"] {
        let cursor = source.find(word).unwrap() + 1;
        assert!(adjacent_arguments(source, cursor, Dialect::Plan9Port, true).is_none());
    }
}

#[cfg(test)]
#[test]
fn pipeline_stages_respect_quotes_heredocs_lambdas_and_incomplete_tails() {
    // Nested |> inside lam{...} and quoted pipe must not split stages.
    let source = ":read json 'a | b |> c' |> :filter lam{ :get status $1 |> ':eq?' failed } |> :map lam{ :get name $1 }";
    let (stages, index) = pipeline_stages(
        source,
        source.find(":filter").unwrap() + 2,
        Dialect::Plan9Port,
        true,
    );
    assert_eq!(stages.len(), 3);
    assert_eq!(index, Some(1));
    assert_eq!(
        &source[stages[0].start_byte..stages[0].end_byte],
        ":read json 'a | b |> c'"
    );
    assert_eq!(stages[0].pipe_before, None);
    assert!(stages[0].complete);
    assert_eq!(
        &source[stages[1].start_byte..stages[1].end_byte],
        ":filter lam{ :get status $1 |> ':eq?' failed }"
    );
    assert_eq!(stages[1].pipe_before, Some(StagePipe::Data));
    assert!(stages[1].complete);
    assert_eq!(
        &source[stages[2].start_byte..stages[2].end_byte],
        ":map lam{ :get name $1 }"
    );
    assert_eq!(stages[2].pipe_before, Some(StagePipe::Data));
    assert!(stages[2].complete);

    // Incomplete trailing stage keeps earlier stages complete.
    let incomplete = ":read json jobs.json |> :filter lam{ :get team $1";
    let (stages, index) = pipeline_stages(incomplete, 5, Dialect::Plan9Port, true);
    assert_eq!(stages.len(), 2);
    assert_eq!(index, Some(0));
    assert!(stages[0].complete);
    assert!(!stages[1].complete);

    // Trailing |> with empty next stage.
    let trailing = ":read json jobs.json |> ";
    let (stages, index) = pipeline_stages(trailing, trailing.len(), Dialect::Plan9Port, true);
    assert_eq!(stages.len(), 2);
    assert_eq!(index, Some(1));
    assert!(stages[0].complete);
    assert!(!stages[1].complete);

    // Heredoc containing pipes must not split stages.
    let heredoc = "cat <<EOF | grep ok\na | b |> c\nEOF\n";
    let (stages, index) = pipeline_stages(heredoc, 0, Dialect::Plan9Port, true);
    assert_eq!(stages.len(), 2);
    assert_eq!(index, Some(0));
    assert_eq!(
        &heredoc[stages[0].start_byte..stages[0].end_byte],
        "cat <<EOF"
    );
    assert_eq!(
        &heredoc[stages[1].start_byte..stages[1].end_byte],
        "grep ok"
    );
    assert_eq!(stages[1].pipe_before, Some(StagePipe::Byte));
    assert!(stages[0].complete);
    assert!(stages[1].complete);

    // Multiline pipeline with newline after |>.
    let multiline = ":read json jobs.json |>\n    :count";
    let (stages, index) = pipeline_stages(multiline, multiline.len(), Dialect::Plan9Port, true);
    assert_eq!(stages.len(), 2);
    assert_eq!(index, Some(1));
    assert!(stages[0].complete);
    assert!(stages[1].complete);

    // Empty source yields no stages.
    let (stages, index) = pipeline_stages("   ", 1, Dialect::Plan9Port, true);
    assert!(stages.is_empty());
    assert_eq!(index, None);
}

#[cfg(test)]
#[test]
fn inspectable_prefix_validates_finite_native_data_pipelines() {
    let source =
        ":read json jobs.json |> :filter lam{ :get status $1 |> ':eq?' failed } |> :map lam{";
    // Cursor in stage 1 captures stages 0..=1 even though stage 2 is incomplete.
    let (prefix, idx) = inspectable_data_pipeline_prefix(
        source,
        source.find(":filter").unwrap(),
        Dialect::Plan9Port,
        true,
    )
    .unwrap();
    assert_eq!(idx, 1);
    assert_eq!(
        prefix,
        ":read json jobs.json |> :filter lam{ :get status $1 |> ':eq?' failed }"
    );

    // Cursor in incomplete stage 2 fails cleanly.
    assert!(
        inspectable_data_pipeline_prefix(source, source.len(), Dialect::Plan9Port, true).is_err()
    );

    // Byte pipe is rejected.
    assert!(
        inspectable_data_pipeline_prefix("echo hi | cat", 12, Dialect::Plan9Port, true).is_err()
    );

    // Redirections are rejected.
    assert!(
        inspectable_data_pipeline_prefix(
            ":read json jobs.json |> :to json > out.json",
            40,
            Dialect::Plan9Port,
            true
        )
        .is_err()
    );

    // Classic mode is rejected.
    assert!(inspectable_data_pipeline_prefix("echo hi", 2, Dialect::Plan9Port, false).is_err());
}
