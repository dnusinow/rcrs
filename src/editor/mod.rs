//! Stateful line editing and terminal rendering for an interactive session.
mod actions;
mod bindings;
mod help_browser;
mod input;
mod menu;
mod picker;
mod preferences;
use menu::CompletionMenu;
pub use menu::{MenuDefinition, MenuRegistry, ResolvedMenu};
mod prompt;
mod read_loop;
mod render;
mod state;
mod theme_browser;

pub use bindings::{BindingMap, Bindings, DEFAULT_CHORD_TIMEOUT};
pub use help_browser::{
    BrowserHooks, HelpLink, HelpStart, HelpTopic, browse_help, browse_help_from, show_help_topic,
};
pub use picker::PickerKind;
pub use preferences::{PreferenceEdit, PreferenceRow, PreferencesHooks, browse_preferences};
pub use prompt::{PromptLayout, PromptNode, render_prompt_nodes};
pub use render::render_prompt;
pub use state::State;
use state::{History, Search};
pub use theme_browser::{ThemePreview, browse_themes, browse_themes_with_bindings};

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::ops::Range;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keymap {
    Emacs,
    Vi,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Mode {
    Emacs,
    ViInsert,
    ViNormal,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Prompt {
    pub left: String,
    pub right: String,
    pub layout: Option<PromptLayout>,
}

pub fn terminal_viewport() -> (usize, usize) {
    input::viewport(libc::STDIN_FILENO)
}

#[derive(Debug, Eq, PartialEq)]
pub enum Validation {
    Complete,
    Incomplete,
    Pending(String),
    Error(String),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Submitted(String),
    Interrupted,
    Rejected,
    Eof,
}

#[derive(Default)]
pub struct BindingRun {
    pub actions: Vec<EditorAction>,
    pub exited: bool,
    pub refresh: bool,
    pub reset_overlays: bool,
}

pub use crate::actions::{ACTIONS, EditorAction};

impl EditorAction {
    pub fn maps(self) -> &'static [BindingMap] {
        use BindingMap::*;
        const EDITOR: &[BindingMap] = &[Emacs, ViInsert, ViNormal, Completion, HistorySearch];
        match self {
            Self::BrowserNext
            | Self::BrowserPrevious
            | Self::BrowserFirst
            | Self::BrowserLast
            | Self::BrowserAccept
            | Self::BrowserSearch => &[ThemeBrowser, HelpBrowser, PreferencesBrowser],
            Self::PreferencesActions
            | Self::PreferencesAdd
            | Self::PreferencesPreview
            | Self::PreferencesNextPane
            | Self::PreferencesPreviousPane
            | Self::PreferencesToggle
            | Self::PreferencesHelp
            | Self::PreferencesClose => &[PreferencesBrowser],
            Self::CompletionNext
            | Self::CompletionPrevious
            | Self::CompletionAccept
            | Self::CompletionFilter => &[Completion],
            Self::HistoryAccept => &[HistorySearch],
            Self::SearchBackwardDelete => &[
                Completion,
                HistorySearch,
                ThemeBrowser,
                HelpBrowser,
                PreferencesBrowser,
            ],
            Self::Cancel | Self::Ignore => &BindingMap::ALL,
            _ => EDITOR,
        }
    }
}

pub use crate::completion::{CategorizedCompletion, Choice, Completion};

#[derive(Clone, Debug)]
pub struct Highlight {
    pub range: Range<usize>,
    pub style: String,
}

pub trait Hooks {
    fn refresh_preferences(&mut self) -> bool {
        false
    }

    fn open_menu(&mut self, _session_id: u64, _frontend: &ResolvedMenu) {}

    fn close_menu(&mut self) {
        self.cancel_menu_callback();
    }

    fn menu_cwd(&self) -> crate::data::Value {
        crate::data::Value::Null
    }

    fn menu_callback(
        &mut self,
        _session_id: u64,
        _name: &str,
        _snapshot: crate::data::Value,
    ) -> Option<Result<crate::data::Value, String>> {
        None
    }

    fn menu_callback_pending(&self) -> bool {
        false
    }

    fn cancel_menu_callback(&mut self) {}

    fn run_menu_foreground(
        &mut self,
        _name: &str,
        _snapshot: crate::data::Value,
    ) -> io::Result<Option<crate::data::Value>> {
        Err(io::Error::other("foreground menu functions unavailable"))
    }

    fn complete_menu(&mut self, source: &str, cursor: usize) -> Option<CategorizedCompletion> {
        self.complete(source, cursor).map(Into::into)
    }

    fn poll_menu_results(&mut self) -> Option<Option<CategorizedCompletion>> {
        self.poll_completion().map(|result| result.map(Into::into))
    }

    fn menu_frontend(&self, _context: &str) -> ResolvedMenu {
        ResolvedMenu::default()
    }

    fn prompt(&mut self, continuation: bool, mode: Mode) -> Prompt;

    fn check(&mut self, source: &str) -> Validation;

    fn prompt_open(&mut self, _continuation: bool) {}

    fn prompt_viewport(&mut self, _viewport: (usize, usize)) {}

    fn bindings(&self) -> Option<&RefCell<Bindings>> {
        None
    }

    fn editing_map(&mut self, _map: BindingMap) {}

    fn chord_timeout(&self) -> Duration {
        DEFAULT_CHORD_TIMEOUT
    }

    fn prefix_hints(&self) -> bool {
        true
    }

    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
        match words {
            [editor, action] if editor == "editor" => EditorAction::parse(action),
            _ => None,
        }
    }

    fn run_binding(&mut self, _words: &[OsString], _map: BindingMap) -> io::Result<BindingRun> {
        Ok(BindingRun::default())
    }

    fn edit_buffer(&mut self, _source: &str, _cursor: usize) -> io::Result<Option<String>> {
        Ok(None)
    }

    fn help_at_cursor(&mut self, _source: &str, _cursor: usize) -> io::Result<()> {
        Ok(())
    }

    fn browse_help(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn browse_preferences(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn active_keymap(&self) -> Option<Keymap> {
        None
    }

    /// Refresh the primary and right fallbacks while editing continuation lines.
    fn redraw_primary(&mut self) -> Option<(String, String)> {
        None
    }

    fn semantic_prompt(&self) -> bool {
        false
    }

    /// Return immediate candidates or start a request that can be polled while editing.
    fn complete(&mut self, _source: &str, _cursor: usize) -> Option<Completion> {
        None
    }

    /// Start a picker request. Its result arrives through `poll_completion`.
    fn start_picker(
        &mut self,
        _kind: &PickerKind,
        _source: &str,
        _cursor: usize,
        _query: &str,
    ) -> bool {
        false
    }

    fn pick_directory(&mut self, _path: &str) -> io::Result<()> {
        Ok(())
    }

    fn picker_binding(&self, _words: &[OsString]) -> Option<OsString> {
        None
    }

    /// A completed request may have no candidates. An outer `None` means no reply is ready.
    fn poll_completion(&mut self) -> Option<Option<Completion>> {
        None
    }

    /// Invalidate any pending request before acting on another key.
    fn cancel_completion(&mut self) {}

    fn navigate_directory(&mut self, _older: bool) -> io::Result<bool> {
        Ok(false)
    }

    fn history(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn history_argument<'a>(&self, source: &'a str) -> Option<&'a str> {
        crate::core::syntax::last_argument(source, crate::core::Dialect::Plan9Port, true)
    }

    fn argument_pair(&self, source: &str, cursor: usize) -> Option<(Range<usize>, Range<usize>)> {
        crate::core::syntax::adjacent_arguments(
            source,
            cursor,
            crate::core::Dialect::Plan9Port,
            true,
        )
    }

    fn word_context(&self, source: &str, cursor: usize) -> Option<crate::core::cursor::Context> {
        crate::core::cursor::context(source, cursor, crate::core::Dialect::Plan9Port)
    }

    fn abbreviation(&self, _source: &str, _cursor: usize) -> Option<(Range<usize>, String)> {
        None
    }

    fn suggestion(&self, _prefix: &str) -> Option<&str> {
        None
    }

    fn notifications(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn style(&mut self, _role: &str) -> Option<String> {
        None
    }

    fn highlight(&mut self, _source: &str) -> Vec<Highlight> {
        Vec::new()
    }
}

pub struct Editor {
    keymap: Keymap,
    kill_ring: VecDeque<String>,
    bindings: bindings::Bindings,
    stashed: Vec<(State, History)>,
}

impl Editor {
    pub fn new(keymap: Keymap) -> Self {
        Self {
            keymap,
            kill_ring: VecDeque::new(),
            bindings: bindings::Bindings::default(),
            stashed: Vec::new(),
        }
    }

    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
    }

    /// Replace custom bindings with an rc list of MODE KEY ACTION triples.
    /// An empty list restores the presets. Invalid lists preserve the current bindings.
    pub fn set_bindings(&mut self, words: &[OsString]) -> Result<(), String> {
        self.bindings = bindings::Bindings::parse(words)?;
        Ok(())
    }

    pub fn read(&mut self, hooks: &mut impl Hooks) -> io::Result<Outcome> {
        self.read_with_menu(hooks, None)
    }

    /// Run the normal programmable picker against setting IDs, without submitting a shell command.
    pub fn choose_preference(
        &mut self,
        hooks: &mut impl Hooks,
        choices: Vec<Choice>,
        query: &str,
    ) -> io::Result<Option<String>> {
        self.choose_preference_from(hooks, PickerKind::Preferences, choices, query)
    }

    /// Select a candidate from a finite preference value list without applying the value.
    pub fn choose_preference_value(
        &mut self,
        hooks: &mut impl Hooks,
        context: &str,
        choices: Vec<Choice>,
        query: &str,
    ) -> io::Result<Option<String>> {
        self.choose_preference_from(
            hooks,
            PickerKind::PreferenceValue(context.into()),
            choices,
            query,
        )
    }

    /// Exercise a resolved frontend against fixed candidates in a disposable
    /// editor. Acceptance reports the sample rather than inserting it.
    pub fn preview_menu(
        &mut self,
        hooks: &mut impl Hooks,
        context: &str,
        frontend: ResolvedMenu,
    ) -> io::Result<Option<String>> {
        let sample = menu::preview::sample(context);
        let mut menu = CompletionMenu::picker(PickerKind::MenuPreview {
            context: context.into(),
            draft: sample.draft.into(),
            multiple: sample.multiple,
        });
        menu.query =
            (context == "picker" || context.starts_with("picker.") || frontend.definition.query)
                .then(String::new);
        menu.frontend = Some(frontend);
        menu.receive_choices(Some(Completion {
            replace: sample.draft.len()..sample.draft.len(),
            choices: sample.choices,
            common: None,
        }));
        let outcome = self.read_with_menu(hooks, Some(menu));
        hooks.close_menu();
        match outcome? {
            Outcome::Submitted(sample) => Ok(Some(sample)),
            _ => Ok(None),
        }
    }

    fn choose_preference_from(
        &mut self,
        hooks: &mut impl Hooks,
        kind: PickerKind,
        choices: Vec<Choice>,
        query: &str,
    ) -> io::Result<Option<String>> {
        let mut menu = CompletionMenu::picker(kind);
        menu.receive_choices(Some(Completion {
            replace: 0..0,
            choices,
            common: None,
        }));
        menu.query = Some(query.into());
        menu.update_matches();
        match self.read_with_menu(hooks, Some(menu))? {
            Outcome::Submitted(id) => Ok(Some(id)),
            _ => Ok(None),
        }
    }

    fn read_with_menu(
        &mut self,
        hooks: &mut impl Hooks,
        initial_menu: Option<CompletionMenu>,
    ) -> io::Result<Outcome> {
        read_loop::ReadSession::new(self, hooks, initial_menu)?.run()
    }
}
