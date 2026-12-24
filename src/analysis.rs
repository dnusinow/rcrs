//! Read-only source analysis used by the shell and external clients.
mod flow;
mod lint;

use crate::completion::{self, Context, Position};
use crate::core::{Dialect, Error, syntax};
use crate::help_catalog::{self, CatalogContext, Category, Entry};
use flow::{Flow, Index};
use serde::Serialize;
use std::collections::BTreeSet;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub dialect: Dialect,
    pub rc_compat: bool,
}

impl Options {
    pub fn catalog(self) -> CatalogContext {
        CatalogContext {
            dialect: self.dialect,
            native: !self.rc_compat,
            interactive: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    File,
    Draft,
}

#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: &'static str,
    pub message: String,
    pub range: Range<usize>,
}

impl Diagnostic {
    fn from_error(error: Error) -> Self {
        Self {
            code: if error.is_incomplete() {
                "incomplete-syntax"
            } else {
                "syntax-error"
            },
            severity: "error",
            message: error.message,
            range: error.span,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub definition: Range<usize>,
    pub extent: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub document: String,
    pub start: usize,
    pub end: usize,
}

impl Location {
    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }
}

#[derive(Clone, Debug, Default)]
pub struct Resolution {
    pub definitions: BTreeSet<Location>,
    pub possibly_absent: bool,
}

#[derive(Clone, Debug)]
pub struct CursorHelp {
    pub range: Range<usize>,
    pub command: Option<String>,
    pub topic: Option<Entry>,
    pub resolution: Option<Resolution>,
}

#[derive(Serialize)]
pub struct Analysis {
    pub version: u32,
    pub dialect: &'static str,
    pub rc_compat: bool,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip)]
    pub pending: Option<Diagnostic>,
    pub symbols: Vec<Symbol>,
    #[serde(skip)]
    flow: Vec<Flow>,
    #[serde(skip)]
    options: Options,
}

pub fn analyze(source: &[u8], options: Options, input: Input) -> Analysis {
    let (tree, errors) = syntax::parse_for_analysis(source, options.dialect, !options.rc_compat);
    let mut index = Index::default();
    index.native = !options.rc_compat;
    index.dialect = options.dialect;
    let flow = index.compile(&tree);
    index.symbols.sort_by_key(|symbol| symbol.definition.start);
    let mut diagnostics = Vec::new();
    let mut pending = None;
    for error in errors {
        let incomplete = error.is_incomplete();
        let diagnostic = Diagnostic::from_error(error);
        if input == Input::Draft && incomplete {
            pending = Some(diagnostic);
        } else {
            diagnostics.push(diagnostic);
        }
    }
    if !options.rc_compat {
        diagnostics.extend(lint::diagnostics(&tree, input));
        diagnostics.sort_by_key(|diagnostic| diagnostic.range.start);
    }
    Analysis {
        version: 1,
        dialect: match options.dialect {
            Dialect::Plan9Port => "plan9port",
            Dialect::Rakitzis => "rakitzis",
        },
        rc_compat: options.rc_compat,
        diagnostics,
        pending,
        symbols: index.symbols,
        flow,
        options,
    }
}

/// Single-parse validation for the editor's submit/continue decision.
pub fn draft_diagnostic(source: &[u8], options: Options) -> Option<Diagnostic> {
    let error = syntax::check_with_data(source, options.dialect, !options.rc_compat).err()?;
    if error.is_incomplete() {
        return analyze(source, options, Input::Draft)
            .pending
            .or_else(|| Some(Diagnostic::from_error(error)));
    }
    Some(Diagnostic::from_error(error))
}

pub type Sources<'a> = dyn FnMut(&str, &[u8]) -> Option<(String, &'a Analysis)> + 'a;

impl Analysis {
    pub fn literal_sources(&self) -> Vec<&[u8]> {
        flow::literal_sources(&self.flow)
    }

    pub fn help_at<'a>(
        &'a self,
        source: &str,
        cursor: usize,
        document: &str,
        sources: &mut Sources<'a>,
    ) -> Option<CursorHelp> {
        if !source.is_char_boundary(cursor) {
            return None;
        }
        let (site, resolution) = flow::at(&self.flow, document, cursor, sources)
            .map_or((None, None), |(site, resolution)| (Some(site), resolution));
        let context = completion_context(source, cursor, self.options);
        let syntax = syntax_topic(source, cursor, self.options);
        let variable = context
            .as_ref()
            .filter(|ctx| ctx.position == Position::Variable)
            .and_then(|ctx| lookup(self.options, Category::Setting, &ctx.prefix));
        let topic = syntax
            .as_ref()
            .map(|(entry, _)| entry.clone())
            .or(variable)
            .or_else(|| {
                let site = site.as_ref()?;
                let word = site
                    .words
                    .iter()
                    .position(|word| touches(&word.range, cursor))
                    .unwrap_or(0);
                doc_for_words(
                    &site
                        .words
                        .iter()
                        .map(|word| word.text.as_deref())
                        .collect::<Vec<_>>(),
                    word,
                    self.options,
                )
            })
            .or_else(|| {
                let ctx = context.as_ref()?;
                if ctx.position == Position::Variable || site.is_some() {
                    return None;
                }
                let command = ctx.command.as_deref().unwrap_or(&ctx.prefix);
                let words: Vec<_> = std::iter::once(Some(command))
                    .chain(ctx.arguments.iter().map(|word| Some(word.as_str())))
                    .chain(
                        (ctx.position == Position::Argument).then_some(Some(ctx.prefix.as_str())),
                    )
                    .collect();
                doc_for_words(&words, words.len().saturating_sub(1), self.options)
            });
        let command = if let Some(site) = &site {
            site.words.first().and_then(|word| word.text.clone())
        } else {
            context
                .as_ref()
                .filter(|ctx| matches!(ctx.position, Position::Command | Position::Argument))
                .and_then(|ctx| {
                    ctx.command
                        .clone()
                        .or_else(|| (!ctx.prefix.is_empty()).then(|| ctx.prefix.clone()))
                })
        };
        let range = syntax
            .map(|(_, span)| span)
            .or_else(|| {
                site.and_then(|site| {
                    site.words
                        .iter()
                        .find(|word| touches(&word.range, cursor))
                        .map(|word| word.range.clone())
                })
            })
            .or_else(|| context.map(|ctx| ctx.replace))
            .unwrap_or(cursor..cursor);
        if topic.is_none() && command.is_none() {
            return None;
        }
        Some(CursorHelp {
            range,
            command,
            topic,
            resolution,
        })
    }
}

fn touches(range: &Range<usize>, cursor: usize) -> bool {
    range.start <= cursor && cursor <= range.end
}

pub fn lookup(options: Options, category: Category, name: &str) -> Option<Entry> {
    help_catalog::lookup(options.catalog(), category, name)
}

fn doc_for_words(
    mut words: &[Option<&str>],
    mut cursor_word: usize,
    options: Options,
) -> Option<Entry> {
    while cursor_word > 0 && words.first() == Some(&Some("builtin")) {
        words = &words[1..];
        cursor_word -= 1;
    }
    let command = words.first().copied().flatten()?;
    let argument = |index| words.get(index).copied().flatten();
    if command == "help"
        && let (Some(category), Some(name)) = (argument(1), argument(2))
    {
        let category = match category {
            "setting" => Some(Category::Setting),
            "syntax" => Some(Category::Syntax),
            _ => None,
        };
        if let Some(category) = category {
            return lookup(options, category, name);
        }
    }
    if command == "bind"
        && cursor_word >= 2
        && let Some(editor) = words.iter().position(|word| *word == Some("editor"))
        && let Some(action) = argument(editor + 1)
        && let Some(entry) = lookup(options, Category::Action, &format!("editor {action}"))
    {
        return Some(entry);
    }
    if cursor_word > 0
        && let Some(arg) = argument(1)
    {
        let category = if command == "editor" {
            Category::Action
        } else {
            Category::Command
        };
        if let Some(entry) = lookup(options, category, &format!("{command} {arg}")) {
            return Some(entry);
        }
        if command == "editor"
            && let Some(entry) = lookup(options, Category::Command, &format!("{command} {arg}"))
        {
            return Some(entry);
        }
    }
    lookup(options, Category::Command, command)
}

fn syntax_topic(source: &str, cursor: usize, options: Options) -> Option<(Entry, Range<usize>)> {
    use syntax::{Op, TokenKind};
    let token = syntax::tokens_for_analysis(source.as_bytes(), options.dialect, !options.rc_compat)
        .into_iter()
        .find(|token| token.span.contains(&cursor))?;
    let name = match token.kind {
        TokenKind::DataPipe => "data-pipe",
        TokenKind::Pipe(..) => "byte-pipe",
        TokenKind::Redirect(_) => "redirection",
        TokenKind::Unpack(_) | TokenKind::Op(Op::Join) => "list-splicing",
        TokenKind::Op(Op::Substitute | Op::SplitSubstitute) => "command-substitution",
        TokenKind::Word(ref text, false)
            if text == b"fn"
                || text == b"lam" && source.as_bytes().get(token.span.end) == Some(&b'{') =>
        {
            "functions"
        }
        TokenKind::Word(_, true) if source.as_bytes().get(token.span.start) == Some(&b'\'') => {
            "quoting"
        }
        _ => return None,
    };
    Some((lookup(options, Category::Syntax, name)?, token.span))
}

pub fn completion_context(source: &str, cursor: usize, options: Options) -> Option<Context> {
    completion::context_with_mode(source, cursor, options.dialect, !options.rc_compat).or_else(
        || {
            // A lexical error outside the current command shouldn't disable help on
            // the rest of the draft. The regular path understands multiline input.
            let error =
                syntax::lex_with_data(source.as_bytes(), options.dialect, !options.rc_compat)
                    .err()?;
            if error.is_incomplete() {
                return None;
            }
            let before = source.get(..cursor)?;
            let start = before.rfind('\n').map_or(0, |index| index + 1);
            let end = source[cursor..]
                .find('\n')
                .map_or(source.len(), |index| cursor + index);
            let mut ctx = completion::context_with_mode(
                &source[start..end],
                cursor - start,
                options.dialect,
                !options.rc_compat,
            )?;
            ctx.cursor += start;
            ctx.replace = ctx.replace.start + start..ctx.replace.end + start;
            Some(ctx)
        },
    )
}

#[derive(Clone, Debug)]
pub struct CompletionItem {
    pub name: String,
    pub detail: String,
    pub topic: Option<Entry>,
    pub kind: &'static str,
}

pub fn static_completions(
    context: &Context,
    options: Options,
    symbols: &[Symbol],
) -> Vec<CompletionItem> {
    let candidate = |name: String, topic: Option<Entry>, kind| CompletionItem {
        detail: topic
            .as_ref()
            .map_or(String::new(), |entry| entry.summary.into()),
        name,
        topic,
        kind,
    };
    let mut items = Vec::new();
    let args = &context.arguments;
    let editor_action = matches!(
        (context.command.as_deref(), args.as_slice()),
        (Some("editor"), [])
            | (Some("builtin"), [_])
            | (Some("bind"), [_, _, _] | [_, _, _, _] | [_, _, _, _, _])
    ) && (context.command.as_deref() == Some("editor")
        || args.last().is_some_and(|arg| arg == "editor"));
    if context.position == Position::Argument && editor_action {
        items.extend(
            help_catalog::entries(options.catalog())
                .into_iter()
                .filter_map(|entry| {
                    if entry.category != Category::Action || !entry.available {
                        return None;
                    }
                    let name = entry.name.strip_prefix("editor ")?.to_owned();
                    Some(candidate(name, Some(entry), "action"))
                }),
        );
    } else if context.position == Position::Argument
        && !options.rc_compat
        && args.is_empty()
        && context.command.as_deref() == Some("menu")
    {
        items.extend(help_catalog::subtopics("menu").filter_map(|doc| {
            let name = doc.name.strip_prefix("menu ")?.to_owned();
            let topic = lookup(options, Category::Command, doc.name);
            Some(candidate(name, topic, "command"))
        }));
    } else if context.position == Position::Argument
        && !options.rc_compat
        && args.is_empty()
        && matches!(
            context.command.as_deref(),
            Some(
                ":to"
                    | ":encode"
                    | ":read"
                    | ":parse"
                    | "rcrs:to"
                    | "rcrs:encode"
                    | "rcrs:read"
                    | "rcrs:parse"
            )
        )
    {
        let topic = context
            .command
            .as_deref()
            .and_then(|name| lookup(options, Category::Command, name));
        items.extend(
            ["json", "rcrs", "toml", "yaml"]
                .map(|format| candidate(format.into(), topic.clone(), "format")),
        );
    } else if context.position == Position::Command {
        items.extend(
            symbols
                .iter()
                .filter(|symbol| symbol.kind == "function")
                .map(|symbol| CompletionItem {
                    name: symbol.name.clone(),
                    detail: "Function defined in source".into(),
                    topic: lookup(options, Category::Command, &symbol.name),
                    kind: "function",
                }),
        );
        items.extend(
            help_catalog::entries(options.catalog())
                .into_iter()
                .filter(|entry| {
                    entry.available
                        && entry.category == Category::Command
                        && !entry.name.contains(' ')
                })
                .map(|entry| candidate(entry.name.clone(), Some(entry), "command")),
        );
    } else if context.position == Position::Variable {
        items.extend(
            symbols
                .iter()
                .filter(|symbol| symbol.kind == "variable")
                .map(|symbol| {
                    candidate(
                        symbol.name.clone(),
                        lookup(options, Category::Setting, &symbol.name),
                        "variable",
                    )
                }),
        );
        items.extend(
            help_catalog::entries(options.catalog())
                .into_iter()
                .filter(|entry| entry.category == Category::Setting)
                .map(|entry| candidate(entry.name.clone(), Some(entry), "variable")),
        );
    }
    items.retain(|item| item.name.starts_with(&context.prefix));
    items.sort_by(|left, right| left.name.cmp(&right.name));
    items.dedup_by(|left, right| left.name == right.name);
    items
}

pub fn completion_edit(item: &CompletionItem, context: &Context, trailing_space: bool) -> String {
    completion::candidate_edit(&item.name, context.position, trailing_space)
}
