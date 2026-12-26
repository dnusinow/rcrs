//! Session-owned preferences. The shell, theme and completion registries retain
//! their effective values; this controller records provenance and resolves changes.
mod cli;
mod schema;
#[cfg(test)]
mod tests;

use self::schema::{
    ABBREVIATION_PREFIX, ABBREVIATIONS, BINDING_PREFIX, ENVIRONMENT_PREFIX, Kind, ROUTE_PREFIX,
    SETTINGS, Setting, binding_words, inherit, is_inherit, launch_rows, remove, setting, string,
    text, validate_profile, value_words, words_value,
};
pub(super) use self::schema::{
    argument_choices, preference_groups, preference_ids, writable_preference_ids,
};
use super::keymap::KeymapConfig;
use super::terminal_policy::TerminalCapabilities;
use crate::config::{PreferenceChange, Profile, parse_profile, save_preferences_checked};
use rcrs::completion::Registry;
use rcrs::core::{Argument, Shell};
use rcrs::data::Value;
use rcrs::editor::{BindingMap, Bindings, MenuRegistry, PreferenceEdit, PreferenceRow};
use rcrs::themes::ThemeManager;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::ops::{BitOr, BitOrAssign};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

const CHECK_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct PreferenceEffects {
    pub(super) prompt: bool,
    pub(super) keymap: bool,
    pub(super) bindings: bool,
    pub(super) completion: bool,
    pub(super) menus: bool,
    pub(super) environment: bool,
    pub(super) history: bool,
    pub(super) editor: bool,
}

impl PreferenceEffects {
    pub(super) const NONE: Self = Self {
        prompt: false,
        keymap: false,
        bindings: false,
        completion: false,
        menus: false,
        environment: false,
        history: false,
        editor: false,
    };

    pub(super) fn any(self) -> bool {
        self != Self::NONE
    }

    /// Domains whose changes invalidate active completion/menu/binding/keymap overlays.
    pub(super) fn resets_editor_overlays(self) -> bool {
        self.completion || self.keymap || self.menus || self.bindings || self.environment
    }
}

impl BitOr for PreferenceEffects {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self {
            prompt: self.prompt || rhs.prompt,
            keymap: self.keymap || rhs.keymap,
            bindings: self.bindings || rhs.bindings,
            completion: self.completion || rhs.completion,
            menus: self.menus || rhs.menus,
            environment: self.environment || rhs.environment,
            history: self.history || rhs.history,
            editor: self.editor || rhs.editor,
        }
    }
}

impl BitOrAssign for PreferenceEffects {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = *self | rhs;
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PreferenceError {
    pub(super) message: String,
    pub(super) effects: PreferenceEffects,
}

impl fmt::Display for PreferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<PreferenceError> for String {
    fn from(error: PreferenceError) -> Self {
        error.message
    }
}

#[derive(Clone)]
struct Baseline {
    effective: Value,
    resolved: Option<Value>,
    binding: Option<Vec<Argument>>,
    path_export: Option<Vec<Argument>>,
    default: bool,
}

impl Baseline {
    fn displayed(&self) -> &Value {
        self.resolved.as_ref().unwrap_or(&self.effective)
    }

    fn restore(
        &self,
        setting: &Setting<'_>,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        menus: &mut MenuRegistry,
        bindings: &Bindings,
    ) {
        if setting.variable == Some(b"path") {
            shell.restore_path_arguments(self.binding.clone(), self.path_export.clone());
        } else if let Some(name) = setting.variable {
            shell.set_variable_arguments(name, self.binding.clone());
        } else if setting.read(shell, themes, completions, menus, bindings) != self.effective {
            setting.apply(&self.effective, shell, themes, completions, menus);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Startup,
    Saved,
    Local,
}

#[derive(Clone)]
struct State {
    startup: Baseline,
    saved: Option<Value>,
    local: Option<Value>,
    last: Value,
    applied: Source,
}

impl State {
    fn apply_resolved(
        &mut self,
        setting: &Setting<'_>,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        menus: &mut MenuRegistry,
        bindings: &Bindings,
    ) -> bool {
        let (source, value) = self.desired(setting, shell, themes, menus);
        if source == self.applied
            && self.last == *value
            && !matches!(setting.kind, Kind::Binding(_, _))
        {
            return false;
        }
        let before = self.last.clone();
        if setting.session_policy() {
            self.last = value.clone();
        } else if matches!(setting.kind, Kind::Binding(_, _)) {
            self.last = setting.read(shell, themes, completions, menus, bindings);
        } else if source != self.applied || self.last != *value {
            match source {
                Source::Startup => {
                    self.startup
                        .restore(setting, shell, themes, completions, menus, bindings)
                }
                Source::Saved | Source::Local => {
                    setting.apply(value, shell, themes, completions, menus)
                }
            }
            self.last = setting.read(shell, themes, completions, menus, bindings);
        }
        self.applied = source;
        before != self.last
    }

    fn desired<'a>(
        &'a self,
        setting: &Setting<'_>,
        shell: &Shell,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> (Source, &'a Value) {
        if let Some(value) = &self.local {
            (Source::Local, value)
        } else if let Some(value) = &self.saved
            && setting.pending(value, shell, themes, menus).is_none()
        {
            (Source::Saved, value)
        } else {
            (Source::Startup, &self.startup.effective)
        }
    }

    fn source_name(
        &self,
        setting: &Setting<'_>,
        shell: &Shell,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> &'static str {
        match self.desired(setting, shell, themes, menus).0 {
            Source::Local => "local",
            Source::Saved => "saved",
            Source::Startup if self.startup.default => "default",
            Source::Startup => "startup",
        }
    }
}

pub(super) struct Preferences {
    path: Option<PathBuf>,
    states: BTreeMap<String, State>,
    menus: Rc<RefCell<MenuRegistry>>,
    keys: Rc<KeymapConfig>,
    launch: Vec<PreferenceRow>,
    startup_executable: Option<Vec<u8>>,
    executable_changed: bool,
    block: Option<(usize, usize)>,
    last_check: Option<Instant>,
    observed: Option<Result<Vec<u8>, String>>,
    invalid: Option<String>,
    history_error: Option<String>,
    retention_error: Option<String>,
    retry_history: bool,
    capabilities: TerminalCapabilities,
}

impl Preferences {
    pub(super) fn mark_initial_error(&mut self, error: String) {
        self.invalid = Some(error);
    }

    pub(super) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub(super) fn diagnostic(&self) -> Option<String> {
        self.invalid.clone().or_else(|| {
            self.executable_changed
                .then(|| "Executable rc has changed since startup".into())
        })
    }

    pub(super) fn history_retention(&self) -> usize {
        let Value::Number(value) = &self.states["history.retention"].last else {
            unreachable!("history retention type")
        };
        value.parse().expect("validated retention")
    }

    pub(super) fn history_capacity(&self) -> usize {
        let Value::Number(value) = &self.states["history.capacity"].last else {
            unreachable!("history capacity type")
        };
        value.parse().expect("validated capacity")
    }

    pub(super) fn history_persistence(&self) -> bool {
        self.states["history.persistence"].last == Value::Bool(true)
    }

    pub(super) fn set_terminal_capabilities(&mut self, capabilities: TerminalCapabilities) {
        self.capabilities = capabilities;
    }

    pub(super) fn color_policy(&self) -> &str {
        text(&self.states["appearance.color"].last).expect("validated color policy")
    }

    pub(super) fn integration_policy(&self) -> &str {
        text(&self.states["system.terminal-integration"].last)
            .expect("validated integration policy")
    }

    pub(super) fn set_history_error(&mut self, error: Option<String>) {
        self.history_error = error;
    }

    pub(super) fn set_retention_error(&mut self, error: Option<String>) {
        self.retention_error = error;
    }

    pub(super) fn take_history_retry(&mut self) -> bool {
        std::mem::take(&mut self.retry_history)
    }

    pub(super) fn valid_revision(&self) -> bool {
        self.invalid.is_none()
    }

    pub(super) fn check_at_command_boundary(&mut self) {
        self.last_check = None;
    }

    pub(super) fn initialize(
        path: Option<PathBuf>,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        profile: Option<Profile>,
        menus: Rc<RefCell<MenuRegistry>>,
        keys: Rc<KeymapConfig>,
    ) -> Self {
        let mut instance = Self {
            launch: launch_rows(path.as_deref(), shell),
            path,
            states: BTreeMap::new(),
            menus,
            keys,
            startup_executable: profile.as_ref().map(|p| p.executable.clone()),
            executable_changed: false,
            block: None,
            last_check: None,
            observed: None,
            invalid: None,
            history_error: None,
            retention_error: None,
            retry_history: false,
            capabilities: TerminalCapabilities::detect(false),
        };
        if let Err(error) = instance.keys.sync_legacy(shell) {
            eprintln!("config: {error}");
        }
        let ids = writable_preference_ids()
            .map(str::to_owned)
            .chain(
                instance
                    .menus
                    .borrow()
                    .route_contexts()
                    .map(|context| format!("{ROUTE_PREFIX}{context}")),
            )
            .chain(instance.live_collection_ids(shell))
            .chain(
                profile
                    .iter()
                    .flat_map(|profile| profile.values.keys())
                    .filter(|id| {
                        id.starts_with(ENVIRONMENT_PREFIX)
                            && setting(id).is_ok_and(|preference| preference.id == id.as_str())
                    })
                    .cloned(),
            )
            .collect::<BTreeSet<_>>();
        for id in ids {
            let setting = setting(&id).expect("registered preference");
            let value = setting.read(
                shell,
                themes,
                completions,
                &instance.menus.borrow(),
                &instance.keys.bindings.borrow(),
            );
            let binding = setting
                .variable
                .and_then(|name| shell.variable_arguments(name));
            let path_export = if setting.variable == Some(b"path") {
                shell.variable_arguments(b"PATH")
            } else {
                None
            };
            let default = match setting.variable {
                Some(_) => binding.is_none(),
                None if matches!(setting.kind, Kind::Route(_)) => is_inherit(&value),
                None if matches!(setting.kind, Kind::Binding(_, _)) => is_inherit(&value),
                None if matches!(setting.kind, Kind::Abbreviation(_)) => value == remove(),
                None if matches!(setting.kind, Kind::HistoryRetention) => {
                    env::var_os("RCRS_HISTORY_RETENTION").is_none()
                        && env::var_os("RCRS_HISTORY_SIZE").is_none()
                }
                None if setting.id == "history.capacity" => {
                    shell.variable(b"RCRS_HISTORY_SIZE").is_none()
                }
                None if setting.id == "history.persistence" => {
                    shell.variable(b"RCRS_HISTORY_PERSIST").is_none()
                }
                None if matches!(
                    setting.id,
                    "appearance.color" | "system.terminal-integration"
                ) =>
                {
                    true
                }
                None if setting.id == "appearance.theme" => value == string("workbench"),
                None if setting.id == "completion.trusted-directories" => {
                    value == Value::Vector(Vec::new())
                }
                None => value == string("strict"),
            };
            let resolved = if matches!(
                setting.kind,
                Kind::Binding(_, _)
                    | Kind::ExternalEditor
                    | Kind::WordList
                    | Kind::TrustedDirectories
            ) {
                Some(setting.effective(
                    shell,
                    themes,
                    completions,
                    &instance.menus.borrow(),
                    &instance.keys.bindings.borrow(),
                ))
            } else {
                None
            };
            instance.states.insert(
                id,
                State {
                    startup: Baseline {
                        effective: value.clone(),
                        resolved,
                        binding,
                        path_export,
                        default,
                    },
                    saved: None,
                    local: None,
                    last: value,
                    applied: Source::Startup,
                },
            );
        }
        if let Some(profile) = profile {
            match validate_profile(&profile)
                .and_then(|()| instance.accept(profile, shell, themes, completions))
            {
                Ok(_) => {}
                Err(error) => {
                    eprintln!("config: {error}");
                    instance.invalid = Some(error);
                }
            }
        }
        instance
    }

    pub(super) fn route_ids(&self) -> impl Iterator<Item = &str> {
        self.states
            .keys()
            .filter(|id| id.starts_with(ROUTE_PREFIX))
            .map(String::as_str)
    }

    pub(super) fn collection_ids(&self) -> impl Iterator<Item = &str> {
        self.states
            .keys()
            .filter(|id| {
                id.starts_with(BINDING_PREFIX)
                    || id.starts_with(ABBREVIATION_PREFIX)
                    || (id.starts_with(ENVIRONMENT_PREFIX)
                        && !SETTINGS.iter().any(|setting| setting.id == id.as_str()))
            })
            .map(String::as_str)
    }

    fn settings(&self) -> impl Iterator<Item = Setting<'_>> {
        SETTINGS.iter().copied().chain(
            self.route_ids()
                .chain(self.collection_ids())
                .map(|id| setting(id).expect("registered dynamic preference")),
        )
    }

    fn live_collection_ids(&self, shell: &Shell) -> Vec<String> {
        let bindings = self.keys.bindings.borrow();
        bindings
            .binding_keys()
            .into_iter()
            .map(|(map, keys)| format!("{BINDING_PREFIX}{}.{keys}", map.name()))
            .chain(shell.variable(ABBREVIATIONS).into_iter().flat_map(|words| {
                words
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .filter_map(|pair| {
                        pair[0]
                            .to_str()
                            .map(|trigger| format!("{ABBREVIATION_PREFIX}{trigger}"))
                    })
                    .filter(|id| setting(id).is_ok())
                    .collect::<Vec<_>>()
            }))
            .chain(shell.variables().filter_map(|name| {
                let name = std::str::from_utf8(name).ok()?;
                let id = format!("{ENVIRONMENT_PREFIX}{name}");
                if !self.states.contains_key(&id)
                    && setting(&id).is_ok_and(|preference| {
                        preference.id == id && preference.variable == Some(name.as_bytes())
                    })
                    && shell.variable(name.as_bytes()).is_some()
                {
                    Some(id)
                } else {
                    None
                }
            }))
            .collect()
    }

    /// Entries discovered after startup began without an explicit value.
    fn ensure_dynamic(states: &mut BTreeMap<String, State>, id: &str) {
        let value = if id.starts_with(ABBREVIATION_PREFIX) {
            remove()
        } else if id.starts_with(ROUTE_PREFIX)
            || id.starts_with(BINDING_PREFIX)
            || id.starts_with(ENVIRONMENT_PREFIX)
        {
            inherit()
        } else {
            return;
        };
        states.entry(id.into()).or_insert_with(|| State {
            startup: Baseline {
                effective: value.clone(),
                resolved: None,
                binding: None,
                path_export: None,
                default: true,
            },
            saved: None,
            local: None,
            last: value,
            applied: Source::Startup,
        });
    }

    pub(super) fn ensure_entry(
        &mut self,
        id: &str,
        shell: &mut Shell,
        themes: &ThemeManager,
        completions: &Registry,
    ) -> Result<(PreferenceRow, PreferenceEffects), String> {
        let canonical;
        let id = if let Some(rest) = id.strip_prefix(BINDING_PREFIX) {
            let (map, keys) = rest.split_once('.').ok_or("expected binding.MAP.KEYS")?;
            canonical = format!(
                "{BINDING_PREFIX}{}.{keys}",
                BindingMap::parse(OsStr::new(map))?.name(),
                keys = Bindings::canonical_keys(keys)?
            );
            &canonical
        } else {
            id
        };
        let preference = setting(id)?;
        let effects = self.observe_direct(shell, themes, completions);
        Self::ensure_dynamic(&mut self.states, preference.id);
        let row = self.row(
            &preference,
            shell,
            themes,
            completions,
            &self.menus.borrow(),
            &self.keys.bindings.borrow(),
        );
        Ok((row, effects))
    }

    fn observe_direct(
        &mut self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
    ) -> PreferenceEffects {
        let mut effects = PreferenceEffects::NONE;
        let before_bindings = self.keys.bindings.borrow().generation();
        if let Err(error) = self.keys.sync_legacy(shell) {
            eprintln!("config: {error}");
        }
        if self.keys.bindings.borrow().generation() != before_bindings {
            effects.bindings = true;
        }
        let dynamic_ids = self
            .menus
            .borrow()
            .route_contexts()
            .map(|context| format!("{ROUTE_PREFIX}{context}"))
            .chain(self.live_collection_ids(shell))
            .collect::<Vec<_>>();
        for id in &dynamic_ids {
            Self::ensure_dynamic(&mut self.states, id);
        }
        let menus = &*self.menus.borrow();
        let bindings = &*self.keys.bindings.borrow();
        for (id, state) in &mut self.states {
            let setting = setting(id).expect("registered preference");
            if setting.session_policy() {
                continue;
            }
            let value = setting.read(shell, themes, completions, menus, bindings);
            if value != state.last {
                state.last = value.clone();
                state.local = Some(value);
                state.applied = Source::Local;
                effects |= setting.effects();
            }
        }
        effects
    }

    fn apply_resolved(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
    ) -> PreferenceEffects {
        let menus = &mut *self.menus.borrow_mut();
        let bindings = &*self.keys.bindings.borrow();
        let mut effects = PreferenceEffects::NONE;
        // Availability of an external editor depends on the resolved path.
        let path = "environment.path";
        let path_setting = setting(path).expect("registered search path");
        if self
            .states
            .get_mut(path)
            .expect("registered search path")
            .apply_resolved(&path_setting, shell, themes, completions, menus, bindings)
        {
            effects |= path_setting.effects();
        }
        for (id, state) in &mut self.states {
            if id != path {
                let preference = setting(id).expect("registered preference");
                if state.apply_resolved(&preference, shell, themes, completions, menus, bindings) {
                    effects |= preference.effects();
                }
            }
        }
        effects
    }

    /// Validate all changes against one registry clone. Remove superseded
    /// entries first so a valid batch may replace a prefix with another binding.
    fn plan_bindings(&self, states: &BTreeMap<String, State>) -> Result<Option<Bindings>, String> {
        let bindings = self.keys.bindings.borrow();
        let mut changes = Vec::new();
        for (id, state) in states {
            let preference = setting(id).expect("registered preference");
            let Kind::Binding(map, keys) = preference.kind else {
                continue;
            };
            let value = state
                .local
                .as_ref()
                .or(state.saved.as_ref())
                .unwrap_or(&state.startup.effective);
            let current = bindings.explicit_binding(map, keys)?;
            let desired = binding_words(value)?;
            if current != desired {
                changes.push((map, keys, desired));
            }
        }
        if changes.is_empty() {
            return Ok(None);
        }
        let mut staged = bindings.clone();
        for (map, keys, _) in &changes {
            staged.set_explicit_binding(*map, keys, None)?;
        }
        for (map, keys, desired) in &changes {
            if let Some((command, chord)) = desired {
                staged.set_explicit_binding(*map, keys, Some((command, *chord)))?;
            }
        }
        Ok(Some(staged))
    }

    fn profile_states(&self, profile: &Profile) -> BTreeMap<String, State> {
        let mut states = self.states.clone();
        for id in profile.values.keys() {
            Self::ensure_dynamic(&mut states, id);
        }
        for (id, state) in &mut states {
            state.saved = profile.values.get(id).cloned();
        }
        states
    }

    fn accept(
        &mut self,
        profile: Profile,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
    ) -> Result<PreferenceEffects, String> {
        let states = self.profile_states(&profile);
        self.install(states, Some(&profile), shell, themes, completions)
    }

    fn install(
        &mut self,
        states: BTreeMap<String, State>,
        profile: Option<&Profile>,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
    ) -> Result<PreferenceEffects, String> {
        let mut effects = PreferenceEffects::NONE;
        if let Some(bindings) = self.plan_bindings(&states)? {
            *self.keys.bindings.borrow_mut() = bindings;
            effects.bindings = true;
        }
        self.states = states;
        if let Some(profile) = profile {
            self.block = profile.block;
            self.executable_changed = self.startup_executable.as_ref().is_some_and(|startup| {
                startup.trim_ascii_end() != profile.executable.trim_ascii_end()
            });
            self.invalid = None;
        }
        effects |= self.apply_resolved(shell, themes, completions);
        Ok(effects)
    }

    fn read_source(path: &Path) -> Result<Vec<u8>, String> {
        crate::config::read_source(path)
            .map(Option::unwrap_or_default)
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    pub(super) fn refresh(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        force: bool,
    ) -> Result<PreferenceEffects, PreferenceError> {
        let mut effects = self.observe_direct(shell, themes, completions);
        // References can become available through an ordinary legacy command,
        // even when the file revision has not changed.
        effects |= self.apply_resolved(shell, themes, completions);
        if let Some(path) = &self.path
            && (force
                || self
                    .last_check
                    .is_none_or(|last| last.elapsed() >= CHECK_INTERVAL))
        {
            self.last_check = Some(Instant::now());
            let observed = Self::read_source(path);
            let revision_changed = self.observed.as_ref() != Some(&observed);
            if revision_changed || force {
                let first_check = self.observed.is_none();
                self.observed = Some(observed.clone());
                let result = observed
                    .and_then(|source| parse_profile(&source, shell.dialect()))
                    .and_then(|profile| {
                        validate_profile(&profile)?;
                        self.accept(profile, shell, themes, completions)
                    });
                match result {
                    Ok(applied) => effects |= applied,
                    Err(error) => {
                        let repeated_startup_error =
                            first_check && self.invalid.as_ref() == Some(&error);
                        self.invalid = Some(error.clone());
                        if force || !repeated_startup_error {
                            return Err(PreferenceError {
                                message: error,
                                effects,
                            });
                        }
                    }
                }
            }
        }
        Ok(effects)
    }

    pub(super) fn rows(
        &self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
    ) -> Vec<PreferenceRow> {
        let menus = &*self.menus.borrow();
        let bindings = &*self.keys.bindings.borrow();
        self.settings()
            .map(|setting| self.row(&setting, shell, themes, completions, menus, bindings))
            .chain(self.launch.iter().cloned())
            .collect()
    }

    fn row(
        &self,
        setting: &Setting<'_>,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
        menus: &MenuRegistry,
        bindings: &Bindings,
    ) -> PreferenceRow {
        let state = &self.states[setting.id];
        PreferenceRow {
            id: setting.id.into(),
            group: setting.group.into(),
            label: setting.label.into(),
            description: self.description(setting, shell, themes, menus),
            effective: self.effective(setting, shell, themes, completions, menus, bindings),
            startup: state.startup.displayed().clone(),
            saved: state.saved.clone(),
            local: state.local.clone(),
            choices: setting.choices(shell, themes, menus),
            writable: !matches!(setting.kind, Kind::HistoryRetention) || self.path.is_some(),
            shared_only: matches!(setting.kind, Kind::HistoryRetention),
            pending: self.pending_reason(setting, shell, themes, menus),
            legacy: setting.legacy.into(),
            timing: "live".into(),
            control: setting.control(),
        }
    }

    fn effective(
        &self,
        setting: &Setting<'_>,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
        menus: &MenuRegistry,
        bindings: &Bindings,
    ) -> Value {
        if setting.id == "history.persistence" && self.history_error.is_some() {
            Value::Bool(false)
        } else if setting.session_policy() {
            self.states[setting.id].last.clone()
        } else {
            setting.effective(shell, themes, completions, menus, bindings)
        }
    }

    fn pending_reason(
        &self,
        setting: &Setting<'_>,
        shell: &Shell,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> Option<String> {
        if setting.id == "history.retention"
            && let Some(error) = &self.retention_error
        {
            return Some(format!("Compaction deferred · {error}"));
        }
        if setting.id == "history.persistence"
            && self.history_persistence()
            && let Some(error) = &self.history_error
        {
            return Some(format!("Journal unavailable · {error}"));
        }
        self.states[setting.id]
            .saved
            .as_ref()
            .and_then(|value| setting.pending(value, shell, themes, menus))
    }

    pub(super) fn edit(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        edit: PreferenceEdit,
    ) -> Result<PreferenceEffects, PreferenceError> {
        match edit {
            PreferenceEdit::Batch(edits) => self.edit_many(shell, themes, completions, &edits),
            edit => self.edit_many(shell, themes, completions, std::slice::from_ref(&edit)),
        }
    }

    fn edit_many(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        edits: &[PreferenceEdit],
    ) -> Result<PreferenceEffects, PreferenceError> {
        if shell.has_isolated_bindings() {
            return Err(PreferenceError {
                message: "preferences require the parent interactive shell".into(),
                effects: PreferenceEffects::NONE,
            });
        }
        let mut edits = edits.to_vec();
        for edit in &mut edits {
            match edit {
                PreferenceEdit::Set(id, value, _) | PreferenceEdit::Try(id, value)
                    if id == "completion.trusted-directories" =>
                {
                    if !is_inherit(value) {
                        let words =
                            value_words(value, false).map_err(|message| PreferenceError {
                                message,
                                effects: PreferenceEffects::NONE,
                            })?;
                        let canonical = words
                            .into_iter()
                            .map(|word| {
                                let path = PathBuf::from(word);
                                if !path.is_absolute() {
                                    return Err(
                                        "trusted completion directories must be absolute paths"
                                            .to_owned(),
                                    );
                                }
                                let canonical = path
                                    .canonicalize()
                                    .map_err(|error| format!("{}: {error}", path.display()))?;
                                if !canonical.is_dir() {
                                    return Err(format!(
                                        "{}: expected a directory",
                                        path.display()
                                    ));
                                }
                                Ok(canonical.into_os_string())
                            })
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(|message| PreferenceError {
                                message,
                                effects: PreferenceEffects::NONE,
                            })?;
                        *value = words_value(&canonical);
                    }
                }
                _ => {}
            }
        }
        let observed = self.observe_direct(shell, themes, completions);
        let apply = (|| -> Result<PreferenceEffects, String> {
            let mut saved = Vec::new();
            let mut saved_ids = BTreeSet::new();
            let mut local = BTreeMap::new();
            let mut editor_values = Vec::new();

            // Every adapter is validated before applying any part of the batch.
            for edit in &edits {
                let (id, value, expected) = match edit {
                    PreferenceEdit::Set(id, value, expected) => {
                        (id, Some(value), Some(expected.as_ref()))
                    }
                    PreferenceEdit::Reset(id, expected) => (id, None, Some(expected.as_ref())),
                    PreferenceEdit::Try(id, value) => (id, Some(value), None),
                    PreferenceEdit::Follow(id) => (id, None, None),
                    PreferenceEdit::Batch(_) => {
                        return Err("nested preference batches are unsupported".into());
                    }
                };
                let setting = setting(id)?;
                if matches!(setting.kind, Kind::HistoryRetention)
                    && expected.is_none()
                    && value.is_some()
                {
                    return Err(
                        "history.retention is a shared journal policy; use config set".into(),
                    );
                }
                if let Some(value) = value {
                    setting.validate(value)?;
                    if matches!(setting.kind, Kind::ExternalEditor) {
                        editor_values.push(value);
                    } else if let Some(error) =
                        setting.pending(value, shell, themes, &self.menus.borrow())
                    {
                        return Err(error);
                    }
                }
                if let Some(expected) = expected {
                    if !saved_ids.insert(setting.id) {
                        return Err(format!("duplicate saved change for {}", setting.id));
                    }
                    saved.push(PreferenceChange {
                        key: setting.id,
                        value,
                        expected,
                    });
                } else if local.insert(setting.id, value).is_some() {
                    return Err(format!("duplicate local change for {}", setting.id));
                }
            }

            let proposed = |profile: Option<&Profile>| {
                let mut states = profile.map_or_else(
                    || self.states.clone(),
                    |profile| self.profile_states(profile),
                );
                for change in &saved {
                    Self::ensure_dynamic(&mut states, change.key);
                    let state = states.get_mut(change.key).expect("registered preference");
                    state.saved = change.value.cloned();
                    state.local = None;
                }
                for (id, value) in &local {
                    Self::ensure_dynamic(&mut states, id);
                    let state = states.get_mut(*id).expect("registered preference");
                    state.local = value.cloned();
                    // An explicit local request may restore the exact representation
                    // of a scalar variable even when its effective value matches.
                    if value.is_some() {
                        state.applied = Source::Startup;
                    }
                }
                states
            };

            let validate_editors = |states: &BTreeMap<String, State>| -> Result<(), String> {
                if editor_values.is_empty() {
                    return Ok(());
                }
                let path = &states["environment.path"];
                let value = path
                    .local
                    .as_ref()
                    .or(path.saved.as_ref())
                    .unwrap_or(&path.startup.effective);
                let search_path = value_words(value, true).unwrap_or_default();
                let editor = setting("editor.external-command").expect("registered editor");
                for value in &editor_values {
                    if let Some(error) = editor.pending_editor(value, shell, Some(&search_path)) {
                        return Err(error);
                    }
                }
                Ok(())
            };

            // The storage callback sees both the original and resulting profile.
            // Overlay this patch when validating either revision to permit a batch
            // that resolves a conflict, and account for unrelated concurrent edits.
            let profile = if saved.is_empty() {
                None
            } else {
                let path = self
                    .path
                    .as_ref()
                    .ok_or("the preferences profile is inactive")?;
                Some(save_preferences_checked(
                    path,
                    shell.dialect(),
                    &saved,
                    |profile| {
                        validate_profile(profile)?;
                        let states = proposed(Some(profile));
                        validate_editors(&states)?;
                        self.plan_bindings(&states)?;
                        Ok(())
                    },
                )?)
            };
            let states = proposed(profile.as_ref());
            if profile.is_none() {
                validate_editors(&states)?;
            }
            let mut installed =
                self.install(states, profile.as_ref(), shell, themes, completions)?;
            if edits.iter().any(|edit| {
                matches!(
                    edit,
                    PreferenceEdit::Set(id, Value::Bool(true), _)
                        | PreferenceEdit::Try(id, Value::Bool(true))
                        if id == "history.persistence"
                )
            }) {
                self.retry_history = true;
                installed.history = true;
            }
            if profile.is_some() {
                self.observed = None;
            }
            Ok(installed)
        })();
        apply
            .map(|installed| observed | installed)
            .map_err(|message| PreferenceError {
                message,
                effects: observed,
            })
    }
}
