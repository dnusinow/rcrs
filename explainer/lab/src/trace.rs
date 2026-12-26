use std::fmt::Write;

use crate::syntax::{Command, Token, TokenKind, Word, WordKind};

pub fn tokens(source: &[u8], tokens: &[Token]) -> String {
    let mut output = String::new();
    for token in tokens {
        let kind = match &token.kind {
            TokenKind::Word(_, quoted) => if *quoted { "Quoted word" } else { "Word" }.into(),
            TokenKind::Op(op) => format!("{op:?}"),
            TokenKind::Redirect(redirect) => format!("{:?} (fd {})", redirect.kind, redirect.fd),
            TokenKind::Pipe(from, to) => format!("Pipe ({from} → {to})"),
            TokenKind::DataPipe => "DataPipe".into(),
            TokenKind::Unpack(mode) => format!("{mode:?} unpack"),
        };
        let text = String::from_utf8_lossy(&source[token.span.clone()]);
        let spelling = abbreviated(&text);
        let _ = writeln!(
            output,
            "{:>4}..{:<4}  {kind:<15}  {spelling:?}",
            token.span.start, token.span.end,
        );
    }
    output
}

fn abbreviated(text: &str) -> String {
    let mut characters = text.chars();
    let mut short: String = characters.by_ref().take(80).collect();
    if characters.next().is_some() {
        short.push('…');
    }
    short
}

pub fn tree(source: &[u8], command: &Command) -> String {
    let mut output = String::new();
    write_command(&mut output, source, command, 0);
    output
}

fn write_command(output: &mut String, source: &[u8], command: &Command, depth: usize) {
    let indent = "  ".repeat(depth);
    let nested = depth + 1;
    let (label, words, children): (&str, &[Word], Vec<&Command>) = match command {
        Command::Simple(words, redirects) => (
            if redirects.is_empty() {
                "Simple"
            } else {
                "Simple with redirection"
            },
            words,
            vec![],
        ),
        Command::List(commands) => ("List", &[], commands.iter().collect()),
        Command::Assign(name, value, body) => {
            let _ = writeln!(output, "{indent}Assign");
            for word in [name, value] {
                write_word(output, source, word, nested);
            }
            if let Some(body) = body {
                write_command(output, source, body, nested);
            }
            return;
        }
        Command::Redirect(body, _) => ("Redirect", &[], vec![body]),
        Command::If(condition, body, alternative) => {
            let mut children = vec![condition.as_ref(), body.as_ref()];
            children.extend(alternative.as_deref());
            ("If", &[], children)
        }
        Command::IfNot(body) => ("IfNot", &[], vec![body]),
        Command::For(name, words, body) => {
            let _ = writeln!(output, "{indent}For");
            write_word(output, source, name, nested);
            for word in words.iter().flatten() {
                write_word(output, source, word, nested);
            }
            write_command(output, source, body, nested);
            return;
        }
        Command::While(condition, body) => ("While", &[], vec![condition, body]),
        Command::Switch(word, cases) => {
            ("Switch", std::slice::from_ref(word), cases.iter().collect())
        }
        Command::Function(names, body, _) => {
            ("Function", names, body.as_deref().into_iter().collect())
        }
        Command::Namespace(name, body) => ("Namespace", std::slice::from_ref(name), vec![body]),
        Command::NameFunction(name, value, _) => {
            let _ = writeln!(output, "{indent}NameFunction");
            write_word(output, source, name, nested);
            write_word(output, source, value, nested);
            return;
        }
        Command::Match(word, patterns) => {
            let _ = writeln!(output, "{indent}Match");
            write_word(output, source, word, nested);
            for pattern in patterns {
                write_word(output, source, pattern, nested);
            }
            return;
        }
        Command::And(left, right) => ("And", &[], vec![left, right]),
        Command::Or(left, right) => ("Or", &[], vec![left, right]),
        Command::Pipe(left, _, _, right) => ("Pipe", &[], vec![left, right]),
        Command::DataPipe(left, right) => ("DataPipe", &[], vec![left, right]),
        Command::Not(body) => ("Not", &[], vec![body]),
        Command::Subshell(body) => ("Subshell", &[], vec![body]),
        Command::Background(body) => ("Background", &[], vec![body]),
    };
    let _ = writeln!(output, "{indent}{label}");
    for word in words {
        write_word(output, source, word, nested);
    }
    for child in children {
        write_command(output, source, child, nested);
    }
}

fn write_word(output: &mut String, source: &[u8], word: &Word, depth: usize) {
    let kind = match &word.kind {
        WordKind::Literal(..) => "Literal",
        WordKind::Home(..) => "Home",
        WordKind::Scalar(..) => "Data",
        WordKind::Lambda(..) => "Lambda",
        WordKind::Unpack(..) => "Unpack",
        WordKind::Vector(..) => "Vector",
        WordKind::List(..) => "List",
        WordKind::Dict(..) => "Dict",
        WordKind::Concat(..) => "Concat",
        WordKind::Variable(..) => "Variable",
        WordKind::Substitute(..) => "Substitute",
        WordKind::ProcessSubstitute(..) => "ProcessSubstitute",
        WordKind::ResultGroup(..) => "ResultGroup",
    };
    let text = String::from_utf8_lossy(&source[word.span.clone()]);
    let spelling = abbreviated(&text);
    let _ = writeln!(output, "{}{kind} {spelling:?}", "  ".repeat(depth));
}
