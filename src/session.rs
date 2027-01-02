mod buffer_editor;
mod bundled_ai;
mod capture;
pub(crate) mod commands;
mod completion_host;
mod completion_worker;
mod help_host;
mod history_fzf;
mod interactive_menu;
mod keymap;
mod menu_host;
mod picker;
mod preferences;
mod preferences_browser;
mod prompt_host;
mod prompt_program;
mod starship;
mod terminal_integration;
mod terminal_policy;
mod theme_browser;
mod watch;

use self::capture::Capture;
use self::completion_host::CompletionHost;
use self::completion_worker::CompletionWorker;
use self::keymap::{BrowserAdapter, binding_action, chord_timeout};
use self::menu_host::MenuHost;
use self::preferences::{PreferenceEffects, PreferenceError, Preferences};
use self::prompt_host::PromptHost;
use self::prompt_program::{Appearance, Evaluation, Input as PromptInput};
use self::terminal_integration::{OscSupport, TerminalIntegration};
use self::terminal_policy::{ResolvedColors, TerminalCapabilities};
pub(crate) use keymap::{KeymapConfig, chord_timeout as editor_chord_timeout};
use rcrs::completion::Registry;
use rcrs::core::{self, Argument, Dialect, Shell};
use rcrs::data::Value;
use rcrs::editor::{
    BindingHooks, BindingMap, BindingRun, Bindings, CategorizedCompletion, CompletionHooks,
    EditingHooks, Editor, EditorAction, Highlight, Keymap, MenuHooks, Mode, Outcome, PickerKind,
    Prompt, PromptHooks, SessionHooks, State, Validation, WatchEvent, terminal_viewport,
};
use rcrs::history::{History, HistoryConfig};
use rcrs::themes::{EditorMode, PromptContext, Slot, ThemeManager, ansi, git_branch};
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
        let capabilities = TerminalCapabilities::detect(terminal);
        let menus = Rc::new(RefCell::new(rcrs::editor::MenuRegistry::default()));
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
        let keys = Rc::new(KeymapConfig::default());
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
        commands::install_session(&session, shell, terminal);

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

    fn osc_support(&self) -> OscSupport {
        let preferences = self.preferences.borrow();
        self.capabilities.integration(
            preferences
                .as_ref()
                .map_or("auto", Preferences::integration_policy),
        )
    }

    pub fn load_bundled_ai(&self, shell: &mut Shell) {
        bundled_ai::load(shell);
    }

    pub fn startup(&self, shell: &mut Shell) {
        let path = crate::config::path();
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

    fn refresh_preferences(
        &self,
        shell: &mut Shell,
        force: bool,
    ) -> Result<PreferenceEffects, PreferenceError> {
        if let Some(prefs) = self.preferences.borrow_mut().as_mut() {
            prefs.refresh(
                shell,
                &mut self.themes.borrow_mut(),
                &mut self.completions.borrow_mut(),
                force,
            )
        } else {
            Ok(PreferenceEffects::NONE)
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
        let terminal = TerminalIntegration::new(OscSupport::default());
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
            let support = self.osc_support();
            let terminal = TerminalIntegration::new(support);
            let semantic_prompt = support.semantic_prompt && io::stderr().is_terminal();
            let outcome = {
                let mut hooks =
                    EditSession::new(self, shell, &mut history, &terminal, status, status_words);
                if support.any() && io::stderr().is_terminal() {
                    terminal.prompt(&mut io::stderr().lock(), &hooks.context.cwd)?;
                }
                hooks.semantic_prompt = semantic_prompt;
                let outcome = editor.read(&mut hooks)?;
                status = hooks.context.status;
                outcome
            };
            shell.clear_interactive_interrupt();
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
            let count = match read_line_interruptible(&mut input, &mut line) {
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if rcrs::jobs::take_interactive_interrupt() {
                        source.clear();
                        let _ = io::stderr().write_all(b"\n");
                        let _ = io::stderr().flush();
                        continue;
                    }
                    if rcrs::jobs::has_pending_traps() {
                        if let Err(error) = shell.dispatch_pending_traps() {
                            eprintln!("rcrs: {error}");
                        }
                        if shell.exited() {
                            return Ok(shell.status());
                        }
                        if source.is_empty() {
                            continue;
                        }
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            if count == 0 {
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
        shell.clear_interactive_interrupt();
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

fn read_line_interruptible(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<usize> {
    let mut total = 0;
    loop {
        let available = match input.fill_buf() {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if rcrs::jobs::peek_interactive_interrupt() || rcrs::jobs::has_pending_traps() {
                    return Err(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            line.extend_from_slice(&available[..=pos]);
            let consumed = pos + 1;
            input.consume(consumed);
            return Ok(total + consumed);
        }
        line.extend_from_slice(available);
        let consumed = available.len();
        input.consume(consumed);
        total += consumed;
    }
}

fn display_data_result(shell: &mut Shell) {
    if let Some((value, display)) = shell.take_data_result_with_display()
        && shell.status() == 0
    {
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

struct EditSession<'a> {
    session: &'a Session,
    shell: &'a mut Shell,
    history: &'a mut History,
    history_active: bool,
    terminal: &'a TerminalIntegration,
    context: PromptContext,
    semantic_prompt: bool,
    status_words: Vec<OsString>,
    prompt_host: PromptHost,
    completion_host: CompletionHost,
    menu_host: MenuHost,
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
        Self {
            session,
            shell,
            history,
            history_active: true,
            terminal,
            context,
            semantic_prompt: false,
            status_words,
            prompt_host: PromptHost::default(),
            completion_host: CompletionHost::default(),
            menu_host: MenuHost::default(),
            appearance,
            viewport: (80, 24),
            preference_notice: None,
        }
    }

    fn refresh_directory(&mut self) -> io::Result<()> {
        self.prompt_host.reset();
        self.context = prompt_context(
            self.shell,
            self.context.status,
            self.session.previous_duration.get(),
        );
        self.terminal
            .report_directory(&mut io::stderr().lock(), &self.context.cwd)
    }

    fn reconfigure_preferences(&mut self, effects: PreferenceEffects) {
        if effects.prompt || effects.environment {
            let prompt = prompt_words(self.shell);
            self.context.primary = prompt.first().cloned().unwrap_or_default();
            self.context.continuation = prompt.get(1).cloned().unwrap_or_default();
            self.context.home = self
                .shell
                .variable(b"home")
                .and_then(|words| words.into_iter().next())
                .map(PathBuf::from);
            self.appearance = self.session.appearance(self.shell);
            self.prompt_host.reset();
            self.context.git = git_branch(&self.context.cwd);
        }
        if effects.history
            && self.history_active
            && let Err(error) = self.session.configure_history(self.shell, self.history)
        {
            self.preference_notice = Some(format!("history: {error}"));
        }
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

impl SessionHooks for EditSession<'_> {
    fn refresh_preferences(&mut self) -> bool {
        match self.session.refresh_preferences(self.shell, false) {
            Ok(effects) => {
                if effects.any() {
                    self.reconfigure_preferences(effects);
                }
                effects.resets_editor_overlays()
            }
            Err(error) => {
                self.preference_notice = Some(format!("config: {}", error.message));
                if error.effects.any() {
                    self.reconfigure_preferences(error.effects);
                }
                error.effects.resets_editor_overlays()
            }
        }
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

    fn history_fzf(&mut self, query: &str) -> io::Result<Option<String>> {
        let entries = self.history();
        history_fzf::choose(self.shell, entries, query)
    }

    fn edit_buffer(&mut self, source: &str, cursor: usize) -> io::Result<Option<String>> {
        buffer_editor::edit(self.shell, source, cursor).map(Some)
    }

    fn inspect_through_cursor(&mut self, state: &mut State) -> io::Result<()> {
        match self.session.keys.inspect_draft(self.shell, state) {
            Ok(inspection) => {
                keymap::print_inspection_preview(&inspection);
                Ok(())
            }
            Err(error) => Err(io::Error::other(error)),
        }
    }

    fn help_at_cursor(&mut self, source: &str, cursor: usize) -> io::Result<()> {
        help_host::help_at_cursor(self.shell, &self.session.keys, source, cursor)
    }

    fn browse_help(&mut self) -> io::Result<()> {
        let pages = crate::help::browser_pages(self.shell, Some(&self.session.keys))
            .map_err(io::Error::other)?;
        self.open_help(&pages, rcrs::editor::HelpStart::Home)
    }

    fn browse_preferences(&mut self) -> io::Result<()> {
        if self.session.preferences.borrow().is_none() {
            return Err(io::Error::other("preferences unavailable"));
        }
        self.cancel_completion();
        self.close_menu();
        preferences_browser::browse(self, None)
    }

    fn navigate_directory(&mut self, older: bool) -> io::Result<bool> {
        if !self.shell.navigate_directory_trail(older) {
            return Ok(false);
        }
        self.refresh_directory()?;
        Ok(true)
    }

    fn watch_fds(&self) -> Vec<std::os::fd::RawFd> {
        self.session.keys.watches.borrow().fds()
    }

    fn handle_watch_events(&mut self, state: &mut State, events: &[WatchEvent]) -> bool {
        let mut redraw = false;
        for event in events {
            let command = if event.eof {
                self.session
                    .keys
                    .watches
                    .borrow_mut()
                    .take_callback_for(event.fd)
            } else {
                self.session.keys.watches.borrow().callback_for(event.fd)
            };
            let Some(mut words) = command else {
                continue;
            };
            words.push(OsString::from(event.fd.to_string()));
            words.push(OsString::from(if event.eof { "eof" } else { "readable" }));
            let status = self.shell.status();
            let status_words = self.shell.variable(b"status").unwrap_or_default();
            let _ = self.session.keys.run_in_draft(self.shell, state, &words);
            let _ = self.shell.take_data_result();
            self.shell.restore_status(status, status_words);
            if self.session.keys.watches.borrow_mut().take_redraw_request() {
                redraw = true;
            }
        }
        if redraw {
            self.refresh_prompt_in_place();
        }
        redraw
    }

    fn handle_job_notices(&mut self, state: &mut State, notices: &[String]) -> bool {
        let Some(base_words) = self.session.keys.watches.borrow().job_callback() else {
            return false;
        };
        let mut redraw = false;
        for notice in notices {
            if !notice.starts_with('[') {
                continue;
            }
            let mut words = base_words.clone();
            words.push(OsString::from(notice));
            let status = self.shell.status();
            let status_words = self.shell.variable(b"status").unwrap_or_default();
            let _ = self.session.keys.run_in_draft(self.shell, state, &words);
            let _ = self.shell.take_data_result();
            self.shell.restore_status(status, status_words);
            if self.session.keys.watches.borrow_mut().take_redraw_request() {
                redraw = true;
            }
        }
        if redraw {
            self.refresh_prompt_in_place();
        }
        redraw
    }

    fn take_redraw_request(&mut self) -> bool {
        if self.session.keys.watches.borrow_mut().take_redraw_request() {
            self.refresh_prompt_in_place();
            true
        } else {
            false
        }
    }
}

impl EditSession<'_> {
    fn refresh_prompt_in_place(&mut self) {
        self.prompt_host.reset();
        self.context = prompt_context(
            self.shell,
            self.context.status,
            self.session.previous_duration.get(),
        );
        self.appearance = self.session.appearance(self.shell);
    }
}

impl MenuHooks for EditSession<'_> {
    fn menu_frontend(&self, context: &str) -> rcrs::editor::ResolvedMenu {
        if self.shell.structured_data() {
            self.session.menus.borrow().resolve(context)
        } else {
            rcrs::editor::ResolvedMenu::default()
        }
    }

    fn open_menu(&mut self, session_id: u64, frontend: &rcrs::editor::ResolvedMenu) {
        self.menu_host.open(self.shell, session_id, frontend);
    }

    fn close_menu(&mut self) {
        self.menu_host.close();
    }

    fn menu_cwd(&self) -> Value {
        MenuHost::cwd_value(&self.context.cwd)
    }

    fn menu_callback(
        &mut self,
        session_id: u64,
        name: &str,
        snapshot: Value,
    ) -> Option<Result<Value, String>> {
        self.menu_host
            .callback(self.shell, &self.status_words, session_id, name, snapshot)
    }

    fn menu_callback_pending(&self) -> bool {
        self.menu_host.is_pending()
    }

    fn cancel_menu_callback(&mut self) {
        self.menu_host.cancel();
    }

    fn run_menu_foreground(&mut self, name: &str, snapshot: Value) -> io::Result<Option<Value>> {
        MenuHost::run_foreground(self.shell, name, snapshot)
    }
}

impl BindingHooks for EditSession<'_> {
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

    fn prefix_hints(&self) -> bool {
        prefix_hints_enabled(self.shell)
    }

    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
        binding_action(self.shell, words)
    }

    fn run_binding(
        &mut self,
        state: Option<&mut State>,
        words: &[OsString],
        map: BindingMap,
    ) -> io::Result<BindingRun> {
        self.editing_map(map);
        self.cancel_completion();
        self.prompt_host.reset();
        if self.semantic_prompt {
            self.terminal.command_start(&mut io::stderr().lock())?;
        }
        let previous_path = self.shell.variable(b"path");
        let start = Instant::now();
        let (result, actions) = self.session.keys.run(self.shell, state, words, map);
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
        let mut output = io::stderr().lock();
        self.terminal.command_end(&mut output, status)?;
        if !self.shell.exited() {
            self.terminal.prompt(&mut output, &self.context.cwd)?;
        }
        drop(output);
        Ok(BindingRun {
            actions,
            exited: self.shell.exited(),
            refresh: true,
            reset_overlays,
        })
    }
}

impl EditingHooks for EditSession<'_> {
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

    fn format_draft(&self, source: &str) -> Option<core::source_format::Formatted> {
        core::source_format::format_source(
            source.as_bytes(),
            self.shell.dialect(),
            self.shell.structured_data(),
        )
        .ok()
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

    fn path_component_edit(
        &self,
        source: &str,
        cursor: usize,
    ) -> Option<(std::ops::Range<usize>, String)> {
        core::cursor::path_component_edit(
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
}

impl CompletionHooks for EditSession<'_> {
    fn complete_menu(&mut self, source: &str, cursor: usize) -> Option<CategorizedCompletion> {
        self.completion_host
            .complete_menu(self.session, self.shell, &self.context, source, cursor)
    }

    fn poll_menu_results(&mut self) -> Option<Option<CategorizedCompletion>> {
        self.completion_host
            .poll(&mut self.session.completion_worker.borrow_mut())
    }

    fn cancel_completion(&mut self) {
        self.completion_host
            .cancel(&mut self.session.completion_worker.borrow_mut());
    }

    fn start_picker(
        &mut self,
        kind: &PickerKind,
        source: &str,
        cursor: usize,
        query: &str,
    ) -> bool {
        self.completion_host.start_picker(
            self.session,
            self.shell,
            &self.context,
            &self.status_words,
            kind,
            source,
            cursor,
            query,
        )
    }

    fn pick_directory(&mut self, path: &str) -> io::Result<()> {
        self.shell.change_directory(std::path::Path::new(path))?;
        self.refresh_directory()
    }

    fn picker_binding(&self, words: &[OsString]) -> Option<OsString> {
        CompletionHost::picker_binding(self.shell, words)
    }
}

impl PromptHooks for EditSession<'_> {
    fn prompt(&mut self, continuation: bool, mode: Mode) -> Prompt {
        self.context.mode = match mode {
            Mode::Emacs => None,
            Mode::ViInsert => Some(EditorMode::Insert),
            Mode::ViNormal => Some(EditorMode::Normal),
        };
        let theme = self.session.themes.borrow().active().clone();
        self.prompt_host.prompt(
            self.shell,
            &theme,
            continuation,
            &self.context,
            &self.status_words,
            self.appearance,
            self.viewport,
        )
    }

    fn prompt_open(&mut self, _continuation: bool) {
        self.prompt_host.clear_captures();
    }

    fn prompt_viewport(&mut self, viewport: (usize, usize)) {
        self.viewport = viewport;
    }

    fn redraw_primary(&mut self) -> Option<(String, String)> {
        let theme = self.session.themes.borrow().active().clone();
        self.prompt_host.redraw_primary(
            self.shell,
            &theme,
            &self.context,
            &self.status_words,
            self.appearance,
        )
    }

    fn semantic_prompt(&self) -> bool {
        self.semantic_prompt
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
    let cwd = env::current_dir().unwrap_or_default();
    PromptContext {
        git: git_branch(&cwd),
        cwd,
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
