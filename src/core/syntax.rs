use super::{Dialect, Error};
use crate::data::{self, Value};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Word(Vec<u8>, bool),
    Data(Value),
    Project,
    Op(Op),
    Redirect(Redirect),
    Pipe(i32, i32),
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

pub fn lex(source: &[u8], dialect: Dialect) -> Result<Vec<Token>, Error> {
    lex_with_data(source, dialect, false)
}

pub fn lex_with_data(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<Vec<Token>, Error> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut here: Vec<usize> = Vec::new();
    let mut i = 0;
    let mut var = false;
    while i < source.len() {
        let start = i;
        let ch = source[i];
        i += 1;
        let next = source.get(i).copied();
        let after_var = std::mem::take(&mut var);
        if structured_data && starts_shell_word(&tokens, start) {
            if ch == b':' && matches!(next, Some(b'[' | b'{')) {
                let (value, consumed) = data::literal(&source[start..]).map_err(|error| {
                    let offset = start + error.offset;
                    if error.incomplete {
                        Error::incomplete(offset, error.message)
                    } else {
                        Error::new(offset..(offset + 1).min(source.len()), error.message)
                    }
                })?;
                i = start + consumed;
                tokens.push(Token {
                    kind: TokenKind::Data(value),
                    span: start..i,
                });
                continue;
            }
            if source[start..].starts_with(b"words{") {
                i = start + b"words".len();
                tokens.push(Token {
                    kind: TokenKind::Project,
                    span: start..i,
                });
                continue;
            }
        }
        let op = match ch {
            0 => return Err(Error::new(start..i, "NUL in source")),
            b' ' | b'\t' | b'\r' => continue,
            b'\\' if next == Some(b'\n') => {
                i += 1;
                if i == source.len() {
                    return Err(Error::incomplete(i, "escaped newline requires more input"));
                }
                continue;
            }
            b'#' => {
                while i < source.len() && source[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'\n' => {
                let newline = i;
                for redirect in here.drain(..) {
                    let marker = here_marker(&tokens, redirect)?;
                    let body_start = i;
                    let body_end = loop {
                        if i >= source.len() {
                            return Err(Error::incomplete(i, "heredoc incomplete"));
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
            b'{' => Op::LeftBrace,
            b'}' => Op::RightBrace,
            b'(' => Op::LeftParen,
            b')' => Op::RightParen,
            b'=' => Op::Eq,
            b'^' => Op::Concat,
            b'!' => Op::Not,
            b'@' => Op::Subshell,
            b'~' => Op::Match,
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
            b'\'' => {
                let mut word = Vec::new();
                loop {
                    let Some(&byte) = source.get(i) else {
                        return Err(Error::incomplete(
                            i,
                            if dialect == Dialect::Rakitzis {
                                "eof in quoted string"
                            } else {
                                "unclosed quote"
                            },
                        ));
                    };
                    i += 1;
                    if byte == b'\'' {
                        if source.get(i) != Some(&b'\'') {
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
        tokens.push(Token {
            kind: TokenKind::Op(op),
            span: start..i,
        });
    }
    if let Some(redirect) = here.first().copied() {
        if tokens.get(redirect + 1).is_some() {
            here_marker(&tokens, redirect)?;
        }
        return Err(Error::incomplete(source.len(), "heredoc incomplete"));
    }
    Ok(tokens)
}

fn starts_shell_word(tokens: &[Token], start: usize) -> bool {
    tokens.last().is_none_or(|previous| {
        previous.span.end != start
            || !matches!(
                previous.kind,
                TokenKind::Word(..)
                    | TokenKind::Data(_)
                    | TokenKind::Op(Op::Var | Op::Count | Op::Join | Op::RightBrace)
            )
    })
}

fn descriptor(source: &[u8], i: &mut usize, message: &'static str) -> Result<i32, Error> {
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
        .map_err(|_| Error::new(start..*i, "descriptor too large"))
}

fn delimiter(
    source: &[u8],
    i: &mut usize,
    delimiter: u8,
    message: &'static str,
) -> Result<(), Error> {
    if source.get(*i) == Some(&delimiter) {
        *i += 1;
        Ok(())
    } else {
        Err(scan_error(source, *i, message))
    }
}

fn scan_error(source: &[u8], index: usize, message: &'static str) -> Error {
    if index == source.len() {
        Error::incomplete(index, message)
    } else {
        Error::new(index..index + 1, message)
    }
}

fn here_marker(tokens: &[Token], redirect: usize) -> Result<(Vec<u8>, bool), Error> {
    let Some(marker) = tokens.get(redirect + 1) else {
        return Err(Error::incomplete(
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
        Err(Error::eval("eof-marker not a single literal word"))
    }
}

pub(crate) fn var_byte(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || ch == b'_' || ch == b'*' || ch >= 128
}

fn word_delimiter(ch: u8) -> bool {
    b" \t\r\n;{}()&|^=<>`$'".contains(&ch)
}

#[derive(Clone, Debug)]
pub(super) struct Word {
    pub span: Range<usize>,
    pub kind: WordKind,
}

#[derive(Clone, Debug)]
pub(super) enum WordKind {
    Literal(Vec<u8>, bool),
    Data(Value),
    Lambda(Box<Command>),
    Words(Box<Command>),
    List(Vec<Word>),
    Concat(Box<Word>, Box<Word>),
    Variable(Op, Box<Word>, Option<Vec<Word>>),
    Substitute(Option<Box<Word>>, Box<Command>),
    ProcessSubstitute(RedirectKind, Box<Command>),
}

#[derive(Clone, Debug)]
pub(super) enum Command {
    Simple(Vec<Word>, Vec<(Redirect, Option<Word>)>),
    List(Vec<Command>),
    Assign(Word, Word, Option<Box<Command>>),
    Bind(Vec<u8>, BindSource),
    Redirect(Box<Command>, Vec<(Redirect, Option<Word>)>),
    If(Box<Command>, Box<Command>, Option<Box<Command>>),
    IfNot(Box<Command>),
    For(Word, Option<Vec<Word>>, Box<Command>),
    While(Box<Command>, Box<Command>),
    Switch(Word, Vec<Command>),
    Function(Vec<Word>, Option<Box<Command>>),
    Match(Word, Vec<Word>),
    And(Box<Command>, Box<Command>),
    Or(Box<Command>, Box<Command>),
    Pipe(Box<Command>, i32, i32, Box<Command>),
    Not(Box<Command>),
    Subshell(Box<Command>),
    Background(Box<Command>),
}

#[derive(Clone, Debug)]
pub(super) enum BindSource {
    Literal(Word),
    Call(Box<Command>),
}

pub fn check(source: &[u8], dialect: Dialect) -> Result<(), Error> {
    check_with_data(source, dialect, false)
}

pub fn check_with_data(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<(), Error> {
    parse_with_data(source, dialect, structured_data).map(|_| ())
}

pub(super) fn parse(source: &[u8], dialect: Dialect) -> Result<Command, Error> {
    parse_with_data(source, dialect, false)
}

pub(super) fn parse_with_data(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<Command, Error> {
    let tokens = lex_with_data(source, dialect, structured_data)?;
    Parser {
        source,
        tokens,
        index: 0,
        eof: source.len(),
        dialect,
        structured_data,
    }
    .list(None)
}

struct Parser<'a> {
    source: &'a [u8],
    tokens: Vec<Token>,
    index: usize,
    eof: usize,
    dialect: Dialect,
    structured_data: bool,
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

    fn error(&self, message: &'static str) -> Error {
        let mut error = if self.peek().is_some() {
            Error::new(self.span(), message)
        } else {
            Error::incomplete(self.eof, message)
        };
        if self.dialect == Dialect::Rakitzis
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
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, op: Op, message: &'static str) -> Result<(), Error> {
        self.take(op)
            .then_some(())
            .ok_or_else(|| self.error(message))
    }

    fn keyword(&mut self, keyword: &[u8]) -> bool {
        if matches!(self.peek(), Some(TokenKind::Word(text, false)) if text == keyword)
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
        {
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

    fn list(&mut self, close: Option<Op>) -> Result<Command, Error> {
        let mut commands = Vec::new();
        loop {
            if self.take(Op::Newline) || self.take(Op::Semi) {
                continue;
            }
            if let Some(close) = close {
                if self.take(close) {
                    return Ok(Command::List(commands));
                }
            } else if self.peek().is_none() {
                return Ok(Command::List(commands));
            }
            let mut command = self.command(0)?;
            if self.take(Op::Background) {
                if has_ungrouped_binding(&command) {
                    return Err(Error::new(
                        self.tokens[self.index - 1].span.clone(),
                        "a structured binding cannot run in the background",
                    ));
                }
                command = Command::Background(Box::new(command));
            } else if !self.take(Op::Semi) && !self.take(Op::Newline) {
                if let Some(close) = close {
                    self.expect(close, "expected command separator or closing delimiter")?;
                } else if self.peek().is_some() {
                    return Err(self.error("expected command separator"));
                }
                commands.push(command);
                return Ok(Command::List(commands));
            }
            commands.push(command);
        }
    }

    fn command(&mut self, min: u8) -> Result<Command, Error> {
        let mut left = self.prefix()?;
        loop {
            let (priority, operator) = match self.peek() {
                Some(TokenKind::Op(op @ (Op::And | Op::Or))) => (1, TokenKind::Op(*op)),
                Some(TokenKind::Pipe(from, to)) => (3, TokenKind::Pipe(*from, *to)),
                _ => break,
            };
            if priority < min {
                break;
            }
            let operator_span = self.span();
            self.index += 1;
            self.newline();
            let right = self.command(priority + 1)?;
            left = match operator {
                TokenKind::Op(Op::And) => Command::And(Box::new(left), Box::new(right)),
                TokenKind::Op(Op::Or) => Command::Or(Box::new(left), Box::new(right)),
                TokenKind::Pipe(from, to) => {
                    if has_ungrouped_binding(&left) || has_ungrouped_binding(&right) {
                        return Err(Error::new(
                            operator_span,
                            "a structured binding cannot be a pipeline stage",
                        ));
                    }
                    Command::Pipe(Box::new(left), from, to, Box::new(right))
                }
                _ => unreachable!(),
            };
        }
        Ok(left)
    }

    fn prefix(&mut self) -> Result<Command, Error> {
        if self.take(Op::LeftBrace) {
            let body = self.list(Some(Op::RightBrace))?;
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
            if self.dialect == Dialect::Plan9Port && self.keyword(b"not") {
                self.newline();
                return Ok(Command::IfNot(Box::new(self.command(0)?)));
            }
            let condition = self.condition()?;
            self.newline();
            let yes = self.command(0)?;
            let mut no = None;
            if self.dialect == Dialect::Rakitzis {
                let before = self.index;
                self.newline();
                if self.reserved(b"else") {
                    self.newline();
                    no = Some(Box::new(self.command(0)?));
                } else {
                    self.index = before;
                }
            }
            return Ok(Command::If(Box::new(condition), Box::new(yes), no));
        }
        if self.reserved(b"while") {
            let condition = self.condition()?;
            self.newline();
            return Ok(Command::While(
                Box::new(condition),
                Box::new(self.command(0)?),
            ));
        }
        if self.reserved(b"for") {
            self.expect(Op::LeftParen, "expected for header")?;
            let name = self.word()?;
            let values = if self.reserved(b"in") {
                Some(self.words()?)
            } else {
                None
            };
            self.expect(Op::RightParen, "expected ) after for header")?;
            self.newline();
            return Ok(Command::For(name, values, Box::new(self.command(0)?)));
        }
        if self.reserved(b"switch") {
            let word = self.word()?;
            self.newline();
            self.expect(Op::LeftBrace, "expected switch body")?;
            let Command::List(commands) = self.list(Some(Op::RightBrace))? else {
                unreachable!()
            };
            return Ok(Command::Switch(word, commands));
        }
        if self.keyword(b"fn") {
            let names = self.words()?;
            let body = if self.take(Op::LeftBrace) {
                Some(Box::new(self.list(Some(Op::RightBrace))?))
            } else {
                None
            };
            return Ok(Command::Function(names, body));
        }
        let redirects = self.redirects()?;
        if !redirects.is_empty() {
            let cmd = if self.at_end() {
                Command::List(Vec::new())
            } else {
                self.command(if self.dialect == Dialect::Rakitzis {
                    4
                } else {
                    2
                })?
            };
            return Ok(Command::Redirect(Box::new(cmd), redirects));
        }
        let first = self.word()?;
        if self.structured_data
            && let WordKind::Literal(name, false) = &first.kind
            && bare_binding_name(name)
            && self.take_binding_operator(first.span.end)
        {
            self.newline();
            let source = if matches!(self.peek(), Some(TokenKind::Data(_))) || self.at_lambda() {
                let literal = self.atom()?;
                if !self.at_end() {
                    return Err(self.error("unexpected word after structured literal binding"));
                }
                BindSource::Literal(literal)
            } else {
                BindSource::Call(Box::new(self.value_call()?))
            };
            return Ok(Command::Bind(name.clone(), source));
        }
        if self.take(Op::Eq) {
            let value = self.word()?;
            let body = if self.at_end() {
                None
            } else {
                Some(Box::new(self.command(2)?))
            };
            return Ok(Command::Assign(first, value, body));
        }
        let mut words = vec![first];
        let mut redirects = Vec::new();
        while !self.at_end() {
            if let Some(redirection) = self.redirect()? {
                redirects.push(redirection);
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
        Ok(Command::Simple(words, redirects))
    }

    fn take_binding_operator(&mut self, name_end: usize) -> bool {
        let Some([colon, eq]) = self.tokens.get(self.index..self.index + 2) else {
            return false;
        };
        if matches!(&colon.kind, TokenKind::Word(text, false) if text == b":")
            && eq.kind == TokenKind::Op(Op::Eq)
            && colon.span.start > name_end
            && self.source[name_end..colon.span.start]
                .iter()
                .all(u8::is_ascii_whitespace)
            && colon.span.end == eq.span.start
            && self
                .source
                .get(eq.span.end)
                .is_none_or(u8::is_ascii_whitespace)
        {
            self.index += 2;
            true
        } else {
            false
        }
    }

    fn at_lambda(&self) -> bool {
        self.structured_data
            && matches!(self.peek(), Some(TokenKind::Word(text, false)) if text == b":fn")
            && matches!(
                self.tokens.get(self.index + 1).map(|token| &token.kind),
                Some(TokenKind::Op(Op::LeftBrace))
            )
    }

    fn value_call(&mut self) -> Result<Command, Error> {
        let span = self.span();
        let command = self.prefix()?;
        if is_simple_call(&command) {
            Ok(command)
        } else {
            Err(Error::new(
                span,
                "expected a simple command producing a value",
            ))
        }
    }

    fn at_end(&self) -> bool {
        matches!(
            self.peek(),
            None | Some(
                TokenKind::Pipe(..)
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
        ) || self.dialect == Dialect::Rakitzis
            && matches!(self.peek(), Some(TokenKind::Word(text, false)) if text == b"else")
    }

    fn condition(&mut self) -> Result<Command, Error> {
        self.expect(Op::LeftParen, "expected condition in parentheses")?;
        self.list(Some(Op::RightParen))
    }

    fn redirects(&mut self) -> Result<Vec<(Redirect, Option<Word>)>, Error> {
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

    fn redirect(&mut self) -> Result<Option<(Redirect, Option<Word>)>, Error> {
        let Some(TokenKind::Redirect(redirect)) = self.peek().cloned() else {
            return Ok(None);
        };
        if self.process_substitution() {
            return Ok(None);
        }
        self.index += 1;
        let word = if matches!(redirect.kind, RedirectKind::Dup | RedirectKind::Close) {
            None
        } else {
            Some(self.word()?)
        };
        Ok(Some((redirect, word)))
    }

    fn can_word(&self) -> bool {
        matches!(
            self.peek(),
            Some(
                TokenKind::Word(..)
                    | TokenKind::Data(_)
                    | TokenKind::Project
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
        ) || self.process_substitution()
    }

    fn words(&mut self) -> Result<Vec<Word>, Error> {
        let mut words = Vec::new();
        while self.can_word() && !self.at_end() {
            words.push(self.word()?);
        }
        Ok(words)
    }

    fn word(&mut self) -> Result<Word, Error> {
        let mut word = self.atom()?;
        loop {
            if !self.take(Op::Concat)
                && !(self.can_word()
                    && self.span().start == word.span.end
                    && (self.dialect == Dialect::Plan9Port && ends_in_substitute(&word)
                        || !matches!(
                            self.tokens[self.index - 1].kind,
                            TokenKind::Op(Op::RightBrace | Op::RightParen)
                        ))
                    && self.peek() != Some(&TokenKind::Op(Op::LeftParen)))
            {
                break;
            }
            word = concatenate(word, self.atom()?);
        }
        Ok(word)
    }

    fn atom(&mut self) -> Result<Word, Error> {
        let start = self.span().start;
        let Some(token) = self.tokens.get(self.index).cloned() else {
            return Err(self.error("expected word"));
        };
        let can_process = self.process_substitution();
        let lambda = self.at_lambda();
        self.index += 1;
        let kind = match token.kind {
            TokenKind::Word(..) if lambda => {
                self.expect(Op::LeftBrace, "expected lambda body")?;
                WordKind::Lambda(Box::new(self.list(Some(Op::RightBrace))?))
            }
            TokenKind::Data(value) => WordKind::Data(value),
            TokenKind::Project => {
                self.expect(Op::LeftBrace, "expected words projection body")?;
                self.newline();
                let body = self.value_call()?;
                self.newline();
                self.expect(Op::RightBrace, "expected } after words projection")?;
                WordKind::Words(Box::new(body))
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
                WordKind::List(items)
            }
            TokenKind::Op(op @ (Op::Var | Op::Count | Op::Join)) => {
                let name = self.atom()?;
                let subscript = if self.span().start == name.span.end && self.take(Op::LeftParen) {
                    let items = self.words()?;
                    self.expect(Op::RightParen, "expected ) after subscript")?;
                    Some(items)
                } else {
                    None
                };
                WordKind::Variable(op, Box::new(name), subscript)
            }
            TokenKind::Op(op @ (Op::Substitute | Op::SplitSubstitute)) => {
                let separator = if op == Op::SplitSubstitute {
                    Some(Box::new(self.word()?))
                } else {
                    None
                };
                let body = if self.take(Op::LeftBrace) {
                    self.list(Some(Op::RightBrace))?
                } else if self.dialect == Dialect::Rakitzis {
                    Command::Simple(vec![self.atom()?], Vec::new())
                } else {
                    return Err(self.error("expected command substitution body"));
                };
                WordKind::Substitute(separator, Box::new(body))
            }
            TokenKind::Redirect(redirect) if can_process => {
                self.index += 1;
                WordKind::ProcessSubstitute(
                    redirect.kind,
                    Box::new(self.list(Some(Op::RightBrace))?),
                )
            }
            _ => return Err(Error::new(token.span, "expected word")),
        };
        Ok(Word {
            kind,
            span: start..self.tokens[self.index - 1].span.end,
        })
    }
}

fn bare_binding_name(name: &[u8]) -> bool {
    name.first()
        .is_some_and(|&first| var_byte(first) && first != b'*' && !first.is_ascii_digit())
        && name.iter().all(|&byte| var_byte(byte) && byte != b'*')
}

fn is_simple_call(command: &Command) -> bool {
    match command {
        Command::Simple(..) => true,
        Command::Redirect(body, _) => is_simple_call(body),
        _ => false,
    }
}

fn has_ungrouped_binding(command: &Command) -> bool {
    match command {
        Command::Bind(..) => true,
        Command::And(left, right) | Command::Or(left, right) => {
            has_ungrouped_binding(left) || has_ungrouped_binding(right)
        }
        Command::Redirect(body, _) | Command::Not(body) => has_ungrouped_binding(body),
        _ => false,
    }
}

fn ends_in_substitute(word: &Word) -> bool {
    match &word.kind {
        WordKind::Substitute(..) => true,
        WordKind::Concat(_, right) => ends_in_substitute(right),
        _ => false,
    }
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
    fn a_binding_precedes_boolean_operators_and_keeps_rhs_redirects() {
        let command = parse_with_data(
            b"cfg := read json settings.json >log && printf ok",
            Dialect::Plan9Port,
            true,
        )
        .unwrap();
        let Command::List(commands) = command else {
            panic!("expected top-level list");
        };
        let [Command::And(left, right)] = commands.as_slice() else {
            panic!("expected a single and-command");
        };
        let Command::Bind(name, BindSource::Call(body)) = left.as_ref() else {
            panic!("expected command result binding before &&");
        };
        assert_eq!(name, b"cfg");
        assert!(matches!(
            body.as_ref(),
            Command::Simple(_, redirects) if redirects.len() == 1
        ));
        assert!(matches!(right.as_ref(), Command::Simple(..)));
    }

    #[test]
    fn a_lambda_body_is_one_word_in_a_value_position() {
        let command =
            parse_with_data(b"map :fn { yield $1 } :[one two]", Dialect::Plan9Port, true).unwrap();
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
                    kind: WordKind::Data(Value::Vector(..)),
                    ..
                },
            ]
        ));
    }
}
