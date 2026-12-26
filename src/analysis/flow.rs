use super::{Location, Resolution, Sources, Symbol};
use crate::core::display_text;
use crate::core::syntax::{Command, Redirect, Word, WordKind};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Index {
    pub symbols: Vec<Symbol>,
    namespace: Vec<u8>,
    pub native: bool,
    pub dialect: crate::core::Dialect,
}

pub(super) struct Site {
    pub words: Vec<SiteWord>,
    source_path: Option<Vec<u8>>,
    namespace: Vec<u8>,
}

impl Site {
    fn extent(&self) -> Option<Range<usize>> {
        Some(self.words.first()?.range.start..self.words.last()?.range.end)
    }
}

pub(super) struct SiteWord {
    pub text: Option<String>,
    pub range: Range<usize>,
}

pub(super) enum Flow {
    Call(Site, Option<Vec<u8>>),
    Define(Vec<(Vec<u8>, Range<usize>)>, Option<Vec<Flow>>),
    Branch(Vec<Vec<Flow>>),
    Scope(Vec<Flow>),
}

pub(super) fn literal(word: &Word) -> Option<&[u8]> {
    match &word.kind {
        WordKind::Literal(bytes, quoted)
            if *quoted || !bytes.iter().any(|b| b"*?[".contains(b)) =>
        {
            Some(bytes)
        }
        _ => None,
    }
}

fn qualified(namespace: &[u8], name: &[u8]) -> Vec<u8> {
    if namespace.is_empty() || name.contains(&b':') {
        name.to_vec()
    } else {
        [namespace, b":", name].concat()
    }
}

impl Index {
    fn compile_in(&mut self, body: &Command, namespace: Vec<u8>) -> Vec<Flow> {
        let previous = std::mem::replace(&mut self.namespace, namespace);
        let flow = self.compile(body);
        self.namespace = previous;
        flow
    }

    pub fn compile(&mut self, command: &Command) -> Vec<Flow> {
        let mut flow = Vec::new();
        self.command(command, &mut flow);
        flow
    }

    fn command(&mut self, command: &Command, flow: &mut Vec<Flow>) {
        match command {
            Command::List(commands) => {
                let mut commands = commands.iter().peekable();
                while let Some(command) = commands.next() {
                    if let Command::If(condition, yes, None) = command
                        && let Some(Command::IfNot(no)) = commands.peek()
                    {
                        self.command(condition, flow);
                        flow.push(Flow::Branch(vec![self.compile(yes), self.compile(no)]));
                        commands.next();
                    } else {
                        self.command(command, flow);
                    }
                }
            }
            Command::Simple(words, redirects) => {
                self.words(words, flow);
                self.redirects(redirects, flow);
                let name = words.first().and_then(literal);
                let source_path = if name == Some(b".") {
                    let index = if words.get(1).and_then(literal) == Some(b"-i") {
                        2
                    } else {
                        1
                    };
                    words.get(index).and_then(literal).map(<[u8]>::to_vec)
                } else {
                    None
                };
                flow.push(Flow::Call(
                    Site {
                        words: words
                            .iter()
                            .map(|word| SiteWord {
                                text: literal(word)
                                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                                    .map(str::to_owned),
                                range: word.span.clone(),
                            })
                            .collect(),
                        source_path,
                        namespace: self.namespace.clone(),
                    },
                    name.map(<[u8]>::to_vec),
                ));
            }
            Command::Function(names, body, extent) => {
                let names: Vec<_> = names
                    .iter()
                    .filter_map(|word| {
                        Some((
                            qualified(&self.namespace, literal(word)?),
                            word.span.clone(),
                        ))
                    })
                    .collect();
                if body.is_some() {
                    self.symbols
                        .extend(names.iter().map(|(name, range)| Symbol {
                            name: display_text(name),
                            kind: "function",
                            definition: range.clone(),
                            extent: extent.clone(),
                        }));
                }
                let namespace = if self.native {
                    names
                        .first()
                        .and_then(|(name, _)| {
                            let offset = name.iter().position(|byte| *byte == b':')?;
                            Some(if offset == 0 {
                                b"rcrs".to_vec()
                            } else {
                                name[..offset].to_vec()
                            })
                        })
                        .unwrap_or_else(|| self.namespace.clone())
                } else {
                    Vec::new()
                };
                let body = body.as_deref().map(|body| self.compile_in(body, namespace));
                flow.push(Flow::Define(names, body));
            }
            Command::Namespace(name, body) => {
                self.word(name, flow);
                let scope = literal(name).map_or_else(Vec::new, <[u8]>::to_vec);
                flow.extend(self.compile_in(body, scope));
            }
            Command::NameFunction(name, value, extent) => {
                self.word(name, flow);
                let mut names = Vec::new();
                if let Some(bytes) = literal(name) {
                    let qualified = qualified(&self.namespace, bytes);
                    self.symbols.push(Symbol {
                        name: display_text(&qualified),
                        kind: "function",
                        definition: name.span.clone(),
                        extent: extent.clone(),
                    });
                    names.push((qualified, name.span.clone()));
                }
                let body = if let WordKind::Lambda(body) = &value.kind {
                    self.compile(body)
                } else {
                    self.word(value, flow);
                    Vec::new()
                };
                flow.push(Flow::Define(names, Some(body)));
            }
            Command::Assign(name, value, body) => {
                self.words([name, value], flow);
                if let Some(body) = body {
                    self.command(body, flow);
                } else if let Some(bytes) = literal(name) {
                    self.symbols.push(Symbol {
                        name: display_text(&qualified(&self.namespace, bytes)),
                        kind: "variable",
                        definition: name.span.clone(),
                        extent: name.span.start..value.span.end,
                    });
                }
            }
            Command::If(condition, yes, no) => {
                self.command(condition, flow);
                let yes = self.compile(yes);
                let no = no.as_deref().map_or_else(Vec::new, |no| self.compile(no));
                flow.push(Flow::Branch(vec![yes, no]));
            }
            Command::IfNot(body) => {
                flow.push(Flow::Branch(vec![self.compile(body), Vec::new()]));
            }
            Command::While(condition, body)
            | Command::And(condition, body)
            | Command::Or(condition, body) => {
                self.command(condition, flow);
                flow.push(Flow::Branch(vec![self.compile(body), Vec::new()]));
            }
            Command::For(name, values, body) => {
                self.word(name, flow);
                if let Some(values) = values {
                    self.words(values, flow);
                }
                flow.push(Flow::Branch(vec![self.compile(body), Vec::new()]));
            }
            Command::Switch(value, body) => {
                self.word(value, flow);
                let mut cases = Vec::<Vec<Flow>>::new();
                for command in body {
                    if let Command::Simple(words, _) = command
                        && words.first().and_then(literal) == Some(b"case")
                    {
                        cases.push(Vec::new());
                    } else if let Some(case) = cases.last_mut() {
                        self.command(command, case);
                    }
                }
                cases.push(Vec::new());
                flow.push(Flow::Branch(cases));
            }
            Command::Pipe(left, _, _, right) => {
                flow.push(Flow::Scope(self.compile(left)));
                if self.native || self.dialect == crate::core::Dialect::Plan9Port {
                    self.command(right, flow);
                } else {
                    flow.push(Flow::Scope(self.compile(right)));
                }
            }
            Command::DataPipe(left, right) => {
                self.command(left, flow);
                self.command(right, flow);
            }
            Command::Subshell(body) | Command::Background(body) => {
                flow.push(Flow::Scope(self.compile(body)))
            }
            Command::Not(body) => self.command(body, flow),
            Command::Redirect(body, redirects) => {
                self.redirects(redirects, flow);
                self.command(body, flow);
            }
            Command::Match(word, pattern) => {
                self.word(word, flow);
                self.words(pattern, flow);
            }
        }
    }

    fn redirects(&mut self, redirects: &[(Redirect, Option<Word>)], flow: &mut Vec<Flow>) {
        for (_, word) in redirects {
            if let Some(word) = word {
                self.word(word, flow);
            }
        }
    }

    fn words<'a>(&mut self, words: impl IntoIterator<Item = &'a Word>, flow: &mut Vec<Flow>) {
        for word in words {
            self.word(word, flow);
        }
    }

    fn word(&mut self, word: &Word, flow: &mut Vec<Flow>) {
        match &word.kind {
            WordKind::Lambda(body) => flow.push(Flow::Define(Vec::new(), Some(self.compile(body)))),
            WordKind::ProcessSubstitute(_, body) => flow.push(Flow::Scope(self.compile(body))),
            WordKind::Unpack(_, operand) => match operand {
                crate::core::syntax::UnpackOperand::Value(value) => self.word(value, flow),
                crate::core::syntax::UnpackOperand::Call(body) => flow.extend(self.compile(body)),
            },
            WordKind::ResultGroup(body) => self.command(body, flow),
            WordKind::Substitute(separator, body) => {
                if let Some(separator) = separator {
                    self.word(separator, flow);
                }
                flow.push(Flow::Scope(self.compile(body)));
            }
            WordKind::List(words) | WordKind::Vector(words) => self.words(words, flow),
            WordKind::Dict(pairs) => {
                for (key, value) in pairs {
                    self.words([key, value], flow);
                }
            }
            WordKind::Concat(left, right) => self.words([left.as_ref(), right.as_ref()], flow),
            WordKind::Variable(_, name, indices) => {
                self.word(name, flow);
                for group in indices.iter().flatten() {
                    self.words(group.words(), flow);
                }
            }
            WordKind::Literal(..) | WordKind::Home(..) | WordKind::Scalar(_) => {}
        }
    }
}

type Environment = BTreeMap<Vec<u8>, Resolution>;

fn merge(left: &mut Environment, mut right: Environment) {
    for (name, entry) in left.iter_mut() {
        if let Some(other) = right.remove(name) {
            entry.definitions.extend(other.definitions);
            entry.possibly_absent |= other.possibly_absent;
        } else {
            entry.possibly_absent = true;
        }
    }
    left.extend(right.into_iter().map(|(name, mut entry)| {
        entry.possibly_absent = true;
        (name, entry)
    }));
}

struct Walk<'a, 's> {
    target: &'s str,
    cursor: usize,
    active: BTreeSet<String>,
    sources_visited: usize,
    possible: Environment,
    deferred: Vec<(String, &'a [Flow])>,
    found: Option<(&'a Site, Option<Resolution>)>,
}

impl<'a> Walk<'a, '_> {
    fn visit(
        &mut self,
        block: &'a [Flow],
        document: &str,
        state: &mut Environment,
        sources: &mut Sources<'a>,
    ) {
        for item in block {
            match item {
                Flow::Call(site, name) => {
                    let reach = name.as_ref().and_then(|name| {
                        state
                            .get(&qualified(&site.namespace, name))
                            .or_else(|| state.get(name))
                    });
                    if document == self.target
                        && let Some(range) = site.extent()
                        && super::touches(&range, self.cursor)
                        && self.found.as_ref().is_none_or(|(prev, _)| {
                            prev.extent()
                                .is_none_or(|previous| range.len() <= previous.len())
                        })
                    {
                        self.found = Some((site, reach.cloned()));
                    }
                    if reach.is_none_or(|entry| entry.possibly_absent)
                        && self.active.len() < 32
                        && self.sources_visited < 128
                        && let Some(path) = &site.source_path
                        && let Some((uri, analyzed)) = sources(document, path)
                        && self.active.insert(uri.clone())
                    {
                        self.sources_visited += 1;
                        if reach.is_some() {
                            let mut inherited = state.clone();
                            self.visit(&analyzed.flow, &uri, &mut inherited, sources);
                            merge(state, inherited);
                        } else {
                            self.visit(&analyzed.flow, &uri, state, sources);
                        }
                        self.active.remove(&uri);
                    }
                }
                Flow::Define(names, body) => {
                    for (name, range) in names {
                        if body.is_some() {
                            let definition = Location {
                                document: document.to_owned(),
                                start: range.start,
                                end: range.end,
                            };
                            self.possible
                                .entry(name.clone())
                                .or_default()
                                .definitions
                                .insert(definition.clone());
                            state.insert(
                                name.clone(),
                                Resolution {
                                    definitions: BTreeSet::from([definition]),
                                    possibly_absent: false,
                                },
                            );
                        } else {
                            state.remove(name);
                        }
                    }
                    if let Some(body) = body {
                        self.deferred.push((document.to_owned(), body));
                    }
                }
                Flow::Scope(body) => self.visit(body, document, &mut state.clone(), sources),
                Flow::Branch(branches) => {
                    let mut joined = None;
                    for branch in branches {
                        let mut branch_state = state.clone();
                        self.visit(branch, document, &mut branch_state, sources);
                        if let Some(joined) = &mut joined {
                            merge(joined, branch_state);
                        } else {
                            joined = Some(branch_state);
                        }
                    }
                    if let Some(joined) = joined {
                        *state = joined;
                    }
                }
            }
        }
    }
}

pub(super) fn at<'a>(
    flow: &'a [Flow],
    document: &str,
    cursor: usize,
    sources: &mut Sources<'a>,
) -> Option<(&'a Site, Option<Resolution>)> {
    let mut walk = Walk {
        target: document,
        cursor,
        active: BTreeSet::from([document.to_owned()]),
        sources_visited: 0,
        possible: Environment::new(),
        deferred: Vec::new(),
        found: None,
    };
    walk.visit(flow, document, &mut Environment::new(), sources);
    if walk.found.is_none() {
        let mut visited = BTreeSet::new();
        while let Some((uri, body)) = walk.deferred.pop() {
            if !visited.insert((uri.clone(), body.as_ptr())) {
                continue;
            }
            let mut state = walk.possible.clone();
            for entry in state.values_mut() {
                entry.possibly_absent = true;
            }
            walk.visit(body, &uri, &mut state, sources);
            if walk.found.is_some() {
                break;
            }
        }
    }
    walk.found
}

pub(super) fn literal_sources(flow: &[Flow]) -> Vec<&[u8]> {
    fn collect<'a>(flow: &'a [Flow], paths: &mut Vec<&'a [u8]>) {
        for item in flow {
            match item {
                Flow::Call(site, _) => paths.extend(site.source_path.as_deref()),
                Flow::Scope(body) | Flow::Define(_, Some(body)) => collect(body, paths),
                Flow::Branch(branches) => {
                    for branch in branches {
                        collect(branch, paths);
                    }
                }
                Flow::Define(_, None) => {}
            }
        }
    }
    let mut paths = Vec::new();
    collect(flow, &mut paths);
    paths
}
