mod buffer_editor;
mod capture;
mod completion_worker;
mod keymap;
mod picker;
mod preferences;
mod preferences_browser;
mod prompt_program;
mod starship;
mod terminal_integration;
mod terminal_policy;
mod theme_browser;

use self::capture::Capture;
use self::completion_worker::CompletionWorker;
use self::keymap::{BrowserAdapter, binding_action, chord_timeout};
use self::preferences::Preferences;
use self::prompt_program::{Appearance, Evaluation, Input as PromptInput};
use self::terminal_integration::TerminalIntegration;
use self::terminal_policy::{ResolvedColors, TerminalCapabilities};
pub(crate) use keymap::{KeymapConfig, chord_timeout as editor_chord_timeout};
use rcrs::completion::{Environment, Registry};
use rcrs::core::{self, Argument, Dialect, PinnedFunction, Shell};
use rcrs::data::Value;
use rcrs::editor::{
    BindingMap, BindingRun, Bindings, CategorizedCompletion, Editor, EditorAction, Highlight,
    Hooks, Keymap, Mode, Outcome, PickerKind, Prompt, Validation, render_prompt, terminal_viewport,
};
use rcrs::history::{History, HistoryConfig};
use rcrs::themes::{
    ColorCapability, EditorMode, FunctionRequest, GitPoll, GitRequest, GitWorker, PromptContext,
    Slot, Theme, ThemeAction, ThemeManager, ansi, display_text,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::ops::Range;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Session {
    menus: Rc<RefCell<rcrs::editor::MenuRegistry>>,
    themes: Rc<RefCell<ThemeManager>>,
    completions: Rc<RefCell<Registry>>,
    completion_worker: Rc<RefCell<CompletionWorker>>,
    preferences: Rc<RefCell<Option<Preferences>>>,
    previous_duration: Rc<Cell<Option<Duration>>>,
    keys: Rc<KeymapConfig>,
    capabilities: TerminalCapabilities,
}

impl Session {
    pub fn new(shell: &mut Shell, terminal: bool) -> Self {
        let mut themes = ThemeManager::new();
        if let Err(error) = themes.load_bundled() {
            eprintln!("theme: bundled library: {error}");
        }
        if shell.structured_data() {
            let status = shell.status();
            let status_words = shell.variable(b"status").unwrap_or_default();
            if let Err(error) = shell.run(rcrs::themes::BUNDLED_PROMPT_PROGRAMS) {
                eprintln!("theme: bundled programs: {error}");
            }
            shell.restore_status(status, status_words);
        }
        if terminal && shell.structured_data() {
            themes
                .command(&["use".into(), "workbench".into()])
                .expect("built-in workbench theme");
        }
        let themes = Rc::new(RefCell::new(themes));
        let previous_duration = Rc::new(Cell::new(None));
        let last_duration = Rc::clone(&previous_duration);
        let capabilities = TerminalCapabilities::detect(terminal);
        let registry = Rc::clone(&themes);
        let data_themes = Rc::clone(&themes);
        let menus = Rc::new(RefCell::new(rcrs::editor::MenuRegistry::default()));
        let menu_definitions = Rc::clone(&menus);
        let menu_commands = Rc::clone(&menus);
        let completions = Rc::new(RefCell::new(Registry::default()));
        if terminal && shell.structured_data() {
            use rcrs::completion::Candidate;
            let mut registry = completions.borrow_mut();
            registry.register(
                ["config"],
                [
                    "browse", "list", "show", "set", "try", "apply", "follow", "reset", "refresh",
                    "file",
                ]
                .into_iter()
                .map(Candidate::word)
                .collect(),
            );
        }
        let completion_commands = Rc::clone(&completions);
        let keys = Rc::new(KeymapConfig::default());
        let key_commands = Rc::clone(&keys);
        let session = Self {
            menus,
            themes,
            completions,
            previous_duration,
            keys,
            capabilities,
            completion_worker: Rc::new(RefCell::new(CompletionWorker::default())),
            preferences: Rc::new(RefCell::new(None)),
        };
        let config_session = session.clone();
        let data_session = session.clone();
        shell.set_data_builtin_handler(move |shell, args| {
            if let [Argument::Word(name), rest @ ..] = args
                && name == "config"
                && rest.iter().any(|arg| matches!(arg, Argument::Value(_)))
            {
                return Some(data_session.config_command(shell, rest));
            }
            let [
                Argument::Word(command),
                Argument::Word(subcommand),
                Argument::Word(name),
                Argument::Value(layout),
            ] = args
            else {
                return None;
            };
            if command == "menu" && subcommand == "define" {
                return Some(
                    match name
                        .to_str()
                        .ok_or_else(|| "expected a UTF-8 frontend name".into())
                        .and_then(|name| menu_definitions.borrow_mut().define(name, layout))
                    {
                        Ok(()) => 0,
                        Err(error) => {
                            eprintln!("menu: {error}");
                            1
                        }
                    },
                );
            }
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
        shell.set_builtin_handler_names(crate::help::builtin_names(shell, true));
        shell.set_reentrant_builtin_handler(move |shell, args| {
            let [name, arguments @ ..] = args else {
                return None;
            };
            if name == "config" && shell.structured_data() && terminal {
                let open =
                    arguments.is_empty() || arguments.first().is_some_and(|arg| arg == "browse");
                let interactive = shell.is_standalone_command()
                    && io::stdin().is_terminal()
                    && io::stderr().is_terminal()
                    && io::stdout().is_terminal();
                if open && interactive {
                    if arguments.len() > 2 {
                        eprintln!("config: usage: config browse [GROUP|KEY]");
                        return Some(1);
                    }
                    let target = arguments.get(1).and_then(|arg| arg.to_str());
                    return Some(match config_session.open_preferences(shell, target) {
                        Ok(()) => 0,
                        Err(error) => {
                            eprintln!("config: {error}");
                            1
                        }
                    });
                }
                let args: Vec<_> = arguments.iter().cloned().map(Argument::Word).collect();
                return Some(config_session.config_command(shell, &args));
            }
            if name == "menu" && shell.structured_data() {
                return Some(match menu_commands.borrow_mut().command(arguments) {
                    Ok(value) => {
                        if let Some(value) = value {
                            shell.set_data_result(value);
                        }
                        0
                    }
                    Err(error) => {
                        eprintln!("menu: {error}");
                        1
                    }
                });
            }
            if name == "complete" {
                return Some(match completion_commands.borrow_mut().command(arguments) {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("complete: {error}");
                        1
                    }
                });
            }
            if name == "bind" || name == "editor" {
                let result = if name == "bind" {
                    key_commands.command(shell, arguments)
                } else {
                    key_commands.editor(shell, arguments)
                };
                return Some(match result {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("{}: {error}", name.to_string_lossy());
                        1
                    }
                });
            }
            if name == "tutorial" {
                return Some(crate::tutorial::builtin(shell, arguments));
            }
            if name == "help" {
                return Some(crate::help::session_command(
                    shell,
                    arguments,
                    true,
                    Some(&key_commands),
                    |shell, topics, start| {
                        let shared = RefCell::new(shell);
                        let mut hooks = BrowserAdapter {
                            keys: &key_commands,
                            shell: &shared,
                        };
                        rcrs::editor::browse_help_from(topics, start, Some(&mut hooks))
                    },
                ));
            }
            if name != "theme" {
                return None;
            }
            let colors = config_session.colors();
            let result = registry.borrow_mut().command(arguments);
            Some(match result {
                Ok(ThemeAction::None) => 0,
                Ok(ThemeAction::Context) => {
                    if !shell.structured_data() {
                        eprintln!("theme: context requires rcrs structured data");
                        return Some(1);
                    }
                    let mut context = prompt_context(shell, shell.status(), last_duration.get());
                    context.mode = configured_editor_mode(shell);
                    let status_words = shell.variable(b"status").unwrap_or_default();
                    let value = PromptInput {
                        context: &context,
                        status_words: &status_words,
                        appearance: Appearance::new(shell, colors.capability, colors.no_color),
                        viewport: terminal_viewport(),
                        preview: false,
                    }
                    .value();
                    shell.set_data_result(value);
                    0
                }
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
                    if shell.is_subshell()
                        || !terminal
                        || !io::stdin().is_terminal()
                        || !io::stderr().is_terminal()
                    {
                        eprintln!("theme: browse requires an interactive terminal");
                        return Some(1);
                    }
                    let themes = registry.borrow().clone();
                    let choice = theme_browser::choose(
                        shell,
                        &themes,
                        &names,
                        last_duration.get(),
                        colors.capability,
                        colors.no_color,
                        &key_commands,
                    );
                    if shell.exited() {
                        return Some(shell.status());
                    }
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
                    let (theme, generation) = {
                        let themes = registry.borrow();
                        (themes.get(&name).cloned(), themes.generation())
                    };
                    match theme {
                        Some(theme) => preview_theme(
                            shell,
                            &name,
                            &theme,
                            generation,
                            last_duration.get(),
                            colors.capability,
                            colors.no_color,
                        ),
                        None => 1,
                    }
                }
                Err(message) => {
                    eprintln!("theme: {message}");
                    1
                }
            })
        });

        session
    }

    fn colors(&self) -> ResolvedColors {
        let preferences = self.preferences.borrow();
        self.capabilities.colors(
            preferences
                .as_ref()
                .map_or("auto", Preferences::color_policy),
        )
    }

    fn appearance(&self, shell: &Shell) -> Appearance {
        let colors = self.colors();
        Appearance::new(shell, colors.capability, colors.no_color)
    }

    fn integration_enabled(&self) -> bool {
        let preferences = self.preferences.borrow();
        self.capabilities.integration(
            preferences
                .as_ref()
                .map_or("auto", Preferences::integration_policy),
        )
    }

    pub fn startup(&self, shell: &mut Shell) {
        let path = crate::config::path().map(|path| {
            if path.is_absolute() {
                path
            } else {
                env::current_dir().unwrap_or_default().join(path)
            }
        });
        if let Some(active) = path.clone() {
            shell.set_source_filter(move |path, source, dialect| {
                let same_file = path == active
                    || fs::canonicalize(path)
                        .ok()
                        .zip(fs::canonicalize(&active).ok())
                        .is_some_and(|(left, right)| left == right);
                if same_file {
                    crate::config::parse_profile(&source, dialect).map(|profile| profile.source)
                } else {
                    Ok(source)
                }
            });
        }
        let mut startup_error = None;
        let profile = path.as_ref().and_then(|path| {
            match crate::config::read_startup_profile(path, shell.dialect()) {
                Ok((profile, diagnostic)) => {
                    if let Some(error) = diagnostic {
                        eprintln!("config: {error}");
                        startup_error = Some(error);
                    }
                    if let Err(error) = shell.run(&profile.source) {
                        eprintln!("rcrs: {}: {error}", path.display());
                    }
                    Some(profile)
                }
                Err(error) => {
                    eprintln!("rcrs: {}: {error}", path.display());
                    startup_error = Some(error);
                    None
                }
            }
        });
        if shell.structured_data() {
            let mut preferences = Preferences::initialize(
                path,
                shell,
                &mut self.themes.borrow_mut(),
                &mut self.completions.borrow_mut(),
                profile,
                Rc::clone(&self.menus),
                Rc::clone(&self.keys),
            );
            if let Some(error) = startup_error {
                preferences.mark_initial_error(error);
            }
            preferences.set_terminal_capabilities(self.capabilities);
            self.preferences.replace(Some(preferences));
        }
    }

    fn config_command(&self, shell: &mut Shell, args: &[Argument]) -> i32 {
        let Some(mut prefs) = self.preferences.try_borrow_mut().ok() else {
            eprintln!("config: preferences busy");
            return 1;
        };
        let Some(prefs) = prefs.as_mut() else {
            eprintln!("config: preferences unavailable during startup");
            return 1;
        };
        match prefs.command(
            shell,
            &mut self.themes.borrow_mut(),
            &mut self.completions.borrow_mut(),
            args,
        ) {
            Ok(Some((value, text))) => {
                if shell.in_data_pipe() || io::stdout().is_terminal() {
                    shell.set_data_result_with_display(value, Some(text));
                } else {
                    print!("{text}");
                }
                0
            }
            Ok(None) => 0,
            Err(error) => {
                eprintln!("config: {error}");
                1
            }
        }
    }

    fn refresh_preferences(&self, shell: &mut Shell, force: bool) -> Result<bool, String> {
        if let Some(prefs) = self.preferences.borrow_mut().as_mut() {
            prefs.refresh(
                shell,
                &mut self.themes.borrow_mut(),
                &mut self.completions.borrow_mut(),
                force,
            )
        } else {
            Ok(false)
        }
    }

    fn history_policy(&self) -> (usize, usize, Option<PathBuf>) {
        if let Some(preferences) = self.preferences.borrow().as_ref() {
            (
                preferences.history_capacity(),
                preferences.history_retention(),
                HistoryConfig::journal_path().filter(|_| preferences.history_persistence()),
            )
        } else {
            let config = HistoryConfig::from_env();
            (
                config.capacity,
                HistoryConfig::startup_retention(),
                config.path,
            )
        }
    }

    fn update_history_status(&self, history: &History) {
        if let Some(preferences) = self.preferences.borrow_mut().as_mut() {
            preferences.set_history_error(history.storage_error().map(str::to_owned));
        }
    }

    fn configure_history(&self, shell: &Shell, history: &mut History) -> io::Result<()> {
        let (capacity, retention, path) = self.history_policy();
        if self
            .preferences
            .borrow_mut()
            .as_mut()
            .is_some_and(Preferences::take_history_retry)
        {
            history.retry_persistence();
        }
        history.set_private(
            shell
                .variable(b"rcrs_history_private")
                .is_some_and(|value| value == ["1"]),
        );
        let result = history.configure(capacity, retention, path);
        self.update_history_status(history);
        result
    }

    fn record_history(
        &self,
        shell: &mut Shell,
        history: &mut History,
        source: &[u8],
        directory: Option<&std::path::Path>,
    ) {
        // Serialize a history append with saves to the active profile so a
        // terminal cannot compact using an older shared retention policy.
        let profile = self
            .preferences
            .borrow()
            .as_ref()
            .and_then(|preferences| preferences.path().map(ToOwned::to_owned));
        let profile_lock = profile
            .as_deref()
            .map(crate::config::lock_active_profile)
            .transpose();
        if let Some(preferences) = self.preferences.borrow_mut().as_mut() {
            preferences.check_at_command_boundary();
        }
        if let Err(error) = self.refresh_preferences(shell, false) {
            eprintln!("config: {error}");
        }
        if let Err(error) = self.configure_history(shell, history) {
            eprintln!("rcrs: history: {error}");
        }
        let compact = profile_lock.is_ok()
            && self
                .preferences
                .borrow()
                .as_ref()
                .is_none_or(Preferences::valid_revision);
        if let Some(preferences) = self.preferences.borrow_mut().as_mut() {
            preferences.set_retention_error(profile_lock.as_ref().err().map(ToString::to_string));
        }
        // Hold the profile lock until the journal's append/compaction finishes.
        if let Err(error) = history.record_with_compaction(source, directory, compact) {
            eprintln!("rcrs: history: {error}");
        }
        drop(profile_lock);
        self.update_history_status(history);
    }

    fn open_preferences(&self, shell: &mut Shell, target: Option<&str>) -> io::Result<()> {
        if self.preferences.borrow().is_none() {
            return Err(io::Error::other("preferences unavailable during startup"));
        }
        let mut history = History::new(HistoryConfig {
            path: None,
            capacity: 0,
        });
        let terminal = TerminalIntegration::new(false);
        let status = shell.status();
        let words = shell.variable(b"status").unwrap_or_default();
        let mut hooks = EditSession::new(self, shell, &mut history, &terminal, status, words);
        hooks.history_active = false;
        preferences_browser::browse(&mut hooks, target)
    }

    pub fn edit(&self, shell: &mut Shell) -> io::Result<i32> {
        if shell.structured_data() && self.preferences.borrow().is_none() {
            let mut preferences = Preferences::initialize(
                None,
                shell,
                &mut self.themes.borrow_mut(),
                &mut self.completions.borrow_mut(),
                None,
                Rc::clone(&self.menus),
                Rc::clone(&self.keys),
            );
            preferences.set_terminal_capabilities(self.capabilities);
            self.preferences.replace(Some(preferences));
        }
        shell.set_interactive_data(true);
        shell.enable_directory_trail();
        let mut editor = Editor::new(Keymap::Emacs);
        let mut history = History::new(HistoryConfig::from_env());
        let mut status = shell.status();
        loop {
            if let Err(error) = self.refresh_preferences(shell, false) {
                eprintln!("config: {error}");
            }
            let keymap = if shell.variable(b"rcrs_keymap").is_some_and(|v| v == ["vi"]) {
                Keymap::Vi
            } else {
                Keymap::Emacs
            };
            editor.set_keymap(keymap);
            if let Err(error) = self.keys.sync_legacy(shell) {
                eprintln!("rcrs: bindings: {error}");
            }
            let status_words = shell.variable(b"status").unwrap_or_default();
            if let Err(error) = shell.run_prompt_hook() {
                eprintln!("rcrs: {error}");
            }
            if let Err(error) = shell.run_directory_hook() {
                eprintln!("rcrs: rcrs_chpwd: {error}");
            }
            if let Err(error) = self.configure_history(shell, &mut history) {
                eprintln!("rcrs: history: {error}");
            }
            if let Err(error) = history.refresh() {
                eprintln!("rcrs: history: {error}");
            }
            self.update_history_status(&history);
            // Fix the integration policy for this prompt and its subsequent
            // command. A change mid-draft or mid-command applies to the next
            // prompt, keeping command start/end markers paired.
            let terminal = TerminalIntegration::new(self.integration_enabled());
            let semantic_prompt = terminal.enabled() && io::stderr().is_terminal();
            let outcome = {
                let mut hooks =
                    EditSession::new(self, shell, &mut history, &terminal, status, status_words);
                if semantic_prompt {
                    terminal.prompt(&mut io::stderr().lock(), &hooks.context.cwd)?;
                    hooks.semantic_prompt = true;
                }
                let outcome = editor.read(&mut hooks)?;
                status = hooks.context.status;
                outcome
            };
            match outcome {
                Outcome::Submitted(source) => {
                    // Navigation inside the editor may have changed directories.
                    if let Err(error) = shell.run_directory_hook() {
                        eprintln!("rcrs: rcrs_chpwd: {error}");
                    }
                    let mark_command = semantic_prompt && !source.trim().is_empty();
                    if mark_command {
                        terminal.command_start(&mut io::stderr().lock())?;
                    }
                    let directory = env::current_dir().ok();
                    self.record_history(
                        shell,
                        &mut history,
                        source.as_bytes(),
                        directory.as_deref(),
                    );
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
        let mut program = Evaluation::default();
        let mut status_words = Vec::new();
        loop {
            if source.is_empty() {
                program = Evaluation::default();
                status_words = shell.variable(b"status").unwrap_or_default();
            }
            if source.is_empty()
                && let Err(error) = shell.run_prompt_hook()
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
                let appearance = self.appearance(shell);
                let snapshot = || PromptInput {
                    context: &displayed,
                    status_words: &status_words,
                    appearance,
                    viewport: terminal_viewport(),
                    preview: false,
                };
                program.refresh(shell, &theme, snapshot());
                let mut results = HashMap::new();
                for request in theme.requests(slot, &displayed) {
                    let output = shell
                        .capture_function(request.name.as_bytes(), &request.args)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    results.insert(request, output);
                }
                while program.pending() {
                    std::thread::sleep(Duration::from_millis(5));
                    program.refresh(shell, &theme, snapshot());
                }
                appearance
                    .slot(program.result.as_ref(), slot)
                    .unwrap_or_else(|| {
                        ansi(
                            &theme.render(slot, &displayed, &results),
                            appearance.color,
                            appearance.no_color,
                        )
                    })
                    .into_bytes()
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
    if let Some((value, display)) = shell.take_data_result_with_display() {
        let text = display.map_or_else(|| rcrs::data::encode("rcrs", &value), Ok);
        match text {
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

struct MenuFunctions {
    session_id: u64,
    functions: HashMap<String, PinnedFunction>,
}

struct MenuCallback {
    session_id: u64,
    name: String,
    snapshot: Value,
    capture: Option<Capture>,
    result: Option<Result<Value, String>>,
}

struct EditSession<'a> {
    session: &'a Session,
    shell: &'a mut Shell,
    history: &'a mut History,
    history_active: bool,
    terminal: &'a TerminalIntegration,
    context: PromptContext,
    semantic_prompt: bool,
    git: GitWorker,
    generation: u64,
    status_words: Vec<OsString>,
    captures: HashMap<FunctionRequest, Capture>,
    picker_capture: Option<(Capture, Range<usize>)>,
    menu_callback: Option<MenuCallback>,
    menu_functions: Option<MenuFunctions>,
    results: HashMap<FunctionRequest, Vec<u8>>,
    program: Evaluation,
    appearance: Appearance,
    viewport: (usize, usize),
    preference_notice: Option<String>,
}

impl<'a> EditSession<'a> {
    fn new(
        session: &'a Session,
        shell: &'a mut Shell,
        history: &'a mut History,
        terminal: &'a TerminalIntegration,
        status: i32,
        status_words: Vec<OsString>,
    ) -> Self {
        let context = prompt_context(shell, status, session.previous_duration.get());
        let appearance = session.appearance(shell);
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
            history_active: true,
            terminal,
            context,
            semantic_prompt: false,
            git,
            generation,
            status_words,
            captures: HashMap::new(),
            picker_capture: None,
            menu_callback: None,
            menu_functions: None,
            results: HashMap::new(),
            program: Evaluation::default(),
            appearance,
            viewport: (80, 24),
            preference_notice: None,
        }
    }

    fn refresh_directory(&mut self) -> io::Result<()> {
        self.prompt_open(false);
        self.program = Evaluation::default();
        self.git = GitWorker::new();
        self.context = prompt_context(
            self.shell,
            self.context.status,
            self.session.previous_duration.get(),
        );
        if self.session.themes.borrow().active().needs_git() {
            self.git.start(GitRequest {
                cwd: self.context.cwd.clone(),
                theme_generation: self.generation,
                prompt_generation: 0,
            });
        }
        if self.semantic_prompt {
            self.terminal
                .report_directory(&mut io::stderr().lock(), &self.context.cwd)?;
        }
        Ok(())
    }

    fn reconfigure_preferences(&mut self) {
        let prompt = prompt_words(self.shell);
        self.context.primary = prompt.first().cloned().unwrap_or_default();
        self.context.continuation = prompt.get(1).cloned().unwrap_or_default();
        self.context.home = self
            .shell
            .variable(b"home")
            .and_then(|words| words.into_iter().next())
            .map(PathBuf::from);
        self.appearance = self.session.appearance(self.shell);
        if self.history_active
            && let Err(error) = self.session.configure_history(self.shell, self.history)
        {
            self.preference_notice = Some(format!("history: {error}"));
        }
        self.program = Evaluation::default();
        self.captures.clear();
        self.results.clear();
        self.git = GitWorker::new();
        let themes = self.session.themes.borrow();
        self.generation = themes.generation();
        if themes.active().needs_git() {
            self.git.start(GitRequest {
                cwd: self.context.cwd.clone(),
                theme_generation: self.generation,
                prompt_generation: 0,
            });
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
        ansi(&runs, self.appearance.color, self.appearance.no_color)
    }
}

pub(crate) fn prefix_hints_enabled(shell: &Shell) -> bool {
    shell
        .variable(b"rcrs_prefix_hints")
        .is_none_or(|value| value != ["0"])
}

impl EditSession<'_> {
    fn analysis_options(&self) -> rcrs::analysis::Options {
        rcrs::analysis::Options {
            dialect: self.shell.dialect(),
            rc_compat: !self.shell.structured_data(),
        }
    }

    fn preference_completions(
        &self,
        context: &rcrs::completion::Context,
    ) -> Option<Vec<rcrs::completion::Candidate>> {
        use rcrs::completion::{Candidate, Position};
        if context.command.as_deref() == Some("config")
            && context.position == Position::Argument
            && let [operation] = context.arguments.as_slice()
            && matches!(
                operation.as_str(),
                "browse" | "show" | "set" | "try" | "follow" | "reset"
            )
        {
            let mut choices = if matches!(operation.as_str(), "browse" | "show") {
                preferences::preference_ids()
                    .map(Candidate::word)
                    .collect::<Vec<_>>()
            } else {
                preferences::writable_preference_ids()
                    .map(Candidate::word)
                    .collect::<Vec<_>>()
            };
            if let Some(preferences) = self.session.preferences.borrow().as_ref() {
                choices.extend(preferences.route_ids().map(Candidate::word));
                choices.extend(preferences.collection_ids().map(Candidate::word));
            }
            if operation == "browse" {
                choices.extend(preferences::preference_groups().map(Candidate::word));
            }
            return Some(choices);
        }
        preferences::argument_choices(
            context,
            self.shell,
            &self.session.themes.borrow(),
            &self.session.menus.borrow(),
        )
    }

    fn open_help(
        &mut self,
        pages: &[rcrs::editor::HelpTopic],
        start: rcrs::editor::HelpStart<'_>,
    ) -> io::Result<()> {
        let shared = RefCell::new(&mut *self.shell);
        let mut hooks = BrowserAdapter {
            keys: &self.session.keys,
            shell: &shared,
        };
        rcrs::editor::browse_help_from(pages, start, Some(&mut hooks))
    }
}

impl Hooks for EditSession<'_> {
    fn refresh_preferences(&mut self) -> bool {
        let completion_modes = |session: &Session| {
            let registry = session.completions.borrow();
            (registry.smart_matching(), registry.mixed_option_prefixes())
        };
        let before_modes = completion_modes(self.session);
        let before_keymap = self.active_keymap();
        let before_routes = self.session.menus.borrow().route_generation();
        let before_bindings = self.session.keys.bindings.borrow().generation();
        let before_provider = self.shell.variable(b"rcrs_picker_provider");
        let environment = |session: &Session| {
            session
                .preferences
                .borrow()
                .as_ref()
                .map(Preferences::environment_generation)
        };
        let before_environment = environment(self.session);
        match self.session.refresh_preferences(self.shell, false) {
            Ok(changed) => {
                if changed {
                    self.reconfigure_preferences();
                }
            }
            Err(error) => {
                self.preference_notice = Some(format!("config: {error}"));
                self.reconfigure_preferences();
            }
        }
        before_modes != completion_modes(self.session)
            || before_keymap != self.active_keymap()
            || before_routes != self.session.menus.borrow().route_generation()
            || before_bindings != self.session.keys.bindings.borrow().generation()
            || before_provider != self.shell.variable(b"rcrs_picker_provider")
            || before_environment != environment(self.session)
    }

    fn active_keymap(&self) -> Option<Keymap> {
        Some(
            if self
                .shell
                .variable(b"rcrs_keymap")
                .is_some_and(|v| v == ["vi"])
            {
                Keymap::Vi
            } else {
                Keymap::Emacs
            },
        )
    }

    fn browse_preferences(&mut self) -> io::Result<()> {
        if self.session.preferences.borrow().is_none() {
            return Err(io::Error::other("preferences unavailable"));
        }
        self.cancel_completion();
        self.close_menu();
        let result = preferences_browser::browse(self, None);
        self.reconfigure_preferences();
        result
    }
    fn open_menu(&mut self, session_id: u64, frontend: &rcrs::editor::ResolvedMenu) {
        if self
            .menu_functions
            .as_ref()
            .is_some_and(|functions| functions.session_id == session_id)
        {
            return;
        }
        let definition = &frontend.definition;
        let functions = [
            &definition.update,
            &definition.matcher,
            &definition.annotate,
            &definition.render,
        ]
        .into_iter()
        .flatten()
        .filter_map(|name| {
            self.shell
                .pin_function(name.as_bytes())
                .map(|function| (name.clone(), function))
        })
        .collect();
        self.menu_functions = Some(MenuFunctions {
            session_id,
            functions,
        });
    }

    fn close_menu(&mut self) {
        self.menu_callback = None;
        self.menu_functions = None;
    }

    fn run_menu_foreground(&mut self, name: &str, snapshot: Value) -> io::Result<Option<Value>> {
        capture::run_foreground(self.shell, name, snapshot)
    }

    fn menu_cwd(&self) -> Value {
        self.context.cwd.to_str().map_or_else(
            || Value::Bytes(self.context.cwd.as_os_str().as_bytes().to_vec()),
            |cwd| Value::String(cwd.into()),
        )
    }

    fn menu_callback(
        &mut self,
        session_id: u64,
        name: &str,
        snapshot: Value,
    ) -> Option<Result<Value, String>> {
        if let Some(render) = &mut self.menu_callback
            && render.session_id == session_id
            && render.name == name
            && render.snapshot == snapshot
        {
            if let Some(capture) = &mut render.capture
                && let Some(result) = capture.poll_prompt()
            {
                render.capture = None;
                render.result = Some(result.map_err(|error| error.to_string()));
            }
            return render.result.clone();
        }
        self.menu_callback = None;
        match rcrs::data::encode("rcrs", &snapshot) {
            Ok(encoded) if encoded.len() <= 1024 * 1024 => (),
            _ => return Some(Err("candidate snapshot exceeds 1 MiB".into())),
        }
        let Some(function) = self
            .menu_functions
            .as_ref()
            .and_then(|functions| functions.functions.get(name))
        else {
            return Some(Err(format!("unknown menu function {name}")));
        };
        match Capture::start_menu(
            self.shell,
            function,
            name,
            &self.status_words,
            snapshot.clone(),
        ) {
            Ok(capture) => {
                self.menu_callback = Some(MenuCallback {
                    session_id,
                    name: name.into(),
                    snapshot,
                    capture: Some(capture),
                    result: None,
                });
                None
            }
            Err(error) => Some(Err(error.to_string())),
        }
    }

    fn menu_callback_pending(&self) -> bool {
        self.menu_callback
            .as_ref()
            .is_some_and(|render| render.capture.is_some())
    }

    fn cancel_menu_callback(&mut self) {
        self.menu_callback = None;
    }

    fn bindings(&self) -> Option<&RefCell<Bindings>> {
        Some(&self.session.keys.bindings)
    }

    fn editing_map(&mut self, map: BindingMap) {
        self.session.keys.active.set(Some(map));
        if map.is_base() {
            self.session.keys.base.set(Some(map));
        }
    }

    fn chord_timeout(&self) -> Duration {
        chord_timeout(self.shell)
    }

    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
        binding_action(self.shell, words)
    }

    fn navigate_directory(&mut self, older: bool) -> io::Result<bool> {
        if !self.shell.navigate_directory_trail(older) {
            return Ok(false);
        }
        self.refresh_directory()?;
        Ok(true)
    }

    fn run_binding(&mut self, words: &[OsString], map: BindingMap) -> io::Result<BindingRun> {
        self.editing_map(map);
        self.cancel_completion();
        self.captures.clear();
        self.results.clear();
        self.program = Evaluation::default();
        self.git = GitWorker::new();
        if self.semantic_prompt {
            self.terminal.command_start(&mut io::stderr().lock())?;
        }
        let previous_path = self.shell.variable(b"path");
        let start = Instant::now();
        let (result, actions) = self.session.keys.run(self.shell, words, map);
        self.session.previous_duration.set(Some(start.elapsed()));
        let status = match result {
            Ok(status) => {
                display_data_result(self.shell);
                status
            }
            Err(error) => {
                eprintln!("rcrs: {error}");
                self.shell.set_status(1);
                1
            }
        };
        if let Err(error) = self.session.keys.sync_legacy(self.shell) {
            eprintln!("rcrs: bindings: {error}");
        }
        let context = prompt_context(self.shell, status, self.session.previous_duration.get());
        let reset_overlays = actions.is_empty()
            || context.cwd != self.context.cwd
            || previous_path != self.shell.variable(b"path");
        self.context = context;
        self.status_words = self.shell.variable(b"status").unwrap_or_default();
        self.appearance = self.session.appearance(self.shell);
        let themes = self.session.themes.borrow();
        self.generation = themes.generation();
        if themes.active().needs_git() && !self.shell.exited() {
            self.git.start(GitRequest {
                cwd: self.context.cwd.clone(),
                theme_generation: self.generation,
                prompt_generation: 0,
            });
        }
        drop(themes);
        if self.semantic_prompt {
            let mut output = io::stderr().lock();
            self.terminal.command_end(&mut output, status)?;
            if !self.shell.exited() {
                self.terminal.prompt(&mut output, &self.context.cwd)?;
            }
        }
        Ok(BindingRun {
            actions,
            exited: self.shell.exited(),
            refresh: true,
            reset_overlays,
        })
    }

    fn edit_buffer(&mut self, source: &str, cursor: usize) -> io::Result<Option<String>> {
        buffer_editor::edit(self.shell, source, cursor).map(Some)
    }

    fn browse_help(&mut self) -> io::Result<()> {
        let pages = crate::help::browser_pages(self.shell, Some(&self.session.keys))
            .map_err(io::Error::other)?;
        self.open_help(&pages, rcrs::editor::HelpStart::Home)
    }

    fn prefix_hints(&self) -> bool {
        prefix_hints_enabled(self.shell)
    }

    fn help_at_cursor(&mut self, source: &str, cursor: usize) -> io::Result<()> {
        let options = self.analysis_options();
        let analysis =
            rcrs::analysis::analyze(source.as_bytes(), options, rcrs::analysis::Input::Draft);
        let result = analysis
            .help_at(source, cursor, "", &mut |_, _| None)
            .ok_or_else(|| io::Error::other("no command under the cursor"))?;
        let command = result.command.as_deref().unwrap_or_default();
        let subtopic = result
            .topic
            .as_ref()
            .and_then(|entry| entry.name.strip_prefix(command))
            .and_then(|tail| tail.strip_prefix(' '))
            .map(str::to_owned);
        let local = || {
            crate::help::cursor_page(self.shell, command, subtopic.as_deref(), &self.session.keys)
        };
        let mut page = match result.topic {
            Some(entry)
                if matches!(
                    entry.category,
                    rcrs::help_catalog::Category::Setting | rcrs::help_catalog::Category::Syntax
                ) || (entry.name != command && subtopic.is_none()) =>
            {
                Some(crate::help::catalog_page(
                    self.shell,
                    &self.session.keys,
                    entry,
                ))
            }
            Some(entry) => local().or_else(|| {
                Some(crate::help::catalog_page(
                    self.shell,
                    &self.session.keys,
                    entry,
                ))
            }),
            None => local(),
        };
        if let Some(resolution) = result
            .resolution
            .filter(|value| !value.definitions.is_empty())
        {
            let page = page.get_or_insert_with(|| rcrs::editor::HelpTopic {
                name: command.to_owned(),
                ..Default::default()
            });
            for definition in resolution.definitions.iter().rev() {
                let line = source[..definition.start]
                    .bytes()
                    .filter(|&byte| byte == b'\n')
                    .count()
                    + 1;
                page.details
                    .insert(0, format!("Function defined in draft on line {line}."));
            }
            if resolution.possibly_absent {
                page.details
                    .insert(0, "Function may be absent on some paths.".into());
            }
        }
        if let Some(topic) = page {
            let mut pages = crate::help::browser_pages(self.shell, Some(&self.session.keys))
                .map_err(io::Error::other)?;
            pages.insert(0, topic);
            return self.open_help(&pages, rcrs::editor::HelpStart::Page(0));
        }
        if self
            .shell
            .command_paths(command.as_bytes())
            .next()
            .is_none()
        {
            return Err(io::Error::other(format!("no documentation for {command}")));
        }
        let topic = std::path::Path::new(&command)
            .file_name()
            .filter(|name| !name.as_bytes().starts_with(b"-"))
            .ok_or_else(|| io::Error::other("invalid manual page name"))?;
        let man = self
            .shell
            .command_paths(b"man")
            .next()
            .ok_or_else(|| io::Error::other("man is unavailable"))?;
        self.shell
            .run_foreground_utility(&[man.into_os_string(), topic.to_owned()])
            .map(|_| ())
            .map_err(io::Error::other)
    }

    fn prompt_viewport(&mut self, viewport: (usize, usize)) {
        self.viewport = viewport;
    }

    fn redraw_primary(&mut self) -> Option<(String, String)> {
        if !self.shell.structured_data()
            || self
                .session
                .themes
                .borrow()
                .active()
                .prompt_function()
                .is_none()
        {
            return None;
        }
        Some((self.render(Slot::Primary), self.render(Slot::Right)))
    }
    fn semantic_prompt(&self) -> bool {
        self.semantic_prompt
    }

    fn check(&mut self, source: &str) -> Validation {
        match rcrs::analysis::draft_diagnostic(source.as_bytes(), self.analysis_options()) {
            None => Validation::Complete,
            Some(diagnostic) if diagnostic.code == "incomplete-syntax" => {
                Validation::Pending(diagnostic.message)
            }
            Some(diagnostic) if diagnostic.range.is_empty() => {
                Validation::Error(diagnostic.message)
            }
            Some(diagnostic) => Validation::Error(format!(
                "byte {}: {}",
                diagnostic.range.start + 1,
                diagnostic.message
            )),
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
        if self.history_active {
            self.session.update_history_status(self.history);
        }
        self.history
            .entries()
            .iter()
            .filter_map(|entry| String::from_utf8(entry.source.clone()).ok())
            .collect()
    }

    fn history_argument<'a>(&self, source: &'a str) -> Option<&'a str> {
        core::syntax::last_argument(source, self.shell.dialect(), self.shell.structured_data())
    }

    fn argument_pair(
        &self,
        source: &str,
        cursor: usize,
    ) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
        core::syntax::adjacent_arguments(
            source,
            cursor,
            self.shell.dialect(),
            self.shell.structured_data(),
        )
    }

    fn word_context(&self, source: &str, cursor: usize) -> Option<rcrs::completion::Context> {
        rcrs::completion::context_with_mode(
            source,
            cursor,
            self.shell.dialect(),
            self.shell.structured_data(),
        )
    }

    fn abbreviation(
        &self,
        source: &str,
        cursor: usize,
    ) -> Option<(std::ops::Range<usize>, String)> {
        let abbreviations = self.shell.variable(b"rcrs_abbreviations")?;
        let range = core::syntax::command_literal_at_end(
            source,
            cursor,
            self.shell.dialect(),
            self.shell.structured_data(),
        )?;
        let trigger = source.get(range.clone())?;
        let expansion = abbreviations
            .as_chunks::<2>()
            .0
            .iter()
            .rev()
            .find_map(|pair| (pair[0] == trigger).then(|| pair[1].to_str()).flatten())?;
        Some((range, expansion.to_owned()))
    }

    fn suggestion(&self, prefix: &str) -> Option<&str> {
        self.history.suggestion(prefix, Some(&self.context.cwd))
    }

    fn menu_frontend(&self, context: &str) -> rcrs::editor::ResolvedMenu {
        if self.shell.structured_data() {
            self.session.menus.borrow().resolve(context)
        } else {
            rcrs::editor::ResolvedMenu::default()
        }
    }

    fn complete_menu(&mut self, source: &str, cursor: usize) -> Option<CategorizedCompletion> {
        let builtins = crate::help::builtin_names(self.shell, true);
        let options = self.analysis_options();
        let mut functions: Vec<_> = self
            .shell
            .functions()
            .map(|name| OsStr::from_bytes(name).to_owned())
            .collect();
        let context = rcrs::analysis::completion_context(source, cursor, options);
        if context
            .as_ref()
            .is_some_and(|ctx| ctx.position == rcrs::completion::Position::Command)
        {
            let draft =
                rcrs::analysis::analyze(source.as_bytes(), options, rcrs::analysis::Input::Draft);
            functions.extend(
                draft
                    .symbols
                    .into_iter()
                    .filter(|symbol| symbol.kind == "function")
                    .map(|symbol| symbol.name.into()),
            );
        }
        let argument_choices =
            if self.shell.structured_data() && !functions.iter().any(|name| name == "config") {
                context
                    .as_ref()
                    .and_then(|ctx| self.preference_completions(ctx))
            } else {
                None
            };
        let environment = Environment {
            cwd: self.context.cwd.clone(),
            home: if self.shell.structured_data() {
                self.shell.home_path().ok().flatten().map(PathBuf::from)
            } else {
                self.context.home.clone()
            },
            path: self.shell.variable(b"path").unwrap_or_default(),
            functions,
            variables: self
                .shell
                .variables()
                .map(|name| OsStr::from_bytes(name).to_owned())
                .collect(),
            builtins,
            dialect: self.shell.dialect(),
            rc_compat: !self.shell.structured_data(),
            provider_timeout: None,
        };
        let registry = self.session.completions.borrow();
        if registry.needs_worker(source, cursor, &environment)
            && self
                .session
                .completion_worker
                .borrow_mut()
                .start(|| {
                    registry.complete_categorized_with_argument_choices(
                        source,
                        cursor,
                        &environment,
                        true,
                        argument_choices.as_deref(),
                    )
                })
                .is_ok()
        {
            return None;
        }
        registry.complete_categorized_with_argument_choices(
            source,
            cursor,
            &environment,
            false,
            argument_choices.as_deref(),
        )
    }

    fn poll_menu_results(&mut self) -> Option<Option<CategorizedCompletion>> {
        if let Some((capture, _)) = &mut self.picker_capture {
            let result = capture.poll_prompt()?;
            let (_, replace) = self.picker_capture.take().unwrap();
            return Some(
                result
                    .ok()
                    .and_then(|value| picker::provider_choices(value, replace))
                    .map(Into::into),
            );
        }
        self.session.completion_worker.borrow_mut().poll()
    }

    fn pick_directory(&mut self, path: &str) -> io::Result<()> {
        self.shell.change_directory(std::path::Path::new(path))?;
        self.refresh_directory()
    }

    fn picker_binding(&self, words: &[OsString]) -> Option<OsString> {
        let (shadow, provider) = match words {
            [head, action, provider] if head == "editor" && action == "pick-provider" => {
                (head, provider)
            }
            [head, name, action, provider]
                if head == "builtin" && name == "editor" && action == "pick-provider" =>
            {
                (head, provider)
            }
            _ => return None,
        };
        (!self.shell.functions().any(|name| name == shadow.as_bytes())).then(|| provider.clone())
    }

    fn start_picker(
        &mut self,
        kind: &PickerKind,
        source: &str,
        cursor: usize,
        query: &str,
    ) -> bool {
        let replace = if *kind == PickerKind::Directory {
            Some(cursor..cursor)
        } else {
            rcrs::completion::picker_replacement(
                source,
                cursor,
                self.shell.dialect(),
                self.shell.structured_data(),
            )
        };
        let Some(replace) = replace else {
            return false;
        };
        if let PickerKind::Provider(provider) = kind {
            let configured = self.shell.variable(b"rcrs_picker_provider");
            let name = provider.as_ref().or_else(|| {
                let [name] = configured.as_deref()? else {
                    return None;
                };
                Some(name)
            });
            let Some(name) = name else {
                return false;
            };
            if !self.shell.structured_data()
                || !self
                    .shell
                    .functions()
                    .any(|function| function == name.as_bytes())
            {
                return false;
            }
            let request = FunctionRequest {
                name: name.clone(),
                args: Vec::new(),
            };
            let context = picker::provider_context(source, cursor, &self.context.cwd, query);
            self.picker_capture = Capture::start_prompt(
                self.shell,
                &request,
                self.shell.status(),
                &self.status_words,
                context,
            )
            .ok()
            .map(|capture| (capture, replace));
            return self.picker_capture.is_some();
        }
        self.session
            .completion_worker
            .borrow_mut()
            .start(|| Some(picker::scan(&self.context.cwd, kind, replace, query).into()))
            .is_ok()
    }

    fn cancel_completion(&mut self) {
        self.picker_capture = None;
        self.session.completion_worker.borrow_mut().cancel();
    }

    fn notifications(&mut self) -> Vec<String> {
        let mut notices = self
            .shell
            .poll_jobs()
            .unwrap_or_else(|error| vec![format!("rcrs: jobs: {error}")]);
        if let Some(notice) = self.preference_notice.take() {
            notices.push(notice);
        }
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
            .map(|style| style.ansi_prefix(self.appearance.color, self.appearance.no_color))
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
                    .ansi_prefix(self.appearance.color, self.appearance.no_color);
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
        let theme = self.session.themes.borrow().active().clone();
        self.program.refresh(
            self.shell,
            &theme,
            PromptInput {
                context: &self.context,
                status_words: &self.status_words,
                appearance: self.appearance,
                viewport: self.viewport,
                preview: false,
            },
        );
        if continuation {
            let left = self.render(Slot::Continuation);
            self.appearance
                .prompt(self.program.result.as_ref(), left, String::new())
        } else {
            let left = self.render(Slot::Primary);
            let right = self.render(Slot::Right);
            self.appearance
                .prompt(self.program.result.as_ref(), left, right)
        }
    }
}

fn preview_theme(
    shell: &mut Shell,
    name: &str,
    theme: &Theme,
    generation: u64,
    duration: Option<Duration>,
    color: ColorCapability,
    no_color: bool,
) -> i32 {
    let mut context = prompt_context(shell, shell.status(), duration);
    context.mode = configured_editor_mode(shell);
    let viewport = terminal_viewport();
    let appearance = Appearance::new(shell, color, no_color);
    let status_words = shell.variable(b"status").unwrap_or_default();
    let input = || PromptInput {
        context: &context,
        status_words: &status_words,
        appearance,
        viewport,
        preview: true,
    };
    let mut program = Evaluation::default();
    program.refresh(shell, theme, input());
    while program.pending() {
        std::thread::sleep(Duration::from_millis(5));
        program.refresh(shell, theme, input());
    }
    let mut failed = false;
    if let Some(error) = &program.error {
        eprintln!("theme: {name}: {}", display_text(error.as_bytes()));
        failed = true;
    }

    let slots = [
        ("primary", Slot::Primary),
        ("continuation", Slot::Continuation),
        ("right", Slot::Right),
    ];
    let result = program.result.as_ref();
    let fallback_slots = slots
        .iter()
        .map(|&(_, slot)| slot)
        .filter(|&slot| !result.is_some_and(|value| value.overrides(slot)))
        .collect::<Vec<_>>();
    if fallback_slots
        .iter()
        .any(|&slot| theme.slot_needs_git(slot))
    {
        let mut worker = GitWorker::new();
        worker.start(GitRequest {
            cwd: context.cwd.clone(),
            theme_generation: generation,
            prompt_generation: 0,
        });
        context.git = loop {
            match worker.poll() {
                GitPoll::Ready(_, data) => break data,
                GitPoll::Idle => break None,
                GitPoll::Pending => std::thread::sleep(Duration::from_millis(5)),
            }
        };
    }
    let requests: HashSet<_> = fallback_slots
        .into_iter()
        .flat_map(|slot| theme.requests(slot, &context))
        .collect();
    let mut captures = HashMap::new();
    let mut results = HashMap::new();
    for request in requests {
        match Capture::start(shell, &request, context.status, &status_words) {
            Ok(capture) => {
                captures.insert(request, capture);
            }
            Err(error) => {
                eprintln!("theme: {:?}: {error}", request.name);
                failed = true;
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
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    let fallback = |slot| ansi(&theme.render(slot, &context, &results), color, no_color);
    if result.is_some() {
        let prompt = appearance.prompt(result, fallback(Slot::Primary), fallback(Slot::Right));
        println!("primary: {}", render_prompt(&prompt, viewport.0).join("\n"));
        println!(
            "continuation: {}",
            appearance
                .slot(result, Slot::Continuation)
                .unwrap_or_else(|| fallback(Slot::Continuation))
        );
    } else {
        for (label, slot) in slots {
            println!("{label}: {}", fallback(slot));
        }
    }
    i32::from(failed)
}

fn configured_editor_mode(shell: &Shell) -> Option<EditorMode> {
    shell
        .variable(b"rcrs_keymap")
        .is_some_and(|keymap| keymap == ["vi"])
        .then_some(EditorMode::Insert)
}

fn prompt_words(shell: &Shell) -> Vec<OsString> {
    shell
        .variable(b"prompt")
        .unwrap_or_else(|| match shell.dialect() {
            Dialect::Plan9Port => vec!["% ".into(), " ".into()],
            Dialect::Rakitzis => vec!["; ".into(), OsString::new()],
        })
}

fn history_capacity(shell: &Shell) -> usize {
    shell
        .variable(b"RCRS_HISTORY_SIZE")
        .and_then(|words| match words.as_slice() {
            [value] => value.to_str()?.parse().ok(),
            _ => None,
        })
        .unwrap_or(rcrs::history::DEFAULT_CAPACITY)
}

fn history_persistence(shell: &Shell) -> bool {
    HistoryConfig::journal_path().is_some()
        && !shell
            .variable(b"RCRS_HISTORY_PERSIST")
            .is_some_and(|value| value == ["0"])
}

fn prompt_context(shell: &Shell, status: i32, duration: Option<Duration>) -> PromptContext {
    let prompt = prompt_words(shell);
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
