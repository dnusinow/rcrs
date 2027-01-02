//! Stateful line editing and terminal rendering for an interactive session.
mod actions;
mod bindings;
mod help_browser;
mod hooks;
mod input;
mod interactive_menu;
mod menu;
mod picker;
mod preferences;
pub use interactive_menu::{
    CardField, CardItem, CardStepperHooks, RecordPickResult, RecordPickerConfig, RecordPickerHooks,
    StepKeyKind, StepKeySpec, StepOutcome, StepRecord, pick_records, step_cards,
};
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
pub use hooks::{
    BindingHooks, CompletionHooks, EditingHooks, Hooks, MenuHooks, PromptHooks, SessionHooks,
};
pub use input::WatchEvent;
pub use picker::PickerKind;
pub use preferences::{
    PreferenceControl, PreferenceEdit, PreferencePreview, PreferenceRow, PreferenceTextKind,
    PreferenceWordKind, PreferencesHooks, browse_preferences,
};
pub use prompt::{PromptLayout, PromptNode, render_prompt_nodes};
pub use render::render_prompt;
use state::{History, Search};
pub use state::{Inspection, State};
pub use theme_browser::{ThemePreview, browse_themes, browse_themes_with_bindings};

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::ops::Range;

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
