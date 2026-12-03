mod capture;
mod completion_worker;
mod terminal_integration;
mod theme_browser;

use self::capture::Capture;
use self::completion_worker::CompletionWorker;
use self::terminal_integration::TerminalIntegration;
use rcrs::completion::{Environment, Registry};
use rcrs::core::{self, Argument, Dialect, Shell};
use rcrs::data::Value;
use rcrs::editor::{
    Completion, Editor, Highlight, Hooks, Keymap, Mode, Outcome, Prompt, Validation,
};
use rcrs::history::{History, HistoryConfig};
use rcrs::themes::{
    ColorCapability, EditorMode, FunctionRequest, GitPoll, GitRequest, GitWorker, PromptContext,
    Slot, ThemeAction, ThemeManager, ansi,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Session {
    themes: Rc<RefCell<ThemeManager>>,
    completions: Rc<RefCell<Registry>>,
    completion_worker: RefCell<CompletionWorker>,
    previous_duration: Rc<Cell<Option<Duration>>>,
    color: ColorCapability,
    no_color: bool,
}

impl Session {
    pub fn new(shell: &mut Shell, terminal: bool) -> Self {
        let mut themes = ThemeManager::new();
        if let Err(error) = themes.load_bundled() {
            eprintln!("theme: bundled library: {error}");
        }
        if terminal && shell.structured_data() {
            themes
                .command(&["use".into(), "workbench".into()])
                .expect("built-in workbench theme");
        }
        let themes = Rc::new(RefCell::new(themes));
        let previous_duration = Rc::new(Cell::new(None));
        let preview_duration = Rc::clone(&previous_duration);
        let color = terminal_color(terminal);
        let no_color = env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
        let registry = Rc::clone(&themes);
        let data_themes = Rc::clone(&themes);
        shell.set_data_builtin_handler(move |_, args| {
            let [
                Argument::Word(command),
                Argument::Word(subcommand),
                Argument::Word(name),
                Argument::Value(layout),
            ] = args
            else {
                return None;
            };
            if command != "theme" || subcommand != "define" {
                return None;
            }
            if matches!(layout, Value::Vector(records) if records.iter().all(|record| {
                matches!(record, Value::String(_) | Value::Bytes(_))
            })) {
                return None;
            }
            Some(match data_themes.borrow_mut().define_value(name, layout) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("theme: {error}");
                    1
                }
            })
        });
        let completions = Rc::new(RefCell::new(Registry::default()));
        let completion_commands = Rc::clone(&completions);
        shell.set_builtin_handler(move |shell, args| {
            let [name, arguments @ ..] = args else {
                return None;
            };
            if name == "complete" {
                return Some(match completion_commands.borrow_mut().command(arguments) {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("complete: {error}");
                        1
                    }
                });
            }
            if name != "theme" {
                return None;
            }
            let result = registry.borrow_mut().command(arguments);
            Some(match result {
                Ok(ThemeAction::None) => 0,
                Ok(ThemeAction::Licenses(notices)) => {
                    print!("{notices}");
                    0
                }
                Ok(ThemeAction::List(names)) => {
                    for name in names {
                        println!("{name}");
                    }
                    0
                }
                Ok(ThemeAction::Browse(names)) => {
                    if !terminal || !io::stdin().is_terminal() || !io::stderr().is_terminal() {
                        eprintln!("theme: browse requires an interactive terminal");
                        return Some(1);
                    }
                    let choice = theme_browser::choose(
                        shell,
                        &registry.borrow(),
                        &names,
                        preview_duration.get(),
                        color,
                        no_color,
                    );
                    match choice {
                        Ok(Some(index)) => match registry
                            .borrow_mut()
                            .command(&["use".into(), names[index].as_str().into()])
                        {
                            Ok(_) => 0,
                            Err(error) => {
                                eprintln!("theme: {error}");
                                1
                            }
                        },
                        Ok(None) => 0,
                        Err(error) => {
                            eprintln!("theme: {error}");
                            1
                        }
                    }
                }
                Ok(ThemeAction::Preview(name)) => {
                    let theme = registry.borrow().get(&name).cloned();
                    match theme {
                        Some(theme) => {
                            let mut context =
                                prompt_context(shell, shell.status(), preview_duration.get());
                            if theme.needs_git() {
                                let mut worker = GitWorker::new();
                                worker.start(GitRequest {
                                    cwd: context.cwd.clone(),
                                    theme_generation: registry.borrow().generation(),
                                    prompt_generation: 0,
                                });
                                context.git = loop {
                                    match worker.poll() {
                                        GitPoll::Ready(_, data) => break data,
                                        GitPoll::Idle => break None,
                                        GitPoll::Pending => {
                                            std::thread::sleep(std::time::Duration::from_millis(5))
                                        }
                                    }
                                };
                            }
                            let status_words = shell.variable(b"status").unwrap_or_default();
                            let slots = [
                                ("primary", Slot::Primary),
                                ("continuation", Slot::Continuation),
                                ("right", Slot::Right),
                            ];
                            let mut captures = HashMap::new();
                            let mut results = HashMap::new();
                            let mut failed = false;
                            for (_, slot) in slots {
                                for request in theme.requests(slot, &context) {
                                    match captures.entry(request) {
                                        std::collections::hash_map::Entry::Occupied(_) => (),
                                        std::collections::hash_map::Entry::Vacant(entry) => {
                                            match Capture::start(
                                                shell,
                                                entry.key(),
                                                context.status,
                                                &status_words,
                                            ) {
                                                Ok(capture) => {
                                                    entry.insert(capture);
                                                }
                                                Err(error) => {
                                                    eprintln!(
                                                        "theme: {:?}: {error}",
                                                        entry.key().name
                                                    );
                                                    failed = true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            while !captures.is_empty() {
                                captures.retain(|request, capture| match capture.poll() {
                                    Some(Ok(output)) => {
                                        results.insert(request.clone(), output);
                                        false
                                    }
                                    Some(Err(error)) => {
                                        eprintln!("theme: {:?}: {error}", request.name);
                                        failed = true;
                                        false
                                    }
                                    None => true,
                                });
                                if !captures.is_empty() {
                                    std::thread::sleep(std::time::Duration::from_millis(5));
                                }
                            }
                            for (label, slot) in slots {
                                let runs = theme.render(slot, &context, &results);
                                println!("{label}: {}", ansi(&runs, color, no_color));
                            }
                            i32::from(failed)
                        }
                        None => 1,
                    }
                }
                Err(message) => {
                    eprintln!("theme: {message}");
                    1
                }
            })
        });

        Self {
            themes,
            completions,
            completion_worker: RefCell::new(CompletionWorker::default()),
            previous_duration,
            color,
            no_color,
        }
    }

    pub fn startup(&self, shell: &mut Shell) {
        let Some(path) = crate::config::path() else {
            return;
        };
        match fs::read(&path) {
            Ok(source) => {
                if let Err(error) = shell.run(&source) {
                    eprintln!("rcrs: {}: {error}", path.display());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("rcrs: {}: {error}", path.display()),
        }
    }

    pub fn edit(&self, shell: &mut Shell) -> io::Result<i32> {
        shell.set_interactive_data(true);
        let mut editor = Editor::new(Keymap::Emacs);
        let mut history = History::new(HistoryConfig::from_env());
        let mut status = shell.status();
        let mut bindings = Vec::new();
        let terminal = TerminalIntegration::detect(io::stderr().is_terminal());
        loop {
            let keymap = if shell.variable(b"rcrs_keymap").is_some_and(|v| v == ["vi"]) {
                Keymap::Vi
            } else {
                Keymap::Emacs
            };
            editor.set_keymap(keymap);
            let configured = shell.variable(b"rcrs_bindings").unwrap_or_default();
            if configured != bindings {
                if let Err(error) = editor.set_bindings(&configured) {
                    eprintln!("rcrs: bindings: {error}");
                }
                bindings = configured;
            }
            let status_words = shell.variable(b"status").unwrap_or_default();
            if shell.dialect() == Dialect::Rakitzis
                && let Err(error) = shell.run_function(b"prompt", &[])
            {
                eprintln!("rcrs: {error}");
            }
            if let Err(error) = history.refresh() {
                eprintln!("rcrs: history: {error}");
            }
            history.set_private(
                shell
                    .variable(b"rcrs_history_private")
                    .is_some_and(|value| value == ["1"]),
            );
            let semantic_prompt = terminal.enabled() && io::stderr().is_terminal();
            let outcome = {
                let mut hooks = EditSession::new(self, shell, &mut history, status, status_words);
                if semantic_prompt {
                    terminal.prompt(&mut io::stderr().lock(), &hooks.context.cwd)?;
                    hooks.semantic_prompt = true;
                }
                editor.read(&mut hooks)?
            };
            match outcome {
                Outcome::Submitted(source) => {
                    let mark_command = semantic_prompt && !source.trim().is_empty();
                    if mark_command {
                        terminal.command_start(&mut io::stderr().lock())?;
                    }
                    let directory = env::current_dir().ok();
                    if let Err(error) = history.record_in(source.as_bytes(), directory.as_deref()) {
                        eprintln!("rcrs: history: {error}");
                    }
                    let result = self.evaluate(shell, source.as_bytes(), &mut status);
                    if mark_command && io::stderr().is_terminal() {
                        terminal.command_end(&mut io::stderr().lock(), result)?;
                    }
                }
                Outcome::Interrupted | Outcome::Rejected => continue,
                Outcome::Eof => {
                    if !shell.can_exit() {
                        eprintln!("rcrs: there are stopped jobs");
                        continue;
                    }
                    shell.hang_up_jobs()?;
                    return Ok(status);
                }
            }
            if shell.exited() {
                shell.hang_up_jobs()?;
                return Ok(status);
            }
        }
    }

    pub fn read(&self, shell: &mut Shell, mut input: impl BufRead) -> io::Result<i32> {
        shell.set_interactive_data(true);
        let mut source = Vec::new();
        let mut status = shell.status();
        loop {
            if source.is_empty()
                && shell.dialect() == Dialect::Rakitzis
                && let Err(error) = shell.run_function(b"prompt", &[])
            {
                eprintln!("rcrs: {error}");
            }
            let slot = if source.is_empty() {
                Slot::Primary
            } else {
                Slot::Continuation
            };
            let displayed = prompt_context(shell, status, self.previous_duration.get());
            let theme = self.themes.borrow().active().clone();
            let prompt = if theme.is_legacy() {
                match slot {
                    Slot::Primary => displayed.primary,
                    _ => displayed.continuation,
                }
                .into_vec()
            } else {
                let mut results = HashMap::new();
                for request in theme.requests(slot, &displayed) {
                    let output = shell
                        .capture_function(request.name.as_bytes(), &request.args)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    results.insert(request, output);
                }
                let runs = theme.render(slot, &displayed, &results);
                ansi(&runs, self.color, self.no_color).into_bytes()
            };
            io::stderr().write_all(&prompt)?;
            io::stderr().flush()?;
            let mut line = Vec::new();
            if input.read_until(b'\n', &mut line)? == 0 {
                if !source.is_empty() {
                    eprintln!("rcrs: unexpected end of input");
                    return Ok(1);
                }
                return Ok(status);
            }
            source.extend_from_slice(&line);
            match core::syntax::check_with_data(&source, shell.dialect(), shell.structured_data()) {
                Err(error) if error.is_incomplete() => continue,
                Err(error) => {
                    if shell.structured_data() {
                        shell.set_status(1);
                        status = 1;
                    }
                    eprintln!("rcrs: {error}");
                }
                Ok(()) => {
                    if shell.dialect() == Dialect::Rakitzis
                        && let Some(path) = shell
                            .variable(b"history")
                            .and_then(|words| words.into_iter().next())
                        && !path.is_empty()
                        && let Err(error) = fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&path)
                            .and_then(|mut file| file.write_all(&source))
                    {
                        eprintln!("rc: {}: {error}", path.to_string_lossy());
                    }
                    self.evaluate(shell, &source, &mut status);
                }
            }
            if shell.exited() {
                return Ok(status);
            }
            source.clear();
        }
    }

    fn evaluate(&self, shell: &mut Shell, source: &[u8], status: &mut i32) -> i32 {
        let start = Instant::now();
        let result = shell.run(source);
        self.previous_duration.set(Some(start.elapsed()));
        match result {
            Ok(code) => {
                *status = code;
                display_data_result(shell);
                code
            }
            Err(error) => {
                if shell.structured_data() {
                    *status = shell.status();
                }
                eprintln!("rcrs: {error}");
                1
            }
        }
    }
}

fn display_data_result(shell: &mut Shell) {
    if let Some(value) = shell.take_data_result() {
        match rcrs::data::encode("rcrs", &value) {
            Ok(text) => {
                let display: String = text
                    .chars()
                    .map(|ch| {
                        if ch.is_control() && ch != '\n' {
                            ch.escape_default().to_string()
                        } else {
                            ch.to_string()
                        }
                    })
                    .collect();
                eprintln!("{display}");
            }
            Err(_) => eprintln!("{value:?}"),
        }
    }
}

struct EditSession<'a> {
    session: &'a Session,
    shell: &'a mut Shell,
    history: &'a mut History,
    context: PromptContext,
    semantic_prompt: bool,
    git: GitWorker,
    generation: u64,
    status_words: Vec<OsString>,
    captures: HashMap<FunctionRequest, Capture>,
    results: HashMap<FunctionRequest, Vec<u8>>,
}

impl<'a> EditSession<'a> {
    fn new(
        session: &'a Session,
        shell: &'a mut Shell,
        history: &'a mut History,
        status: i32,
        status_words: Vec<OsString>,
    ) -> Self {
        let context = prompt_context(shell, status, session.previous_duration.get());
        let mut git = GitWorker::new();
        let themes = session.themes.borrow();
        let generation = themes.generation();
        if themes.active().needs_git() {
            git.start(GitRequest {
                cwd: context.cwd.clone(),
                theme_generation: generation,
                prompt_generation: 0,
            });
        }
        drop(themes);
        Self {
            session,
            shell,
            history,
            context,
            semantic_prompt: false,
            git,
            generation,
            status_words,
            captures: HashMap::new(),
            results: HashMap::new(),
        }
    }

    fn render(&mut self, slot: Slot) -> String {
        let theme = self.session.themes.borrow().active().clone();
        for request in theme.requests(slot, &self.context) {
            if !self.results.contains_key(&request) && !self.captures.contains_key(&request) {
                match Capture::start(
                    self.shell,
                    &request,
                    self.context.status,
                    &self.status_words,
                ) {
                    Ok(capture) => {
                        self.captures.insert(request, capture);
                    }
                    Err(_) => {
                        self.results.insert(request, Vec::new());
                    }
                }
            }
        }
        self.captures.retain(|request, capture| {
            if let Some(output) = capture.poll() {
                self.results
                    .insert(request.clone(), output.unwrap_or_default());
                false
            } else {
                true
            }
        });
        let runs = theme.render(slot, &self.context, &self.results);
        ansi(&runs, self.session.color, self.session.no_color)
    }
}

impl Hooks for EditSession<'_> {
    fn semantic_prompt(&self) -> bool {
        self.semantic_prompt
    }

    fn check(&mut self, source: &str) -> Validation {
        match core::syntax::check_with_data(
            source.as_bytes(),
            self.shell.dialect(),
            self.shell.structured_data(),
        ) {
            Ok(()) => Validation::Complete,
            Err(error) if error.is_incomplete() => Validation::Incomplete,
            Err(error) => Validation::Error(error.to_string()),
        }
    }

    fn prompt_open(&mut self, _continuation: bool) {
        self.captures.clear();
        self.results.clear();
    }

    fn history(&mut self) -> Vec<String> {
        if let Err(error) = self.history.refresh() {
            eprintln!("rcrs: history: {error}");
        }
        self.history
            .entries()
            .iter()
            .filter_map(|entry| String::from_utf8(entry.source.clone()).ok())
            .collect()
    }

    fn suggestion(&self, prefix: &str) -> Option<&str> {
        self.history.suggestion(prefix, Some(&self.context.cwd))
    }

    fn complete(&mut self, source: &str, cursor: usize) -> Option<Completion> {
        let mut builtins: Vec<_> = [
            "bg", "builtin", "cd", "echo", "eval", "exec", "exit", "fg", "flag", "jobs", "shift",
            "theme", "wait", "whatis",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        if self.shell.structured_data() {
            builtins.extend(
                rcrs::data::operations::OPERATIONS
                    .iter()
                    .chain([&b"data"[..], &b"emit"[..], &b"yield"[..]].iter())
                    .map(|name| OsStr::from_bytes(name).to_owned()),
            );
        }
        let environment = Environment {
            cwd: self.context.cwd.clone(),
            home: self.context.home.clone(),
            path: self.shell.variable(b"path").unwrap_or_default(),
            functions: self
                .shell
                .functions()
                .map(|name| OsStr::from_bytes(name).to_owned())
                .collect(),
            variables: self
                .shell
                .variables()
                .map(|name| OsStr::from_bytes(name).to_owned())
                .collect(),
            builtins,
            dialect: self.shell.dialect(),
            rc_compat: !self.shell.structured_data(),
        };
        let registry = self.session.completions.borrow();
        if registry.needs_worker(source, cursor, &environment)
            && self
                .session
                .completion_worker
                .borrow_mut()
                .start(|| registry.complete(source, cursor, &environment))
                .is_ok()
        {
            return None;
        }
        registry.complete_without_worker(source, cursor, &environment)
    }

    fn poll_completion(&mut self) -> Option<Option<Completion>> {
        self.session.completion_worker.borrow_mut().poll()
    }

    fn cancel_completion(&mut self) {
        self.session.completion_worker.borrow_mut().cancel();
    }

    fn notifications(&mut self) -> Vec<String> {
        let notices = self
            .shell
            .poll_jobs()
            .unwrap_or_else(|error| vec![format!("rcrs: jobs: {error}")]);
        self.context.jobs = self.shell.job_count();
        self.context.stopped_jobs = self.shell.stopped_job_count();
        notices
    }

    fn style(&mut self, role: &str) -> Option<String> {
        self.session
            .themes
            .borrow()
            .active()
            .role(role)
            .map(|style| style.ansi_prefix(self.session.color, self.session.no_color))
    }

    fn highlight(&mut self, source: &str) -> Vec<Highlight> {
        use rcrs::core::syntax::TokenKind;
        let themes = self.session.themes.borrow();
        let theme = themes.active();
        let Ok(tokens) = core::syntax::lex_with_data(
            source.as_bytes(),
            self.shell.dialect(),
            self.shell.structured_data(),
        ) else {
            return Vec::new();
        };
        let mut command = true;
        tokens
            .into_iter()
            .filter_map(|token| {
                let role = match token.kind {
                    TokenKind::Word(_, quoted) => {
                        let initial = std::mem::replace(&mut command, false);
                        if quoted {
                            "quote"
                        } else if initial {
                            "command"
                        } else {
                            return None;
                        }
                    }
                    TokenKind::Pipe(..)
                    | TokenKind::DataPipe
                    | TokenKind::Op(
                        core::syntax::Op::Semi
                        | core::syntax::Op::Newline
                        | core::syntax::Op::And
                        | core::syntax::Op::Or,
                    ) => {
                        command = true;
                        "operator"
                    }
                    _ => "operator",
                };
                let style = theme
                    .role(role)?
                    .ansi_prefix(self.session.color, self.session.no_color);
                (!style.is_empty()).then_some(Highlight {
                    range: token.span,
                    style,
                })
            })
            .collect()
    }

    fn prompt(&mut self, continuation: bool, mode: Mode) -> Prompt {
        if let GitPoll::Ready(request, data) = self.git.poll()
            && request.theme_generation == self.generation
            && request.cwd == self.context.cwd
        {
            self.context.git = data;
        }
        self.context.mode = match mode {
            Mode::Emacs => None,
            Mode::ViInsert => Some(EditorMode::Insert),
            Mode::ViNormal => Some(EditorMode::Normal),
        };
        if continuation {
            Prompt {
                left: self.render(Slot::Continuation),
                right: String::new(),
            }
        } else {
            Prompt {
                left: self.render(Slot::Primary),
                right: self.render(Slot::Right),
            }
        }
    }
}

fn prompt_context(shell: &Shell, status: i32, duration: Option<Duration>) -> PromptContext {
    let dialect = shell.dialect();
    let prompt = shell.variable(b"prompt").unwrap_or_else(|| match dialect {
        Dialect::Plan9Port => vec!["% ".into(), " ".into()],
        Dialect::Rakitzis => vec!["; ".into(), OsString::new()],
    });
    PromptContext {
        cwd: env::current_dir().unwrap_or_default(),
        home: shell
            .variable(b"home")
            .and_then(|words| words.into_iter().next())
            .map(PathBuf::from),
        user: env::var_os("USER"),
        host: hostname(),
        status,
        failed: status != 0,
        jobs: shell.job_count(),
        stopped_jobs: shell.stopped_job_count(),
        duration,
        primary: prompt.first().cloned().unwrap_or_default(),
        continuation: prompt.get(1).cloned().unwrap_or_default(),
        ..PromptContext::default()
    }
}

fn hostname() -> Option<OsString> {
    let mut buffer = [0u8; 256];
    // gethostname writes at most the buffer length and may omit the terminator.
    let result = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    (result == 0).then(|| {
        let end = buffer
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(buffer.len());
        OsStr::from_bytes(&buffer[..end]).to_owned()
    })
}

fn terminal_color(terminal: bool) -> ColorCapability {
    if !terminal || env::var_os("TERM").is_none_or(|term| term == "dumb") {
        ColorCapability::Plain
    } else if env::var_os("COLORTERM").is_some_and(|value| value == "truecolor" || value == "24bit")
    {
        ColorCapability::TrueColor
    } else if env::var("TERM").is_ok_and(|term| term.ends_with("256color")) {
        ColorCapability::Indexed256
    } else {
        ColorCapability::Ansi16
    }
}
