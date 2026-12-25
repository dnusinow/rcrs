//! Advisory findings from parsed native source. No evaluation or I/O.
use super::{Diagnostic, Input, flow::literal};
use crate::core::syntax::{Command, Op, Redirect, RedirectKind, UnpackOperand, Word, WordKind};
use crate::data::{Value, operations};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Discarded,
    Consumed,
    Status,
    Stdout,
    SideEffects,
}

impl Use {
    fn redirected(self, redirects: &[(Redirect, Option<Word>)]) -> Self {
        if self == Self::Consumed {
            return self;
        }
        match redirects
            .iter()
            .rev()
            .find(|(redirect, _)| redirect.fd == 1)
        {
            Some((redirect, _)) => match redirect.kind {
                RedirectKind::Write
                | RedirectKind::Append
                | RedirectKind::ReadWrite
                | RedirectKind::Dup => Self::Stdout,
                _ => Self::SideEffects,
            },
            None if self == Self::Discarded && !redirects.is_empty() => Self::SideEffects,
            None => self,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Value,
    Boolean,
}

#[derive(Clone, Default)]
struct Facts {
    variables: BTreeMap<Vec<u8>, Kind>,
    imports: BTreeSet<Vec<u8>>,
    functions: BTreeSet<Vec<u8>>,
}

impl Facts {
    fn operation<'a>(&self, word: &'a Word) -> Option<&'a [u8]> {
        let WordKind::Literal(name, _) = &word.kind else {
            return None;
        };
        name.strip_prefix(b"rcrs:")
            .or_else(|| name.strip_prefix(b":"))
            .or_else(|| {
                (self.imports.contains(name) && !self.functions.contains(name)).then_some(name)
            })
            .filter(|name| operations::is_operation(name))
    }

    fn kind(&self, words: &[Word]) -> Option<(Kind, bool)> {
        let first = words.first()?;
        if let Some(name) = self.operation(first) {
            let boolean = name.ends_with(b"?")
                || name == b"to-boolean"
                || (name == b"parse"
                    && words.get(1).and_then(literal) == Some(b"json")
                    && matches!(words.get(2).and_then(literal), Some(b"true" | b"false")));
            let pure = !matches!(
                name,
                b"read" | b"map" | b"filter" | b"reduce" | b"update" | b"sort-by" | b"group-by"
            );
            let kind = if boolean { Kind::Boolean } else { Kind::Value };
            return Some((kind, pure));
        }
        (words.len() == 1)
            .then(|| self.word_kind(first))
            .flatten()
            .map(|kind| (kind, true))
    }

    fn word_kind(&self, word: &Word) -> Option<Kind> {
        match &word.kind {
            WordKind::Dict(_) | WordKind::Vector(_) => Some(Kind::Value),
            WordKind::Data(Value::Bool(_)) => Some(Kind::Boolean),
            WordKind::Data(Value::Function(_) | Value::Namespace(_)) => None,
            WordKind::Data(_) => Some(Kind::Value),
            WordKind::Variable(Op::Var, name, None) => self.variables.get(literal(name)?).copied(),
            WordKind::ResultGroup(body) => self.result_kind(body),
            _ => None,
        }
    }

    fn result_kind(&self, command: &Command) -> Option<Kind> {
        match command {
            Command::Simple(words, _) => self.kind(words).map(|(kind, _)| kind),
            Command::List(commands) => self.result_kind(commands.last()?),
            Command::Redirect(body, _)
            | Command::DataPipe(_, body)
            | Command::Pipe(_, _, _, body) => self.result_kind(body),
            _ => None,
        }
    }

    fn import(&mut self, words: &[Word]) {
        if let [_, scope, members @ ..] = words {
            if literal(scope) == Some(b"rcrs") {
                if members.is_empty() {
                    self.imports
                        .extend(operations::OPERATIONS.iter().map(|name| name.to_vec()));
                } else {
                    self.imports
                        .extend(members.iter().filter_map(literal).map(<[u8]>::to_vec));
                }
            } else {
                for member in members.iter().filter_map(literal) {
                    self.imports.remove(member);
                }
            }
        }
    }

    // Straight-line facts are sufficient to identify common command sources.
    // Unknown calls and control flow can change a binding before it is used.
    fn forget_variables(&mut self) {
        self.variables.clear();
    }
}

pub(super) fn diagnostics(tree: &Command, input: Input) -> Vec<Diagnostic> {
    let mut lint = Lint {
        findings: Vec::new(),
    };
    let result = if input == Input::File {
        Use::Discarded
    } else {
        Use::Consumed
    };
    lint.command(tree, result, &mut Facts::default());
    lint.findings
}

struct Lint {
    findings: Vec<Diagnostic>,
}

impl Lint {
    fn command(&mut self, command: &Command, result: Use, facts: &mut Facts) {
        match command {
            Command::Simple(words, redirects) => {
                for word in words
                    .iter()
                    .chain(redirects.iter().filter_map(|(_, word)| word.as_ref()))
                {
                    self.word(word, facts);
                }
                if let Some(first) = words.first() {
                    if let Some((kind, pure)) = facts.kind(words) {
                        self.find(first, result.redirected(redirects), kind, pure);
                    } else if literal(first) == Some(b"import")
                        && !facts.functions.contains(b"import".as_slice())
                    {
                        facts.import(words);
                    } else {
                        facts.forget_variables();
                    }
                }
            }
            Command::List(commands) => {
                for (index, command) in commands.iter().enumerate() {
                    let use_of_result = if index + 1 == commands.len() {
                        result
                    } else {
                        Use::Discarded
                    };
                    self.command(command, use_of_result, facts);
                }
            }
            Command::Assign(name, value, nested) => {
                self.word(value, facts);
                let kind = facts.word_kind(value);
                if let Some(nested) = nested {
                    let mut inner = facts.clone();
                    if let Some(name) = literal(name) {
                        inner.variables.remove(name);
                    }
                    self.command(nested, result, &mut inner);
                    facts.forget_variables();
                } else if let Some(name) = literal(name) {
                    if let Some(kind) = kind {
                        facts.variables.insert(name.to_vec(), kind);
                    } else {
                        facts.variables.remove(name);
                    }
                }
            }
            Command::Function(names, body, _) => {
                for name in names.iter().filter_map(literal) {
                    if body.is_some() {
                        facts.functions.insert(name.to_vec());
                    } else {
                        facts.functions.remove(name);
                    }
                }
                if let Some(body) = body {
                    self.command(body, Use::Consumed, &mut Facts::default());
                }
            }
            Command::NameFunction(name, value, _) => {
                self.word(value, facts);
                if let Some(name) = literal(name) {
                    facts.functions.insert(name.to_vec());
                }
            }
            Command::Pipe(left, from, _, right) => {
                let boundary = if *from == 1 {
                    Use::Stdout
                } else {
                    Use::SideEffects
                };
                self.command(left, boundary, &mut facts.clone());
                let use_of_result = if result == Use::Discarded {
                    Use::SideEffects
                } else {
                    result
                };
                self.command(right, use_of_result, facts);
            }
            Command::DataPipe(left, right) => {
                self.command(left, Use::Consumed, facts);
                self.command(right, result, facts);
            }
            Command::Redirect(body, redirects) => {
                for (_, word) in redirects {
                    if let Some(word) = word {
                        self.word(word, facts);
                    }
                }
                self.command(body, result.redirected(redirects), facts);
            }
            Command::While(test, body) | Command::And(test, body) | Command::Or(test, body) => {
                self.command(test, Use::Status, facts);
                self.branch(body, result, facts);
            }
            Command::If(test, yes, no) => {
                self.command(test, Use::Status, facts);
                self.command(yes, result, &mut facts.clone());
                if let Some(no) = no {
                    self.command(no, result, &mut facts.clone());
                }
                facts.forget_variables();
            }
            Command::IfNot(body) | Command::For(_, _, body) => self.branch(body, result, facts),
            Command::Not(body) => self.command(body, Use::Status, facts),
            Command::Subshell(body) | Command::Background(body) => {
                self.command(body, Use::SideEffects, &mut facts.clone());
            }
            Command::Namespace(_, body) => self.command(body, result, &mut Facts::default()),
            Command::Switch(_, cases) => {
                for case in cases {
                    self.command(case, Use::SideEffects, &mut facts.clone());
                }
                facts.forget_variables();
            }
            Command::Match(..) => {}
        }
    }

    fn branch(&mut self, body: &Command, result: Use, facts: &mut Facts) {
        self.command(body, result, &mut facts.clone());
        facts.forget_variables();
    }

    fn word(&mut self, word: &Word, facts: &mut Facts) {
        match &word.kind {
            WordKind::ResultGroup(body) => self.command(body, Use::Consumed, facts),
            WordKind::Unpack(_, operand) => match operand {
                UnpackOperand::Call(body) => self.command(body, Use::Consumed, facts),
                UnpackOperand::Value(value) => self.word(value, facts),
            },
            WordKind::Lambda(body) => self.command(body, Use::Consumed, &mut Facts::default()),
            WordKind::ProcessSubstitute(_, body) | WordKind::Substitute(_, body) => {
                self.command(body, Use::SideEffects, &mut facts.clone());
            }
            WordKind::List(words) | WordKind::Vector(words) => {
                for word in words {
                    self.word(word, facts);
                }
            }
            WordKind::Dict(entries) => {
                for (key, value) in entries {
                    self.word(key, facts);
                    self.word(value, facts);
                }
            }
            WordKind::Concat(left, right) => {
                self.word(left, facts);
                self.word(right, facts);
            }
            WordKind::Variable(_, name, path) => {
                self.word(name, facts);
                for word in path.iter().flatten().flat_map(|part| part.words()) {
                    self.word(word, facts);
                }
            }
            _ => {}
        }
    }

    fn find(&mut self, first: &Word, result: Use, kind: Kind, pure: bool) {
        let (code, severity, message) = match result {
            Use::Stdout => (
                "structured-command-application",
                "warning",
                "A stdout byte boundary projects this value into a command. Use |> :to FORMAT to send a document, or pass the value to an explicitly named command.",
            ),
            Use::Status if kind == Kind::Boolean => (
                "structured-boolean-as-status",
                "warning",
                "This condition tests command status. Use ~ **{CALL} true to test the returned boolean.",
            ),
            Use::Discarded if pure => (
                "unused-structured-result",
                "information",
                "This structured result is unused. Bind it with NAME={CALL} or pass it to a data-pipe consumer.",
            ),
            _ => return,
        };
        self.findings.push(Diagnostic {
            code,
            severity,
            message: message.into(),
            range: first.span.clone(),
        });
    }
}
