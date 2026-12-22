//! Cursor context, registered providers and native completion fallbacks.
mod catalog;
mod provider;
pub use provider::Provider;
#[doc(hidden)]
pub use provider::cancellable;
#[doc(hidden)]
pub use provider::check_cancellation;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::ops::Range;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::core::{
    Dialect,
    syntax::{Op, RedirectKind, Token, TokenKind, lex_with_data},
};
use crate::editor::{Choice, Completion};

#[derive(Clone, Debug, Default)]
pub struct Environment {
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub path: Vec<OsString>,
    pub functions: Vec<OsString>,
    pub variables: Vec<OsString>,
    pub builtins: Vec<OsString>,
    pub dialect: Dialect,
    pub rc_compat: bool,
    /// Override the deadline per provider subprocess for this request.
    /// With no override, the deadline is 125 ms.
    pub provider_timeout: Option<Duration>,
}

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
            let mut tokens = lex_with_data(closed.as_bytes(), dialect, structured).ok()?;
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
    let mut escaped_variable = false;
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
                    if ctx.position == Position::Variable && escaped_variable && !ctx.quoted {
                        let pairs = ctx.prefix.bytes().take_while(|&byte| byte == b'_').count() / 2;
                        ctx.prefix.drain(..pairs);
                    }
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
            TokenKind::Op(op @ (Op::Var | Op::Join | Op::Count | Op::Flatten)) => {
                variable_at = Some(token.span.end);
                escaped_variable = structured && matches!(op, Op::Var | Op::Flatten);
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
            !byte.is_ascii_whitespace() && !b"\0;{}()&|^=<>`#!@~$'\\*?[".contains(&byte)
        })
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "''"))
    }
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
            TokenKind::Word(..)
                | TokenKind::Op(Op::Concat | Op::Var | Op::Join | Op::Count | Op::Flatten)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suffix {
    Space,
    Slash,
    None,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub value: String,
    pub display: Option<String>,
    pub description: Option<String>,
    pub group: Option<String>,
    pub suffix: Suffix,
}

impl Candidate {
    pub fn word(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            display: None,
            description: None,
            group: None,
            suffix: Suffix::Space,
        }
    }

    fn choice(self, trailing_space: bool, position: Position, home_path: bool) -> Choice {
        let mut value = quote_candidate(&self.value, position, home_path);
        match self.suffix {
            Suffix::Space if trailing_space => value.push(' '),
            Suffix::Slash => value.push('/'),
            _ => {}
        }
        Choice {
            value,
            display: visible(&self.display.unwrap_or(self.value)),
            description: self.description.as_deref().map(visible),
            group: self.group.as_deref().map(visible),
        }
    }
}

fn visible(value: &str) -> String {
    value
        .chars()
        .flat_map(|character| {
            if character.is_control() {
                character
                    .escape_default()
                    .to_string()
                    .chars()
                    .collect::<Vec<_>>()
            } else {
                vec![character]
            }
        })
        .collect()
}

#[derive(Default)]
pub struct Registry {
    providers: BTreeMap<Vec<String>, Vec<Candidate>>,
    external: BTreeMap<Vec<String>, Provider>,
    mixed_option_prefixes: bool,
    smart_matching: bool,
    trusted_directories: Vec<PathBuf>,
}

impl Registry {
    pub fn smart_matching(&self) -> bool {
        self.smart_matching
    }

    pub fn set_smart_matching(&mut self, smart: bool) {
        self.smart_matching = smart;
    }

    pub fn mixed_option_prefixes(&self) -> bool {
        self.mixed_option_prefixes
    }

    pub fn set_mixed_option_prefixes(&mut self, mixed: bool) {
        self.mixed_option_prefixes = mixed;
    }

    pub fn trusted_directories(&self) -> &[PathBuf] {
        &self.trusted_directories
    }

    /// Trust entries are canonical absolute paths from the user's preferences.
    pub fn set_trusted_directories(&mut self, directories: Vec<PathBuf>) {
        self.trusted_directories = directories;
    }

    fn directory_trusted(&self, cwd: &Path) -> bool {
        if self.trusted_directories.is_empty() {
            return false;
        }
        cwd.canonicalize().is_ok_and(|cwd| {
            self.trusted_directories
                .iter()
                .any(|root| root.is_absolute() && cwd.starts_with(root))
        })
    }

    pub fn register(
        &mut self,
        command: impl IntoIterator<Item = impl Into<String>>,
        candidates: Vec<Candidate>,
    ) {
        self.providers
            .insert(command.into_iter().map(Into::into).collect(), candidates);
    }

    pub fn register_external(
        &mut self,
        command: impl IntoIterator<Item = impl Into<String>>,
        provider: Provider,
    ) {
        self.external
            .insert(command.into_iter().map(Into::into).collect(), provider);
    }

    /// Configure completion behavior or register a trusted provider.
    pub fn command(&mut self, args: &[OsString]) -> Result<(), String> {
        let [kind, args @ ..] = args else {
            return Err(
                "usage: complete option-prefix strict|mixed, complete matching strict|smart, or complete static|external|bash|zsh COMMAND [...] -- DATA [...]".into(),
            );
        };
        if kind == "matching" {
            let smart = match args {
                [mode] if mode == "strict" => false,
                [mode] if mode == "smart" => true,
                _ => return Err("usage: complete matching strict|smart".into()),
            };
            self.set_smart_matching(smart);
            return Ok(());
        }
        if kind == "option-prefix" {
            let mixed = match args {
                [mode] if mode == "strict" => false,
                [mode] if mode == "mixed" => true,
                _ => return Err("usage: complete option-prefix strict|mixed".into()),
            };
            self.set_mixed_option_prefixes(mixed);
            return Ok(());
        }
        let boundary = args
            .iter()
            .position(|word| word == "--")
            .ok_or("missing -- before provider data")?;
        if boundary == 0 {
            return Err("missing command path".into());
        }
        let command = args[..boundary]
            .iter()
            .map(|word| {
                word.to_str()
                    .filter(|word| !word.is_empty())
                    .ok_or("invalid command name")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let data = &args[boundary + 1..];
        let program_path = |word: &OsString| -> Result<PathBuf, String> {
            let path = Path::new(word);
            if path.is_absolute() || path.components().count() == 1 {
                Ok(path.to_owned())
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(path))
                    .map_err(|error| error.to_string())
            }
        };
        let provider = match (kind.to_str(), data) {
            (Some("static"), [_, ..]) => {
                let choices = data
                    .iter()
                    .map(|word| {
                        word.to_str()
                            .map(Candidate::word)
                            .ok_or("static candidate must be UTF-8")
                    })
                    .collect::<Result<_, _>>()?;
                self.register(command, choices);
                return Ok(());
            }
            (Some("external"), [program, arguments @ ..]) => Provider::Executable {
                program: program_path(program)?,
                arguments: arguments.to_vec(),
            },
            (Some(kind @ ("bash" | "zsh")), [shell, script, function]) => {
                let shell = program_path(shell)?;
                let script = std::env::current_dir()
                    .map_err(|error| error.to_string())?
                    .join(script);
                let function = function
                    .to_str()
                    .filter(|word| !word.is_empty() && !word.starts_with('-'))
                    .ok_or("invalid completion function name")?
                    .to_owned();
                if kind == "bash" {
                    Provider::Bash {
                        shell,
                        script,
                        function,
                    }
                } else {
                    Provider::Zsh {
                        shell,
                        script,
                        function,
                    }
                }
            }
            _ => return Err("invalid completion provider arguments".into()),
        };
        self.register_external(command, provider);
        Ok(())
    }

    /// Decide whether this request requires work outside the editor loop.
    pub fn needs_worker(&self, source: &str, cursor: usize, env: &Environment) -> bool {
        let Some(ctx) = context_with_mode(source, cursor, env.dialect, !env.rc_compat) else {
            return false;
        };
        if ctx.position != Position::Argument {
            return false;
        }
        let command_path = ctx.command.iter().chain(ctx.arguments.iter());
        self.external.keys().any(|key| {
            key.len() <= ctx.arguments.len() + 1
                && key.iter().zip(command_path.clone()).all(|(a, b)| a == b)
        }) || catalog::is_dynamic(&ctx)
    }

    pub fn complete(&self, source: &str, cursor: usize, env: &Environment) -> Option<Completion> {
        self.complete_categorized(source, cursor, env, true)
            .map(|result| result.completion)
    }

    /// Use local fallback if the interactive worker cannot be started.
    pub fn complete_without_worker(
        &self,
        source: &str,
        cursor: usize,
        env: &Environment,
    ) -> Option<Completion> {
        self.complete_categorized(source, cursor, env, false)
            .map(|result| result.completion)
    }

    pub fn complete_categorized(
        &self,
        source: &str,
        cursor: usize,
        env: &Environment,
        allow_dynamic: bool,
    ) -> Option<crate::editor::CategorizedCompletion> {
        self.complete_categorized_with_argument_choices(source, cursor, env, allow_dynamic, None)
    }

    /// Complete using session-owned choices for the current argument. A bounded
    /// argument domain still honors explicit providers for its exact command path,
    /// but does not fall back to shorter registrations or unrelated filenames.
    pub fn complete_categorized_with_argument_choices(
        &self,
        source: &str,
        cursor: usize,
        env: &Environment,
        allow_dynamic: bool,
        argument_choices: Option<&[Candidate]>,
    ) -> Option<crate::editor::CategorizedCompletion> {
        let ctx = context_with_mode(source, cursor, env.dialect, !env.rc_compat)?;
        let bounded_argument = ctx.position == Position::Argument && argument_choices.is_some();
        let home_path = !env.rc_compat
            && env.home.is_some()
            && ctx.position != Position::Variable
            && source[ctx.replace.clone()].starts_with("~/");
        let mut matches = BTreeMap::new();
        let mut category = String::from("completion.argument");
        if ctx.position == Position::Argument
            && let Some(command) = &ctx.command
        {
            let key: Vec<_> = std::iter::once(command.clone())
                .chain(ctx.arguments.iter().cloned())
                .collect();
            for len in (1..=key.len()).rev() {
                if allow_dynamic
                    && let Some(provider) = self.external.get(&key[..len])
                    && let Ok(candidates) = provider.candidates(source, &ctx, env)
                {
                    self.collect(candidates, &ctx, &mut matches);
                }
                if matches.is_empty()
                    && let Some(candidates) = self.providers.get(&key[..len])
                {
                    self.collect(candidates.iter().cloned(), &ctx, &mut matches);
                }
                if len == key.len()
                    && let Some(candidates) = argument_choices
                {
                    if matches.is_empty() {
                        self.collect(candidates.iter().cloned(), &ctx, &mut matches);
                    }
                    break;
                }
                if !matches.is_empty() {
                    break;
                }
            }
        }
        if matches.is_empty() && ctx.position == Position::Argument && !bounded_argument {
            let options = crate::analysis::Options {
                dialect: env.dialect,
                rc_compat: env.rc_compat,
            };
            self.collect(
                crate::analysis::static_completions(&ctx, options, &[])
                    .into_iter()
                    .map(|item| Candidate {
                        description: Some(item.detail),
                        ..Candidate::word(item.name)
                    }),
                &ctx,
                &mut matches,
            );
        }
        let mut fallback = !bounded_argument;
        if matches.is_empty() && ctx.position == Position::Argument && !bounded_argument {
            let allow_external = allow_dynamic && self.directory_trusted(&env.cwd);
            let output = catalog::candidates(&ctx, env, home_path, allow_dynamic, allow_external);
            self.collect(output.candidates, &ctx, &mut matches);
            fallback = output.fallback;
            if !matches.is_empty()
                && let Some(source_category) = output.category
            {
                category = source_category;
            }
        }
        if matches.is_empty() && fallback {
            let candidates = match ctx.position {
                Position::Variable => {
                    category = "completion.variable".into();
                    names(env.variables.iter())
                }
                Position::Command if !ctx.prefix.contains('/') => {
                    category = "completion.command".into();
                    commands(env)
                }
                _ => {
                    category = "completion.path".into();
                    paths(&ctx, env, home_path)
                }
            };
            self.collect(candidates, &ctx, &mut matches);
        }
        if matches.is_empty() {
            return None;
        }
        let append_space = ctx.replace.end == source.len();
        let common = matches
            .keys()
            .all(|name| name.starts_with(&ctx.prefix))
            .then(|| common_prefix(matches.keys(), &ctx.prefix, ctx.position, home_path))
            .flatten();
        Some(crate::editor::CategorizedCompletion {
            context: category,
            completion: Completion {
                replace: ctx.replace,
                common,
                choices: matches
                    .into_values()
                    .map(|item| item.choice(append_space, ctx.position, home_path))
                    .collect(),
            },
        })
    }
    fn collect(
        &self,
        candidates: impl IntoIterator<Item = Candidate>,
        ctx: &Context,
        output: &mut BTreeMap<String, Candidate>,
    ) {
        let single_dash =
            !self.mixed_option_prefixes && ctx.position == Position::Argument && ctx.prefix == "-";
        // Smart matching falls back to a case-insensitive prefix, then to the
        // typed text anywhere in the candidate, when nothing matches exactly.
        let smart = self.smart_matching && !ctx.prefix.is_empty() && !ctx.prefix.starts_with('-');
        let typed = ctx.prefix.to_lowercase();
        let (mut folded, mut inside) = (Vec::new(), Vec::new());
        for candidate in candidates {
            if (single_dash && candidate.value.starts_with("--")) || candidate.value.contains('\0')
            {
                continue;
            }
            if candidate.value.starts_with(&ctx.prefix) {
                output.entry(candidate.value.clone()).or_insert(candidate);
            } else if smart {
                let value = candidate.value.to_lowercase();
                if value.starts_with(&typed) {
                    folded.push(candidate);
                } else if value.contains(&typed) {
                    inside.push(candidate);
                }
            }
        }
        if output.is_empty() {
            for candidate in if folded.is_empty() { inside } else { folded } {
                output.entry(candidate.value.clone()).or_insert(candidate);
            }
        }
    }
}

pub(crate) fn candidate_edit(value: &str, position: Position, trailing_space: bool) -> String {
    let mut edit = quote_candidate(value, position, false);
    if trailing_space {
        edit.push(' ');
    }
    edit
}

fn quote_candidate(value: &str, position: Position, home_path: bool) -> String {
    if home_path && let Some(suffix) = value.strip_prefix("~/") {
        return if suffix.is_empty() {
            value.to_owned()
        } else {
            format!("~/{}", quote(suffix))
        };
    }
    if position == Position::Variable
        && (value.starts_with('_') || !value.bytes().all(crate::core::syntax::var_byte))
    {
        format!("'{}'", value.replace('\'', "''"))
    } else {
        quote(value)
    }
}

fn common_prefix<'a>(
    mut names: impl ExactSizeIterator<Item = &'a String>,
    existing: &str,
    position: Position,
    home_path: bool,
) -> Option<String> {
    if names.len() < 2 {
        return None;
    }
    let mut prefix = names.next()?.as_str();
    for name in names {
        let length = prefix
            .chars()
            .zip(name.chars())
            .take_while(|(left, right)| left == right)
            .map(|(character, _)| character.len_utf8())
            .sum();
        prefix = &prefix[..length];
    }
    (prefix.len() > existing.len()).then(|| quote_candidate(prefix, position, home_path))
}

fn names<'a>(words: impl IntoIterator<Item = &'a OsString>) -> Vec<Candidate> {
    words
        .into_iter()
        .filter_map(|word| word.to_str().map(Candidate::word))
        .collect()
}

fn executable_path(program: &str, env: &Environment) -> Option<PathBuf> {
    let executable = |path: &Path| {
        fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        let path = env.cwd.join(program);
        return executable(&path).then_some(path);
    }
    // Resolve the executable directly, including when an rc function wraps it.
    env.path
        .iter()
        .map(|dir| env.cwd.join(dir).join(program))
        .find(|path| executable(path))
}

fn commands(env: &Environment) -> Vec<Candidate> {
    let mut result = names(env.functions.iter().chain(&env.builtins));
    for dir in &env.path {
        let path = env.cwd.join(dir);
        let Ok(entries) = fs::read_dir(path) else {
            continue;
        };
        for item in entries.flatten() {
            let Ok(metadata) = fs::metadata(item.path()) else {
                continue;
            };
            if metadata.is_file()
                && metadata.permissions().mode() & 0o111 != 0
                && let Some(name) = item.file_name().to_str()
            {
                result.push(Candidate::word(name));
            }
        }
    }
    result
}

fn paths(ctx: &Context, env: &Environment, home_path: bool) -> Vec<Candidate> {
    let (parent, prefix) = ctx
        .prefix
        .rsplit_once('/')
        .map_or(("", ctx.prefix.as_str()), |(parent, prefix)| {
            (&ctx.prefix[..parent.len() + 1], prefix)
        });
    let dir =
        if home_path && let (Some(home), Some(suffix)) = (&env.home, parent.strip_prefix("~/")) {
            env.cwd.join(home).join(suffix.trim_start_matches('/'))
        } else if parent.is_empty() {
            env.cwd.clone()
        } else {
            env.cwd.join(Path::new(parent))
        };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                return None;
            }
            let metadata = fs::metadata(entry.path()).ok()?;
            if ctx.position == Position::Command
                && !metadata.is_dir()
                && (!metadata.is_file() || metadata.permissions().mode() & 0o111 == 0)
            {
                return None;
            }
            let candidate = Candidate::word(format!("{parent}{name}"));
            Some(if metadata.is_dir() {
                Candidate {
                    suffix: Suffix::Slash,
                    ..candidate
                }
            } else {
                candidate
            })
        })
        .collect()
}
