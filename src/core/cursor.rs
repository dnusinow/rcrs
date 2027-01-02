//! Syntax-oriented cursor context and rc word quoting shared by analysis,
//! completion, and the interactive editor.
use super::{
    Dialect,
    syntax::{Op, RedirectKind, Token, TokenKind, lex_with_data, var_byte},
};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Command,
    Argument,
    Redirect,
    Variable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub cursor: usize,
    pub replace: Range<usize>,
    pub command: Option<String>,
    pub arguments: Vec<String>,
    pub position: Position,
    pub prefix: String,
    pub quoted: bool,
}

fn tolerant(source: &str, dialect: Dialect, structured: bool) -> Option<Vec<Token>> {
    match lex_with_data(source.as_bytes(), dialect, structured) {
        Ok(tokens) => Some(tokens),
        Err(error) if error.is_incomplete() && error.message.contains("quote") => {
            let mut closed = source.to_owned();
            closed.push('\'');
            let mut tokens = lex_with_data(closed.as_bytes(), dialect, structured)
                .or_else(|error| {
                    if !structured {
                        return Err(error);
                    }
                    closed.pop();
                    closed.push('"');
                    lex_with_data(closed.as_bytes(), dialect, structured)
                })
                .ok()?;
            tokens.last_mut()?.span.end = source.len();
            Some(tokens)
        }
        Err(_) => None,
    }
}

fn word(
    tokens: &[Token],
    span: Range<usize>,
    source: &str,
    dialect: Dialect,
    structured: bool,
) -> Option<String> {
    let mut raw = Vec::new();
    for token in tokens {
        let TokenKind::Word(value, _) = &token.kind else {
            continue;
        };
        if token.span.start >= span.end {
            break;
        }
        if token.span.end <= span.end {
            raw.extend(value);
        } else {
            for fragment in tolerant(&source[token.span.start..span.end], dialect, structured)? {
                if let TokenKind::Word(value, _) = fragment.kind {
                    raw.extend(value);
                }
            }
        }
    }
    String::from_utf8(raw).ok()
}

pub fn context(source: &str, cursor: usize, dialect: Dialect) -> Option<Context> {
    context_with_mode(source, cursor, dialect, true)
}

pub fn context_with_mode(
    source: &str,
    cursor: usize,
    dialect: Dialect,
    structured: bool,
) -> Option<Context> {
    if !source.is_char_boundary(cursor) {
        return None;
    }
    let tokens = tolerant(source, dialect, structured)?;
    let mut ctx = Context {
        cursor,
        replace: cursor..cursor,
        command: None,
        arguments: Vec::new(),
        position: Position::Command,
        prefix: String::new(),
        quoted: false,
    };
    let mut pending_redirect = false;
    let mut variable_at = None;
    let mut assignment = false;
    let mut last_end = 0;
    let mut index = 0;
    while let Some(token) = tokens.get(index).filter(|token| token.span.start <= cursor) {
        last_end = token.span.end;
        match &token.kind {
            TokenKind::Word(_, _) => {
                let start = token.span.start;
                let mut end = token.span.end;
                let begin = index;
                while variable_at != Some(start)
                    && tokens.get(index + 1).is_some_and(|next| {
                        matches!(next.kind, TokenKind::Word(_, _)) && next.span.start == end
                    })
                {
                    index += 1;
                    end = tokens[index].span.end;
                }
                last_end = end;
                if cursor <= end {
                    ctx.position = if variable_at == Some(start) {
                        Position::Variable
                    } else if pending_redirect {
                        Position::Redirect
                    } else if ctx.command.is_none() && !assignment {
                        Position::Command
                    } else {
                        Position::Argument
                    };
                    ctx.prefix = word(
                        &tokens[begin..=index],
                        start..cursor,
                        source,
                        dialect,
                        structured,
                    )?;
                    ctx.replace = start..end;
                    ctx.quoted = tokens[begin..=index].iter().any(|token| {
                        matches!(token.kind, TokenKind::Word(_, true)) && token.span.start <= cursor
                    });
                    return Some(ctx);
                }
                if pending_redirect || assignment {
                    pending_redirect = false;
                    assignment = false;
                } else if tokens.get(index + 1).is_some_and(|next| {
                    next.kind == TokenKind::Op(Op::Eq)
                        && next.span.start == end
                        && ctx.command.is_none()
                }) {
                    assignment = true;
                } else {
                    let value = word(
                        &tokens[begin..=index],
                        start..end,
                        source,
                        dialect,
                        structured,
                    )?;
                    if ctx.command.is_none() {
                        ctx.command = Some(value);
                    } else {
                        ctx.arguments.push(value);
                    }
                }
                variable_at = None;
            }
            TokenKind::Pipe(..)
            | TokenKind::DataPipe
            | TokenKind::Op(
                Op::Semi
                | Op::Newline
                | Op::And
                | Op::Or
                | Op::Background
                | Op::LeftBrace
                | Op::RightBrace,
            ) => {
                ctx.command = None;
                ctx.arguments.clear();
                pending_redirect = false;
                variable_at = None;
            }
            TokenKind::Op(Op::LeftParen)
                if matches!(ctx.command.as_deref(), Some("if" | "while")) =>
            {
                ctx.command = None;
                ctx.arguments.clear();
                pending_redirect = false;
                variable_at = None;
            }
            TokenKind::Redirect(redirect) => {
                pending_redirect = matches!(
                    redirect.kind,
                    RedirectKind::Read
                        | RedirectKind::Write
                        | RedirectKind::Append
                        | RedirectKind::ReadWrite
                );
                if redirect.kind == RedirectKind::Here {
                    // The lexer skips the body in a complete draft. Check the
                    // prefix too, since the cursor itself may be in that body.
                    lex_with_data(&source.as_bytes()[..cursor], dialect, structured).ok()?;
                    pending_redirect = true;
                } else if redirect.kind == RedirectKind::HereString {
                    return None;
                }
            }
            TokenKind::Op(Op::Var | Op::Join | Op::Count) => {
                variable_at = Some(token.span.end);
            }
            _ => {}
        }
        // A cursor inside an operator has no editable word.
        if token.span.start < cursor && cursor < token.span.end {
            return None;
        }
        index += 1;
    }
    if source
        .get(last_end..cursor)?
        .rsplit('\n')
        .next()?
        .contains('#')
    {
        return None;
    }
    ctx.position = if variable_at == Some(cursor) {
        Position::Variable
    } else if pending_redirect {
        Position::Redirect
    } else if ctx.command.is_some() {
        Position::Argument
    } else {
        Position::Command
    };
    Some(ctx)
}

pub fn quote(value: &str) -> String {
    if !value.is_empty()
        && value.bytes().all(|byte| {
            !byte.is_ascii_whitespace() && !b"\0;{}()&|^=<>`#!@~$'\"\\*?[".contains(&byte)
        })
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "''"))
    }
}

/// Source edit that removes the path component before the cursor.
pub fn path_component_edit(
    source: &str,
    cursor: usize,
    dialect: Dialect,
    structured: bool,
) -> Option<(Range<usize>, String)> {
    let context = context_with_mode(source, cursor, dialect, structured)?;
    // Delimiters are absent from the decoded prefix, so a trailing slash
    // counts as trailing even when followed by a closing quote in the draft.
    let slash_number = context.prefix.trim_end_matches('/').matches('/').count();
    let word_start = context.replace.start;
    let (slash, _) = source[word_start..cursor]
        .match_indices('/')
        .nth(slash_number.checked_sub(1)?)?;
    let mut start = word_start + slash + 1;
    let mut end = cursor;
    let tokens = tolerant(source, dialect, structured)?;
    let mut replacement = String::new();
    let mut retained_close = None;
    for token in tokens.iter().filter(|token| {
        token.span.start < cursor
            && token.span.end > word_start + slash
            && matches!(token.kind, TokenKind::Word(_, true))
            && matches!(source.as_bytes()[token.span.start], b'\'' | b'"')
    }) {
        let opening = token.span.start;
        let delimiter = source.as_bytes()[opening] as char;
        let literal = &source.as_bytes()[token.span.clone()];
        // Tolerant lexing can synthesize the last closing quote. A standalone
        // check of the original fragment distinguishes it from a real one.
        let closed = lex_with_data(literal, dialect, structured).is_ok();
        let content_end = token.span.end - usize::from(closed);
        if (opening + 1..content_end).contains(&cursor)
            && source.as_bytes()[cursor] == delimiter as u8
            && source.as_bytes()[opening + 1..cursor]
                .iter()
                .rev()
                .take_while(|&&byte| byte == delimiter as u8)
                .count()
                % 2
                == 1
        {
            end += 1;
        }
        if start == opening {
            start += 1;
        }
        if opening < start && closed && (content_end..token.span.end).contains(&start) {
            start = token.span.end;
            retained_close = Some(delimiter);
        }
        if opening < start && closed && content_end < end && start < token.span.end {
            if end == token.span.end {
                end = content_end;
            } else {
                replacement.push(delimiter);
                retained_close = Some(delimiter);
            }
        } else if opening >= start && cursor < token.span.end {
            if retained_close == Some(delimiter) {
                replacement.push('^');
            }
            replacement.push(delimiter);
            retained_close = None;
        }
    }
    if retained_close.is_some_and(|delimiter| {
        tokens.iter().any(|token| {
            token.span.start == end
                && matches!(token.kind, TokenKind::Word(_, true))
                && source.as_bytes()[end] == delimiter as u8
        })
    }) {
        replacement.push('^');
    }
    (start < end).then_some((start..end, replacement))
}

pub fn picker_replacement(
    source: &str,
    cursor: usize,
    dialect: Dialect,
    structured: bool,
) -> Option<Range<usize>> {
    let context = context_with_mode(source, cursor, dialect, structured)?;
    let tokens = tolerant(source, dialect, structured)?;
    let mut range = context.replace;
    let word_part = |token: &Token| {
        matches!(
            token.kind,
            TokenKind::Word(..) | TokenKind::Op(Op::Concat | Op::Var | Op::Join | Op::Count)
        ) || token.kind == TokenKind::Op(Op::Match)
            && context_with_mode(
                &source[..token.span.start],
                token.span.start,
                dialect,
                structured,
            )
            .is_some_and(|ctx| {
                ctx.position == Position::Redirect
                    || (ctx.position == Position::Argument
                        && !matches!(ctx.command.as_deref(), Some("if" | "while")))
            })
    };
    for token in tokens.iter().rev() {
        if token.span.end == range.start && word_part(token) {
            range.start = token.span.start;
        }
    }
    for token in &tokens {
        if token.span.start == range.end && word_part(token) {
            range.end = token.span.end;
        }
    }
    // A partial replacement around a subscript or a substitution would
    // leave shell source attached to the inserted word.
    if tokens.iter().any(|token| {
        (token.span.end == range.start
            && matches!(
                token.kind,
                TokenKind::Op(Op::Match | Op::Substitute | Op::RightBrace | Op::RightParen)
            ))
            || (token.span.start == range.end
                && matches!(
                    token.kind,
                    TokenKind::Op(Op::Substitute | Op::LeftParen | Op::Eq)
                ))
    }) {
        return None;
    }
    Some(range)
}

pub(crate) fn candidate_edit(value: &str, position: Position, trailing_space: bool) -> String {
    let mut edit = quote_candidate(value, position, false);
    if trailing_space {
        edit.push(' ');
    }
    edit
}

pub(crate) fn quote_candidate(value: &str, position: Position, home_path: bool) -> String {
    if home_path && let Some(suffix) = value.strip_prefix("~/") {
        return if suffix.is_empty() {
            value.to_owned()
        } else {
            format!("~/{}", quote(suffix))
        };
    }
    if position == Position::Variable && !value.bytes().all(var_byte) {
        format!("'{}'", value.replace('\'', "''"))
    } else {
        quote(value)
    }
}
