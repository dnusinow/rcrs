use super::super::syntax::{
    Command, FormatParse, Op, Redirect, SliceKind, Subscript, TokenKind, UnpackOperand, Word,
    WordKind, parse_for_format,
};
use super::{Dialect, Error};

pub(super) fn candidate(
    source: &[u8],
    parsed: &FormatParse,
    output: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<(), Error> {
    let formatted = parse_for_format(
        output,
        dialect,
        structured_data,
        Some(&super::super::profile::scan_dictionary),
    )
    .map_err(|error| {
        Error::new(
            0..source.len(),
            format!(
                "internal formatting error: formatted source failed to parse: {}",
                error.message
            ),
        )
    })?;
    if !command(&parsed.tree, &formatted.tree) {
        return Err(Error::new(
            0..source.len(),
            "internal formatting error: executable structure changed",
        ));
    }
    if !protected(source, parsed).eq(protected(output, &formatted))
        || !here_headers(source, parsed).eq(here_headers(output, &formatted))
    {
        return Err(Error::new(
            0..source.len(),
            "internal formatting error: source spelling or comment attachment changed",
        ));
    }
    Ok(())
}

/// Significant slices have a stable order across permitted edits. A comment's
/// position in that sequence and its relation to the previous slice distinguish
/// trailing comments from leading comments between the same two tokens.
fn protected<'a>(
    source: &'a [u8],
    parsed: &'a FormatParse,
) -> impl Iterator<Item = (SliceKind, &'a [u8], bool)> {
    let mut separators = parsed
        .tokens
        .iter()
        .filter(|token| matches!(token.kind, TokenKind::Op(Op::Semi | Op::Newline)))
        .peekable();
    let mut preceding_end = None;
    parsed.slices.iter().filter_map(move |slice| {
        let bytes = &source[slice.span.clone()];
        match slice.kind {
            SliceKind::Whitespace => None,
            SliceKind::Comment => {
                let trailing = preceding_end
                    .is_some_and(|end| !source[end..slice.span.start].contains(&b'\n'));
                Some((slice.kind, bytes, trailing))
            }
            SliceKind::Lexeme => {
                while separators
                    .peek()
                    .is_some_and(|token| token.span.start < slice.span.start)
                {
                    separators.next();
                }
                if separators
                    .peek()
                    .is_some_and(|token| token.span == slice.span)
                {
                    return None;
                }
                preceding_end = Some(slice.span.end);
                Some((slice.kind, bytes, false))
            }
            SliceKind::Profile => {
                preceding_end = Some(slice.span.end);
                Some((slice.kind, bytes, false))
            }
            SliceKind::Continuation | SliceKind::HereBody | SliceKind::HereTerminator => {
                Some((slice.kind, bytes, false))
            }
        }
    })
}

fn here_headers<'a>(
    source: &'a [u8],
    parsed: &'a FormatParse,
) -> impl Iterator<Item = (&'a [u8], &'a [u8], &'a [u8])> {
    parsed.here_documents.iter().map(|here| {
        (
            &source[here.redirect.clone()],
            &source[here.delimiter.clone()],
            &source[here.newline.clone()],
        )
    })
}

fn sequence<T>(a: &[T], b: &[T], equal: impl Fn(&T, &T) -> bool) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
}

fn optional<T>(a: Option<&T>, b: Option<&T>, equal: impl Fn(&T, &T) -> bool) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => equal(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn words(a: &[Word], b: &[Word]) -> bool {
    sequence(a, b, word)
}

fn redirects(a: &[(Redirect, Option<Word>)], b: &[(Redirect, Option<Word>)]) -> bool {
    sequence(a, b, |(a, x), (b, y)| {
        a == b && optional(x.as_ref(), y.as_ref(), word)
    })
}

fn subscript(a: &Subscript, b: &Subscript) -> bool {
    match a {
        Subscript::Positions(x) => matches!(b, Subscript::Positions(y) if words(x, y)),
        Subscript::Path(x) => matches!(b, Subscript::Path(y) if words(x, y)),
    }
}

fn unpack(a: &UnpackOperand, b: &UnpackOperand) -> bool {
    match a {
        UnpackOperand::Value(x) => matches!(b, UnpackOperand::Value(y) if word(x, y)),
        UnpackOperand::Call(x) => matches!(b, UnpackOperand::Call(y) if command(x, y)),
    }
}

// Match every variant on the left so a new AST variant requires a comparison
// here. Word and function source ranges are intentionally omitted.
fn word(a: &Word, b: &Word) -> bool {
    use WordKind::*;
    let b = &b.kind;
    match &a.kind {
        Literal(x, quoted) => matches!(b, Literal(y, q) if x == y && quoted == q),
        Home(x) => matches!(b, Home(y) if x == y),
        Scalar(x) => matches!(b, Scalar(y) if x == y),
        Lambda(x) => matches!(b, Lambda(y) if command(x, y)),
        Unpack(mode, x) => matches!(b, Unpack(m, y) if mode == m && unpack(x, y)),
        List(x) => matches!(b, List(y) if words(x, y)),
        Vector(x) => matches!(b, Vector(y) if words(x, y)),
        Dict(x) => {
            matches!(b, Dict(y) if sequence(x, y, |(ak, av), (bk, bv)| word(ak, bk) && word(av, bv)))
        }
        Concat(x, y) => matches!(b, Concat(l, r) if word(x, l) && word(y, r)),
        Variable(op, name, index) => matches!(b, Variable(o, n, i)
            if op == o && word(name, n) && optional(index.as_ref(), i.as_ref(), |x, y| sequence(x, y, subscript))),
        ResultGroup(x) => matches!(b, ResultGroup(y) if command(x, y)),
        Substitute(separator, x) => matches!(b, Substitute(s, y)
            if optional(separator.as_deref(), s.as_deref(), word) && command(x, y)),
        ProcessSubstitute(kind, x) => {
            matches!(b, ProcessSubstitute(k, y) if kind == k && command(x, y))
        }
    }
}

fn command(a: &Command, b: &Command) -> bool {
    use Command::*;
    match a {
        Simple(x, r) => matches!(b, Simple(y, s) if words(x, y) && redirects(r, s)),
        List(x) => matches!(b, List(y) if sequence(x, y, command)),
        Assign(name, value, body) => matches!(b, Assign(n, v, c)
            if word(name, n) && word(value, v) && optional(body.as_deref(), c.as_deref(), command)),
        Redirect(x, r) => matches!(b, Redirect(y, s) if command(x, y) && redirects(r, s)),
        If(test, yes, no) => matches!(b, If(t, y, n)
            if command(test, t) && command(yes, y) && optional(no.as_deref(), n.as_deref(), command)),
        IfNot(x) => matches!(b, IfNot(y) if command(x, y)),
        For(name, values, body) => matches!(b, For(n, v, c)
            if word(name, n) && optional(values.as_ref(), v.as_ref(), |x, y| words(x, y)) && command(body, c)),
        While(test, body) => matches!(b, While(t, c) if command(test, t) && command(body, c)),
        Switch(value, body) => {
            matches!(b, Switch(v, c) if word(value, v) && sequence(body, c, command))
        }
        Function(names, body, _) => matches!(b, Function(n, c, _)
            if words(names, n) && optional(body.as_deref(), c.as_deref(), command)),
        NameFunction(name, value, _) => {
            matches!(b, NameFunction(n, v, _) if word(name, n) && word(value, v))
        }
        Namespace(name, body) => matches!(b, Namespace(n, c) if word(name, n) && command(body, c)),
        Match(value, patterns) => matches!(b, Match(v, p) if word(value, v) && words(patterns, p)),
        And(x, y) => matches!(b, And(l, r) if command(x, l) && command(y, r)),
        Or(x, y) => matches!(b, Or(l, r) if command(x, l) && command(y, r)),
        Pipe(x, output, input, y) => matches!(b, Pipe(l, o, i, r)
            if output == o && input == i && command(x, l) && command(y, r)),
        DataPipe(x, y) => matches!(b, DataPipe(l, r) if command(x, l) && command(y, r)),
        Not(x) => matches!(b, Not(y) if command(x, y)),
        Subshell(x) => matches!(b, Subshell(y) if command(x, y)),
        Background(x) => matches!(b, Background(y) if command(x, y)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_moving_a_trailing_comment_to_the_next_command() {
        let source = b"echo first # keep\necho second\n";
        let parsed = parse_for_format(
            source,
            Dialect::Plan9Port,
            true,
            Some(&crate::core::profile::scan_dictionary),
        )
        .unwrap();
        let output = b"echo first\n# keep\necho second\n";
        let error = candidate(source, &parsed, output, Dialect::Plan9Port, true).unwrap_err();
        assert!(error.message.contains("comment attachment"));
    }

    #[test]
    fn rejects_changing_a_redirect_fd_or_splitting_a_lambda() {
        for (source, output) in [
            (&b"echo ok >[2]log\n"[..], &b"echo ok >[3]log\n"[..]),
            (&b"f=lam{ echo ok }\n"[..], &b"f=lam { echo ok }\n"[..]),
        ] {
            let parsed = parse_for_format(
                source,
                Dialect::Plan9Port,
                true,
                Some(&crate::core::profile::scan_dictionary),
            )
            .unwrap();
            let error = candidate(source, &parsed, output, Dialect::Plan9Port, true).unwrap_err();
            assert!(error.message.contains("executable structure"));
        }
    }

    #[test]
    fn accepts_equivalent_statement_separators() {
        let source = b"fn f { echo one; echo two }\n";
        let parsed = parse_for_format(
            source,
            Dialect::Plan9Port,
            true,
            Some(&crate::core::profile::scan_dictionary),
        )
        .unwrap();
        candidate(
            source,
            &parsed,
            b"fn f {\n  echo one\n  echo two\n}\n",
            Dialect::Plan9Port,
            true,
        )
        .unwrap();
    }
}
