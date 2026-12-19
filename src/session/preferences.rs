//! Session-owned preferences. The shell, theme and completion registries retain
//! their effective values; this controller records provenance and resolves changes.
use crate::config::{PreferenceChange, Profile, parse_profile, save_preferences_checked};
use rcrs::completion::{Candidate, Context, Position, Registry};
use rcrs::core::{Argument, Shell};
use rcrs::data::Value;
use rcrs::editor::{MenuRegistry, PreferenceEdit, PreferenceRow};
use rcrs::themes::ThemeManager;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use std::{env, fs};

const CHECK_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
enum Kind<'a> {
    Theme,
    Route(&'a str),
    Enum(&'static [&'static str]),
    Bool,
    PositiveInteger,
}

#[derive(Clone, Copy)]
struct Setting<'a> {
    id: &'a str,
    group: &'static str,
    label: &'a str,
    description: &'static str,
    legacy: &'static str,
    variable: Option<&'static [u8]>,
    kind: Kind<'a>,
}

const SETTINGS: &[Setting<'static>] = &[
    Setting {
        id: "appearance.theme",
        group: "appearance",
        label: "Prompt theme",
        description: "Choose the theme for your interactive prompt.",
        legacy: "theme use",
        variable: None,
        kind: Kind::Theme,
    },
    Setting {
        id: "appearance.glyphs",
        group: "appearance",
        label: "Prompt glyphs",
        description: "Use plain or Powerline glyphs in the prompt.",
        legacy: "rcrs_prompt_glyphs",
        variable: Some(b"rcrs_prompt_glyphs"),
        kind: Kind::Enum(&["plain", "powerline"]),
    },
    Setting {
        id: "editor.keymap",
        group: "editor",
        label: "Editing style",
        description: "Select Emacs or vi editing keys.",
        legacy: "rcrs_keymap",
        variable: Some(b"rcrs_keymap"),
        kind: Kind::Enum(&["emacs", "vi"]),
    },
    Setting {
        id: "editor.chord-timeout",
        group: "editor",
        label: "Chord timeout",
        description: "Time to wait for the next key in a chord, in milliseconds.",
        legacy: "rcrs_chord_timeout_ms",
        variable: Some(b"rcrs_chord_timeout_ms"),
        kind: Kind::PositiveInteger,
    },
    Setting {
        id: "editor.prefix-hints",
        group: "editor",
        label: "Automatic prefix hints",
        description: "Display automatic hints for key sequences.",
        legacy: "rcrs_prefix_hints",
        variable: Some(b"rcrs_prefix_hints"),
        kind: Kind::Bool,
    },
    Setting {
        id: "completion.matching",
        group: "completion",
        label: "Matching",
        description: "Use strict prefix matching or allow smart matching of completion candidates.",
        legacy: "complete matching",
        variable: None,
        kind: Kind::Enum(&["strict", "smart"]),
    },
    Setting {
        id: "completion.option-prefix",
        group: "completion",
        label: "Option prefixes",
        description: "Keep short and long options separate or allow mixed suggestions.",
        legacy: "complete option-prefix",
        variable: None,
        kind: Kind::Enum(&["strict", "mixed"]),
    },
    Setting {
        id: "history.private",
        group: "history",
        label: "Private history",
        description: "Stop recording subsequent command submissions in history.",
        legacy: "rcrs_history_private",
        variable: Some(b"rcrs_history_private"),
        kind: Kind::Bool,
    },
    Setting {
        id: "navigation.autocd",
        group: "navigation",
        label: "Automatic directory changes",
        description: "Change directory when a lone command word names an existing directory.",
        legacy: "rcrs_autocd",
        variable: Some(b"rcrs_autocd"),
        kind: Kind::Bool,
    },
];

const LAUNCH_IDS: &[&str] = &[
    "system.dialect",
    "system.compatibility",
    "system.config-root",
    "system.state-root",
    "history.capacity",
    "history.persistence",
    "system.terminal-integration",
    "appearance.color",
];

const ROUTE_PREFIX: &str = "menu.route.";
const COMMON_ROUTE_IDS: &[&str] = &[
    "menu.route.default",
    "menu.route.completion",
    "menu.route.completion.argument",
    "menu.route.completion.command",
    "menu.route.completion.path",
    "menu.route.completion.variable",
    "menu.route.completion.git",
    "menu.route.completion.git.branch",
    "menu.route.picker",
    "menu.route.picker.file",
    "menu.route.picker.directory",
    "menu.route.picker.kill-ring",
    "menu.route.picker.editor-actions",
    "menu.route.picker.provider",
    "menu.route.picker.preferences",
    "menu.route.picker.preferences.settings",
    "menu.route.picker.preferences.theme",
    "menu.route.picker.preferences.enum",
    "menu.route.picker.preferences.menu",
];

pub(super) fn preference_ids() -> impl Iterator<Item = &'static str> {
    writable_preference_ids().chain(LAUNCH_IDS.iter().copied())
}

pub(super) fn writable_preference_ids() -> impl Iterator<Item = &'static str> {
    SETTINGS
        .iter()
        .map(|setting| setting.id)
        .chain(COMMON_ROUTE_IDS.iter().copied())
}

/// Use the same choices as the preferences browser, including names registered
/// in this session. An empty list is intentional for an open-ended value.
pub(super) fn argument_choices(
    context: &Context,
    themes: &ThemeManager,
    menus: &MenuRegistry,
) -> Option<Vec<Candidate>> {
    if context.command.as_deref() != Some("config") || context.position != Position::Argument {
        return None;
    }
    let [operation, id, rest @ ..] = context.arguments.as_slice() else {
        return None;
    };
    if !matches!(operation.as_str(), "set" | "try") {
        return None;
    }
    let values = if rest.is_empty() {
        setting(id).map_or_else(|_| Vec::new(), |setting| setting.choices(themes, menus))
    } else {
        Vec::new()
    };
    let words = values.iter().map(display).collect::<BTreeSet<_>>();
    Some(words.into_iter().map(Candidate::word).collect())
}

fn setting(id: &str) -> Result<Setting<'_>, String> {
    if LAUNCH_IDS.contains(&id) {
        return Err(format!("{id} is a launch-only preference"));
    }
    if let Some(context) = id.strip_prefix(ROUTE_PREFIX) {
        if !MenuRegistry::valid_context(context) {
            return Err(format!("invalid menu context {context:?}"));
        }
        return Ok(Setting {
            id,
            group: "menu",
            label: context,
            description: "Choose a frontend for this menu context, or inherit its parent route.",
            legacy: "menu use / menu reset",
            variable: None,
            kind: Kind::Route(context),
        });
    }
    SETTINGS
        .iter()
        .find(|setting| setting.id == id)
        .copied()
        .ok_or_else(|| format!("unknown preference {id:?}; use config list"))
}

// A distinct typed value permits an explicit frontend named "inherit".
fn inherit() -> Value {
    Value::Dict(vec![("inherit".into(), Value::Bool(true))])
}

fn is_inherit(value: &Value) -> bool {
    inherit_flag(value) == Some(&Value::Bool(true))
}

fn inherit_flag(value: &Value) -> Option<&Value> {
    if let Value::Dict(fields) = value
        && let [(key, flag)] = fields.as_slice()
        && key == "inherit"
    {
        Some(flag)
    } else {
        None
    }
}

fn string(value: &str) -> Value {
    Value::String(value.into())
}

fn text(value: &Value) -> Option<&str> {
    match value {
        Value::String(value) => Some(value),
        Value::Bytes(value) => std::str::from_utf8(value).ok(),
        _ => None,
    }
}

fn display(value: &Value) -> String {
    if is_inherit(value) {
        return "inherit".into();
    }
    text(value).map(str::to_owned).unwrap_or_else(|| {
        rcrs::data::encode("rcrs", value)
            .unwrap_or_else(|_| "?".into())
            .trim()
            .to_owned()
    })
}

fn optional(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or(Value::Null)
}

fn path_value(path: Option<&Path>) -> Value {
    path.map(|path| Value::Bytes(path.as_os_str().as_encoded_bytes().to_vec()))
        .unwrap_or(Value::Null)
}

fn launch_rows(path: Option<&Path>, shell: &Shell) -> Vec<PreferenceRow> {
    let history = rcrs::history::HistoryConfig::from_env();
    let state_root = env::var_os("XDG_STATE_HOME")
        .filter(|path| Path::new(path).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".local/state"))
        });
    let terminal = io::stderr().is_terminal();
    let color = if env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        "disabled"
    } else {
        match super::terminal_color(terminal) {
            rcrs::themes::ColorCapability::Plain => "plain",
            rcrs::themes::ColorCapability::Ansi16 => "16 colors",
            rcrs::themes::ColorCapability::Indexed256 => "256 colors",
            rcrs::themes::ColorCapability::TrueColor => "truecolor",
        }
    };
    let entries = [
        (
            "system",
            "rc dialect",
            "Dialect selected for this invocation.",
            "RCRS_DIALECT / --dialect",
            string(match shell.dialect() {
                rcrs::core::Dialect::Plan9Port => "plan9port",
                rcrs::core::Dialect::Rakitzis => "rakitzis",
            }),
        ),
        (
            "system",
            "Classic compatibility",
            "Use classic rc syntax and behavior.",
            "RCRS_COMPAT / --rc-compat",
            Value::Bool(!shell.structured_data()),
        ),
        (
            "system",
            "Configuration root",
            "Directory containing rcrs/rc.",
            "XDG_CONFIG_HOME",
            path_value(path.and_then(Path::parent).and_then(Path::parent)),
        ),
        (
            "system",
            "State root",
            "Directory containing the history journal.",
            "XDG_STATE_HOME",
            path_value(state_root.as_deref()),
        ),
        (
            "history",
            "History capacity",
            "Maximum number of retained commands.",
            "RCRS_HISTORY_SIZE",
            Value::Number(history.capacity.to_string()),
        ),
        (
            "history",
            "History persistence",
            "Save history in a disk journal.",
            "RCRS_HISTORY_PERSIST",
            Value::Bool(history.path.is_some()),
        ),
        (
            "system",
            "Terminal integration",
            "Enable prompt and directory reporting for supported terminals.",
            "RCRS_TERMINAL_INTEGRATION",
            Value::Bool(
                super::terminal_integration::TerminalIntegration::detect(terminal).enabled(),
            ),
        ),
        (
            "appearance",
            "Terminal colors",
            "Color capability and inherited color policy.",
            "NO_COLOR / TERM / COLORTERM",
            string(color),
        ),
    ];
    LAUNCH_IDS
        .iter()
        .zip(entries)
        .map(
            |(id, (group, label, description, legacy, value))| PreferenceRow {
                id: (*id).into(),
                group: group.into(),
                label: label.into(),
                description: description.into(),
                effective: value.clone(),
                startup: value,
                saved: None,
                local: None,
                choices: Vec::new(),
                writable: false,
                pending: None,
                legacy: legacy.into(),
                timing: "launch".into(),
            },
        )
        .collect()
}

fn launch_record(row: &PreferenceRow) -> Value {
    Value::Dict(vec![
        ("id".into(), string(&row.id)),
        ("group".into(), string(&row.group)),
        ("label".into(), string(&row.label)),
        ("description".into(), string(&row.description)),
        (
            "type".into(),
            string(match row.effective {
                Value::Bool(_) => "boolean",
                Value::Number(_) => "integer",
                _ => "string",
            }),
        ),
        ("choices".into(), Value::Vector(Vec::new())),
        ("startup".into(), row.startup.clone()),
        ("effective".into(), row.effective.clone()),
        ("saved".into(), Value::Null),
        ("local".into(), Value::Null),
        ("pending".into(), Value::Null),
        ("source".into(), string("startup")),
        ("timing".into(), string("launch")),
        ("writable".into(), Value::Bool(false)),
        ("legacy".into(), string(&row.legacy)),
    ])
}

impl Setting<'_> {
    fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Theme | Kind::Enum(_) | Kind::Route(_) => "enum",
            Kind::Bool => "boolean",
            Kind::PositiveInteger => "integer",
        }
    }

    fn choices(&self, themes: &ThemeManager, menus: &MenuRegistry) -> Vec<Value> {
        match self.kind {
            Kind::Theme => themes.names().map(string).collect(),
            Kind::Route(_) => std::iter::once(inherit())
                .chain(menus.frontend_names().map(string))
                .collect(),
            Kind::Enum(choices) => choices.iter().map(|choice| string(choice)).collect(),
            Kind::Bool => vec![Value::Bool(false), Value::Bool(true)],
            Kind::PositiveInteger => Vec::new(),
        }
    }

    fn read(
        &self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
        menus: &MenuRegistry,
    ) -> Value {
        if let Kind::Route(context) = self.kind {
            return menus.explicit_route(context).map_or_else(inherit, string);
        }
        let equals = |word| {
            shell
                .variable(self.variable.expect("legacy variable"))
                .is_some_and(|value| value == [word])
        };
        match self.id {
            "appearance.theme" => string(themes.active_name()),
            "appearance.glyphs" => string(if equals("powerline") {
                "powerline"
            } else {
                "plain"
            }),
            "editor.keymap" => string(if equals("vi") { "vi" } else { "emacs" }),
            "editor.chord-timeout" => {
                Value::Number(super::keymap::chord_timeout(shell).as_millis().to_string())
            }
            "editor.prefix-hints" => Value::Bool(super::prefix_hints_enabled(shell)),
            "completion.matching" => string(if completions.smart_matching() {
                "smart"
            } else {
                "strict"
            }),
            "completion.option-prefix" => string(if completions.mixed_option_prefixes() {
                "mixed"
            } else {
                "strict"
            }),
            "history.private" => Value::Bool(equals("1")),
            "navigation.autocd" => Value::Bool(shell.autocd_enabled()),
            _ => unreachable!("registered preference"),
        }
    }

    fn validate(&self, value: &Value) -> Result<(), String> {
        let valid = match self.kind {
            Kind::Theme => text(value).is_some_and(ThemeManager::valid_name),
            Kind::Route(_) => {
                is_inherit(value)
                    || text(value).is_some_and(|name| !name.is_empty() && !name.contains('\0'))
            }
            Kind::Enum(choices) => text(value).is_some_and(|name| choices.contains(&name)),
            Kind::Bool => matches!(value, Value::Bool(_)),
            Kind::PositiveInteger => {
                matches!(value, Value::Number(number) if number.parse::<u32>().is_ok_and(|n| n > 0))
            }
        };
        if valid {
            return Ok(());
        }
        let expected = match self.kind {
            Kind::Theme => "a theme name".into(),
            Kind::Route(_) => "a frontend name or inherit".into(),
            Kind::Enum(choices) => choices.join(" or "),
            Kind::Bool => "true or false".into(),
            Kind::PositiveInteger => format!("a positive integer (at most {})", u32::MAX),
        };
        Err(format!("{} expects {expected}", self.id))
    }

    fn pending(
        &self,
        value: &Value,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> Option<String> {
        if matches!(self.kind, Kind::Route(_)) {
            let name = text(value)?;
            if !menus.has_frontend(name) {
                return Some(format!(
                    "{}: frontend {name:?} is unavailable in this session",
                    self.id
                ));
            }
        }
        if matches!(self.kind, Kind::Theme) {
            let name = text(value)?;
            if themes.get(name).is_none() {
                return Some(format!(
                    "{}: theme {name:?} is unavailable in this session",
                    self.id
                ));
            }
        }
        None
    }

    fn parse_argument(&self, argument: &Argument) -> Result<Value, String> {
        let value = match argument {
            Argument::Value(value)
                if matches!(self.kind, Kind::Route(_))
                    && inherit_flag(value).is_some_and(|flag| text(flag) == Some("true")) =>
            {
                inherit()
            }
            Argument::Value(value) => value.clone(),
            Argument::Word(word) => {
                let word = word
                    .to_str()
                    .ok_or_else(|| format!("{}: expected UTF-8 value", self.id))?;
                match self.kind {
                    Kind::Route(_) if word == "inherit" => inherit(),
                    Kind::Route(_) | Kind::Theme | Kind::Enum(_) => string(word),
                    Kind::Bool if matches!(word, "true" | "1") => Value::Bool(true),
                    Kind::Bool if matches!(word, "false" | "0") => Value::Bool(false),
                    Kind::PositiveInteger => word
                        .parse::<u32>()
                        .map(|number| Value::Number(number.to_string()))
                        .unwrap_or_else(|_| string(word)),
                    _ => string(word),
                }
            }
        };
        self.validate(&value)?;
        Ok(value)
    }

    fn apply(
        &self,
        value: &Value,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        menus: &mut MenuRegistry,
    ) {
        if let Kind::Route(context) = self.kind {
            menus
                .set_route(context, text(value))
                .expect("available route selection");
            return;
        }
        if let Some(name) = self.variable {
            let word = match value {
                Value::Bool(true) => "1".into(),
                Value::Bool(false) => "0".into(),
                Value::Number(number) => number.into(),
                other => text(other).expect("validated preference").into(),
            };
            shell.set_variable_arguments(name, Some(vec![Argument::Word(word)]));
            return;
        }
        match self.id {
            "appearance.theme" => themes
                .select(text(value).expect("validated theme"))
                .expect("available theme"),
            "completion.matching" => completions.set_smart_matching(text(value) == Some("smart")),
            "completion.option-prefix" => {
                completions.set_mixed_option_prefixes(text(value) == Some("mixed"))
            }
            _ => unreachable!("registered adapter"),
        }
    }
}

fn validate_profile(profile: &Profile) -> Result<(), String> {
    for (id, value) in &profile.values {
        if id.starts_with(ROUTE_PREFIX) {
            setting(id)?.validate(value)?;
        } else if let Ok(setting) = setting(id) {
            setting.validate(value)?;
        }
    }
    Ok(())
}

struct Baseline {
    effective: Value,
    binding: Option<Vec<Argument>>,
    default: bool,
}

impl Baseline {
    fn restore(
        &self,
        setting: &Setting<'_>,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        menus: &mut MenuRegistry,
    ) {
        if let Some(name) = setting.variable {
            shell.set_variable_arguments(name, self.binding.clone());
        } else if setting.read(shell, themes, completions, menus) != self.effective {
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

struct State {
    startup: Baseline,
    saved: Option<Value>,
    local: Option<Value>,
    last: Value,
    applied: Source,
}

impl State {
    fn desired<'a>(
        &'a self,
        setting: &Setting<'_>,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> (Source, &'a Value) {
        if let Some(value) = &self.local {
            (Source::Local, value)
        } else if let Some(value) = &self.saved
            && setting.pending(value, themes, menus).is_none()
        {
            (Source::Saved, value)
        } else {
            (Source::Startup, &self.startup.effective)
        }
    }

    fn source_name(
        &self,
        setting: &Setting<'_>,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> &'static str {
        match self.desired(setting, themes, menus).0 {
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
    launch: Vec<PreferenceRow>,
    startup_executable: Option<Vec<u8>>,
    executable_changed: bool,
    block: Option<(usize, usize)>,
    last_check: Option<Instant>,
    observed: Option<Result<Vec<u8>, String>>,
    invalid: Option<String>,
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

    pub(super) fn initialize(
        path: Option<PathBuf>,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        profile: Option<Profile>,
        menus: Rc<RefCell<MenuRegistry>>,
    ) -> Self {
        let mut instance = Self {
            launch: launch_rows(path.as_deref(), shell),
            path,
            states: BTreeMap::new(),
            menus,
            startup_executable: profile.as_ref().map(|p| p.executable.clone()),
            executable_changed: false,
            block: None,
            last_check: None,
            observed: None,
            invalid: None,
        };
        let ids = writable_preference_ids()
            .map(str::to_owned)
            .chain(
                instance
                    .menus
                    .borrow()
                    .route_contexts()
                    .map(|context| format!("{ROUTE_PREFIX}{context}")),
            )
            .collect::<BTreeSet<_>>();
        for id in ids {
            let setting = setting(&id).expect("registered preference");
            let value = setting.read(shell, themes, completions, &instance.menus.borrow());
            let binding = setting
                .variable
                .and_then(|name| shell.variable_arguments(name));
            let default = match setting.variable {
                Some(_) => binding.is_none(),
                None if matches!(setting.kind, Kind::Route(_)) => is_inherit(&value),
                None if setting.id == "appearance.theme" => value == string("workbench"),
                None => value == string("strict"),
            };
            instance.states.insert(
                id,
                State {
                    startup: Baseline {
                        effective: value.clone(),
                        binding,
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
            match validate_profile(&profile) {
                Ok(()) => instance.accept(profile, shell, themes, completions),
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

    fn settings(&self) -> impl Iterator<Item = Setting<'_>> {
        SETTINGS.iter().copied().chain(
            self.route_ids()
                .map(|id| setting(id).expect("registered route")),
        )
    }

    /// Contexts discovered after startup necessarily began with an absent
    /// explicit route. They may still inherit any of the startup parents.
    fn ensure_route(&mut self, id: &str) {
        if id.starts_with(ROUTE_PREFIX) {
            self.states.entry(id.into()).or_insert_with(|| State {
                startup: Baseline {
                    effective: inherit(),
                    binding: None,
                    default: true,
                },
                saved: None,
                local: None,
                last: inherit(),
                applied: Source::Startup,
            });
        }
    }

    fn observe_direct(
        &mut self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
    ) -> bool {
        let dynamic_ids = self
            .menus
            .borrow()
            .route_contexts()
            .map(|context| format!("{ROUTE_PREFIX}{context}"))
            .collect::<Vec<_>>();
        for id in &dynamic_ids {
            self.ensure_route(id);
        }
        let menus = &*self.menus.borrow();
        let mut changed = false;
        for (id, state) in &mut self.states {
            let setting = setting(id).expect("registered preference");
            let value = setting.read(shell, themes, completions, menus);
            if value != state.last {
                state.last = value.clone();
                state.local = Some(value);
                state.applied = Source::Local;
                changed = true;
            }
        }
        changed
    }

    fn apply_resolved(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
    ) -> bool {
        let menus = &mut *self.menus.borrow_mut();
        let mut changed = false;
        for (id, state) in &mut self.states {
            let setting = setting(id).expect("registered preference");
            let (source, value) = state.desired(&setting, themes, menus);
            if source != state.applied || state.last != *value {
                let before = state.last.clone();
                match source {
                    Source::Startup => {
                        state
                            .startup
                            .restore(&setting, shell, themes, completions, menus)
                    }
                    Source::Saved | Source::Local => {
                        setting.apply(value, shell, themes, completions, menus)
                    }
                }
                state.last = setting.read(shell, themes, completions, menus);
                state.applied = source;
                changed |= before != state.last;
            }
        }
        changed
    }

    fn accept(
        &mut self,
        profile: Profile,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
    ) {
        self.block = profile.block;
        self.executable_changed = self
            .startup_executable
            .as_ref()
            .is_some_and(|startup| startup.trim_ascii_end() != profile.executable.trim_ascii_end());
        for id in profile.values.keys() {
            self.ensure_route(id);
        }
        for (id, state) in &mut self.states {
            state.saved = profile.values.get(id).cloned();
        }
        self.invalid = None;
        self.apply_resolved(shell, themes, completions);
    }

    fn read_source(path: &Path) -> Result<Vec<u8>, String> {
        match fs::read(path) {
            Ok(source) => Ok(source),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub(super) fn refresh(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        force: bool,
    ) -> Result<bool, String> {
        let mut changed = self.observe_direct(shell, themes, completions);
        let before: BTreeMap<_, _> = self
            .states
            .iter()
            .map(|(id, state)| (id.clone(), state.last.clone()))
            .collect();
        // References can become available through an ordinary legacy command,
        // even when the file revision has not changed.
        self.apply_resolved(shell, themes, completions);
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
                        Ok(profile)
                    });
                match result {
                    Ok(profile) => self.accept(profile, shell, themes, completions),
                    Err(error) => {
                        let repeated_startup_error =
                            first_check && self.invalid.as_ref() == Some(&error);
                        self.invalid = Some(error.clone());
                        if force || !repeated_startup_error {
                            return Err(error);
                        }
                    }
                }
            }
        }
        changed |= self
            .states
            .iter()
            .any(|(id, state)| before.get(id) != Some(&state.last));
        Ok(changed)
    }

    pub(super) fn rows(
        &self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
    ) -> Vec<PreferenceRow> {
        let menus = &*self.menus.borrow();
        self.settings()
            .map(|setting| {
                let state = &self.states[setting.id];
                PreferenceRow {
                    id: setting.id.into(),
                    group: setting.group.into(),
                    label: setting.label.into(),
                    description: self.description(&setting, themes, menus),
                    effective: setting.read(shell, themes, completions, menus),
                    startup: state.startup.effective.clone(),
                    saved: state.saved.clone(),
                    local: state.local.clone(),
                    choices: setting.choices(themes, menus),
                    writable: true,
                    pending: state
                        .saved
                        .as_ref()
                        .and_then(|value| setting.pending(value, themes, menus)),
                    legacy: setting.legacy.into(),
                    timing: "live".into(),
                }
            })
            .chain(self.launch.iter().cloned())
            .collect()
    }

    pub(super) fn edit(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        edit: PreferenceEdit,
    ) -> Result<(), String> {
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
    ) -> Result<(), String> {
        if shell.has_isolated_bindings() {
            return Err("preferences require the parent interactive shell".into());
        }
        self.observe_direct(shell, themes, completions);
        let mut saved = Vec::new();
        let mut saved_ids = BTreeSet::new();
        let mut local = BTreeMap::new();

        // Every adapter is validated before applying any part of the batch.
        for edit in edits {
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
            if let Some(value) = value {
                setting.validate(value)?;
                if let Some(error) = setting.pending(value, themes, &self.menus.borrow()) {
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

        // Storage checks the expected values against one revision and publishes
        // once. A failed save also leaves all requested local changes unapplied.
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
                validate_profile,
            )?)
        };

        for id in saved_ids {
            self.ensure_route(id);
            self.states
                .get_mut(id)
                .expect("registered preference")
                .local = None;
        }
        for (id, value) in local {
            self.ensure_route(id);
            let setting = setting(id).expect("validated preference");
            let state = self.states.get_mut(id).expect("registered preference");
            let menus = &mut *self.menus.borrow_mut();
            state.local = value.cloned();
            if let Some(value) = value {
                if setting.variable.is_some() || state.last != *value {
                    setting.apply(value, shell, themes, completions, menus);
                }
                state.last = setting.read(shell, themes, completions, menus);
                state.applied = Source::Local;
            }
        }
        if let Some(profile) = profile {
            self.accept(profile, shell, themes, completions);
            self.observed = None;
        } else {
            self.apply_resolved(shell, themes, completions);
        }
        Ok(())
    }

    fn description(
        &self,
        preference: &Setting<'_>,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> String {
        let mut description = preference.description.to_owned();
        if let Kind::Route(context) = preference.kind {
            let resolved = menus.resolve(context);
            if let Some(route) = resolved.route {
                let id = format!("{ROUTE_PREFIX}{route}");
                let source = self.states.get(&id).map_or("local", |state| {
                    let route_setting = setting(&id).expect("registered route");
                    state.source_name(&route_setting, themes, menus)
                });
                description.push_str(&format!(
                    " Effective frontend: {} via {} ({}).",
                    resolved.name, route, source
                ));
            } else {
                description.push_str(" Effective frontend: stock (default).");
            }
        }
        description
    }

    fn record(
        &self,
        setting: &Setting<'_>,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
    ) -> Value {
        let menus = &*self.menus.borrow();
        let state = &self.states[setting.id];
        let mut fields = vec![
            ("id".into(), string(setting.id)),
            ("group".into(), string(setting.group)),
            ("label".into(), string(setting.label)),
            (
                "description".into(),
                string(&self.description(setting, themes, menus)),
            ),
            ("type".into(), string(setting.type_name())),
            (
                "choices".into(),
                Value::Vector(setting.choices(themes, menus)),
            ),
            ("startup".into(), state.startup.effective.clone()),
            ("saved".into(), optional(state.saved.as_ref())),
            ("local".into(), optional(state.local.as_ref())),
            (
                "effective".into(),
                setting.read(shell, themes, completions, menus),
            ),
            (
                "source".into(),
                string(state.source_name(setting, themes, menus)),
            ),
            ("timing".into(), string("live")),
            ("writable".into(), Value::Bool(true)),
            ("legacy".into(), string(setting.legacy)),
            (
                "pending".into(),
                state
                    .saved
                    .as_ref()
                    .and_then(|value| setting.pending(value, themes, menus))
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            ),
        ];
        if let Kind::Route(context) = setting.kind {
            let resolved = menus.resolve(context);
            fields.push(("frontend".into(), string(&resolved.name)));
            fields.push((
                "route".into(),
                resolved.route.as_deref().map_or(Value::Null, string),
            ));
        }
        Value::Dict(fields)
    }

    pub(super) fn command(
        &mut self,
        shell: &mut Shell,
        themes: &mut ThemeManager,
        completions: &mut Registry,
        args: &[Argument],
    ) -> Result<Option<(Value, String)>, String> {
        let word = |index: usize| match args.get(index) {
            Some(Argument::Word(word)) => word.to_str(),
            Some(Argument::Value(value)) => text(value),
            None => None,
        };
        let subcommand = if args.is_empty() {
            "list"
        } else {
            word(0).ok_or("config expects a subcommand")?
        };
        let usage = || {
            "usage: config list [GROUP] | show KEY | set KEY VALUE | try KEY VALUE | apply [--local] PATCH | follow KEY | reset KEY | refresh | file".to_owned()
        };
        if shell.has_isolated_bindings()
            && matches!(
                subcommand,
                "set" | "try" | "apply" | "follow" | "reset" | "refresh"
            )
        {
            return Err("preferences require the parent interactive shell".into());
        }
        // A failed background reload leaves last accepted preferences in use.
        if !shell.has_isolated_bindings()
            && subcommand != "refresh"
            && let Err(error) = self.refresh(shell, themes, completions, false)
        {
            eprintln!("config: {error}");
        }
        match subcommand {
            "browse" => Err("config browse requires an active interactive terminal".into()),
            "preferences" => Err(
                "config preferences declarations belong at the top level of the active rc profile"
                    .into(),
            ),
            "list" if args.len() <= 2 => {
                let group = if args.len() == 2 {
                    Some(word(1).ok_or_else(usage)?)
                } else {
                    None
                };
                let settings: Vec<_> = self
                    .settings()
                    .filter(|setting| group.is_none_or(|group| setting.group == group))
                    .collect();
                let launch: Vec<_> = self
                    .launch
                    .iter()
                    .filter(|row| group.is_none_or(|group| row.group == group))
                    .collect();
                if settings.is_empty() && launch.is_empty() {
                    return Err(format!(
                        "unknown preference group {:?}",
                        group.unwrap_or_default()
                    ));
                }
                let menus = &*self.menus.borrow();
                let mut lines = String::new();
                for setting in &settings {
                    let state = &self.states[setting.id];
                    let effective = setting.read(shell, themes, completions, menus);
                    lines.push_str(&format!(
                        "{}  {}  ({}, {}, live)\n",
                        setting.id,
                        display(&effective),
                        state.source_name(setting, themes, menus),
                        setting.type_name(),
                    ));
                }
                for row in &launch {
                    lines.push_str(&format!(
                        "{}  {}  (launch only)\n",
                        row.id,
                        display(&row.effective)
                    ));
                }
                Ok(Some((
                    Value::Vector(
                        settings
                            .into_iter()
                            .map(|setting| self.record(&setting, shell, themes, completions))
                            .chain(launch.into_iter().map(launch_record))
                            .collect(),
                    ),
                    lines,
                )))
            }
            "show" if args.len() == 2 => {
                let id = word(1).ok_or_else(usage)?;
                if let Some(row) = self.launch.iter().find(|row| row.id == id) {
                    return Ok(Some((
                        launch_record(row),
                        format!(
                            "{} — {}\n{}\nEffective: {} (launch only)\nControl: {}\n",
                            row.id,
                            row.label,
                            row.description,
                            display(&row.effective),
                            row.legacy
                        ),
                    )));
                }
                let setting = setting(id)?;
                self.ensure_route(setting.id);
                let menus = &*self.menus.borrow();
                let state = &self.states[setting.id];
                let effective = setting.read(shell, themes, completions, menus);
                let show =
                    |value: Option<&Value>| value.map(display).unwrap_or_else(|| "(none)".into());
                let mut output = format!(
                    "{} — {}\n{}\nEffective: {} ({})\nStartup: {}\nSaved: {}\nLocal: {}\nType: {}\nTiming: live\nControl: {}\n",
                    setting.id,
                    setting.label,
                    self.description(&setting, themes, menus),
                    display(&effective),
                    state.source_name(&setting, themes, menus),
                    display(&state.startup.effective),
                    show(state.saved.as_ref()),
                    show(state.local.as_ref()),
                    setting.type_name(),
                    setting.legacy,
                );
                let choices = setting.choices(themes, menus);
                if !choices.is_empty() {
                    output.push_str(&format!(
                        "Choices: {}\n",
                        choices.iter().map(display).collect::<Vec<_>>().join(", ")
                    ));
                }
                if let Some(reason) = state
                    .saved
                    .as_ref()
                    .and_then(|value| setting.pending(value, themes, menus))
                {
                    output.push_str(&format!("Pending: {reason}\n"));
                }
                Ok(Some((
                    self.record(&setting, shell, themes, completions),
                    output,
                )))
            }
            "set" | "try" if args.len() == 3 => {
                let setting = setting(word(1).ok_or_else(usage)?)?;
                let value = setting.parse_argument(&args[2])?;
                let edit = if subcommand == "try" {
                    PreferenceEdit::Try(setting.id.into(), value)
                } else {
                    self.refresh(shell, themes, completions, true)?;
                    PreferenceEdit::Set(
                        setting.id.into(),
                        value,
                        self.states
                            .get(setting.id)
                            .and_then(|state| state.saved.clone()),
                    )
                };
                self.edit(shell, themes, completions, edit)?;
                Ok(None)
            }
            "apply" => {
                let (local, patch) = match args {
                    [_, Argument::Value(Value::Dict(patch))] => (false, patch),
                    [_, Argument::Word(flag), Argument::Value(Value::Dict(patch))]
                        if flag == "--local" =>
                    {
                        (true, patch)
                    }
                    _ => return Err(
                        "usage: config apply [--local] DICTIONARY (typed null resets a preference)"
                            .into(),
                    ),
                };
                if !local && !patch.is_empty() {
                    self.refresh(shell, themes, completions, true)?;
                }
                let edits = patch
                    .iter()
                    .map(|(id, value)| {
                        let setting = setting(id)?;
                        let expected = self
                            .states
                            .get(setting.id)
                            .and_then(|state| state.saved.clone());
                        if matches!(value, Value::Null) {
                            return Ok(if local {
                                PreferenceEdit::Follow(id.clone())
                            } else {
                                PreferenceEdit::Reset(id.clone(), expected)
                            });
                        }
                        // Native dictionary literals carry ordinary rc words. Accept
                        // their familiar spelling as well as typed document values.
                        let argument = if matches!(setting.kind, Kind::Route(_)) {
                            Argument::Value(value.clone())
                        } else {
                            text(value).map_or_else(
                                || Argument::Value(value.clone()),
                                |word| Argument::Word(word.into()),
                            )
                        };
                        let value = setting.parse_argument(&argument)?;
                        Ok(if local {
                            PreferenceEdit::Try(id.clone(), value)
                        } else {
                            PreferenceEdit::Set(id.clone(), value, expected)
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                self.edit_many(shell, themes, completions, &edits)?;
                Ok(None)
            }
            "follow" | "reset" if args.len() == 2 => {
                let setting = setting(word(1).ok_or_else(usage)?)?;
                let edit = if subcommand == "follow" {
                    PreferenceEdit::Follow(setting.id.into())
                } else {
                    self.refresh(shell, themes, completions, true)?;
                    PreferenceEdit::Reset(
                        setting.id.into(),
                        self.states
                            .get(setting.id)
                            .and_then(|state| state.saved.clone()),
                    )
                };
                self.edit(shell, themes, completions, edit)?;
                Ok(None)
            }
            "refresh" if args.len() == 1 => {
                if self.path.is_none() {
                    return Err("the preferences profile is inactive".into());
                }
                self.refresh(shell, themes, completions, true)?;
                Ok(None)
            }
            "file" if args.len() == 1 => {
                let path = self
                    .path
                    .as_ref()
                    .ok_or("the preferences profile is inactive")?;
                let output = format!("{}\n", path.display());
                let (line, column) =
                    self.block
                        .map_or((Value::Null, Value::Null), |(line, column)| {
                            (
                                Value::Number(line.to_string()),
                                Value::Number(column.to_string()),
                            )
                        });
                Ok(Some((
                    Value::Dict(vec![
                        (
                            "path".into(),
                            Value::Bytes(path.as_os_str().as_encoded_bytes().to_vec()),
                        ),
                        ("line".into(), line),
                        ("column".into(), column),
                        (
                            "executable-changed".into(),
                            Value::Bool(self.executable_changed),
                        ),
                    ]),
                    output,
                )))
            }
            _ => Err(usage()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcrs::core::Dialect;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture {
        directory: PathBuf,
        shell: Shell,
        themes: ThemeManager,
        completions: Registry,
        menus: Rc<RefCell<MenuRegistry>>,
    }

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let directory = env::temp_dir().join(format!(
                "rcrs-preferences-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&directory).unwrap();
            let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
            shell.set_structured_data(true);
            for setting in SETTINGS {
                if let Some(name) = setting.variable {
                    shell.set_variable_arguments(name, None);
                }
            }
            let mut themes = ThemeManager::new();
            themes.select("workbench").unwrap();
            Self {
                directory,
                shell,
                themes,
                completions: Registry::default(),
                menus: Rc::new(RefCell::new(MenuRegistry::default())),
            }
        }

        fn path(&self) -> PathBuf {
            self.directory.join("rc")
        }

        fn write(&self, source: &str) {
            fs::write(self.path(), source).unwrap();
        }

        fn initialize(&mut self, source: &str) -> Preferences {
            self.write(source);
            let profile = parse_profile(source.as_bytes(), self.shell.dialect()).unwrap();
            Preferences::initialize(
                Some(self.path()),
                &mut self.shell,
                &mut self.themes,
                &mut self.completions,
                Some(profile),
                Rc::clone(&self.menus),
            )
        }

        fn refresh(&mut self, prefs: &mut Preferences) -> Result<bool, String> {
            prefs.refresh(
                &mut self.shell,
                &mut self.themes,
                &mut self.completions,
                true,
            )
        }

        fn edit(&mut self, prefs: &mut Preferences, change: PreferenceEdit) -> Result<(), String> {
            prefs.edit(
                &mut self.shell,
                &mut self.themes,
                &mut self.completions,
                change,
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn shared_changes_follow_precedence_and_restore_startup_binding() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .set_variable_arguments(b"rcrs_keymap", Some(Vec::new()));
        let mut prefs = fixture.initialize(
            "config preferences {{\n 'editor.keymap' 'vi'\n 'completion.matching' 'smart'\n}}\n",
        );
        assert_eq!(fixture.shell.variable(b"rcrs_keymap").unwrap(), ["vi"]);
        assert!(fixture.completions.smart_matching());
        fixture.shell.run(b"rcrs_keymap=emacs").unwrap();
        fixture.write("config preferences {{\n 'editor.keymap' 'vi'\n}}\n");
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(prefs.states["editor.keymap"].local, Some(string("emacs")));
        assert!(!fixture.completions.smart_matching());
        fixture
            .edit(&mut prefs, PreferenceEdit::Follow("editor.keymap".into()))
            .unwrap();
        assert_eq!(fixture.shell.variable(b"rcrs_keymap").unwrap(), ["vi"]);
        fixture.write("");
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(fixture.shell.variable(b"rcrs_keymap"), Some(Vec::new()));
    }

    #[test]
    fn invalid_revision_retains_previous_values_and_pending_theme_recovers() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize(
            "config preferences {{\n 'appearance.theme' 'custom'\n 'history.private' true\n}}\n",
        );
        assert_eq!(fixture.themes.active_name(), "workbench");
        assert_eq!(
            fixture.shell.variable(b"rcrs_history_private").unwrap(),
            ["1"]
        );
        fixture.write("config preferences {{\n 'appearance.theme' 'starship'\n 'history.private' 'invalid'\n}}\n");
        assert!(fixture.refresh(&mut prefs).is_err());
        assert_eq!(fixture.themes.active_name(), "workbench");
        assert_eq!(
            fixture.shell.variable(b"rcrs_history_private").unwrap(),
            ["1"]
        );
        fixture.write(
            "config preferences {{\n 'appearance.theme' 'custom'\n 'history.private' false\n}}\n",
        );
        fixture
            .themes
            .command(&["define".into(), "custom".into()])
            .unwrap();
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(fixture.themes.active_name(), "custom");
        assert_eq!(
            fixture.shell.variable(b"rcrs_history_private").unwrap(),
            ["0"]
        );
    }

    #[test]
    fn stale_save_preserves_local_value_and_reset_restores_unset_binding() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize("# comment without final newline");
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("navigation.autocd".into(), Value::Bool(true)),
            )
            .unwrap();
        assert!(fixture.shell.autocd_enabled());
        fixture.write("# comment without final newline\nconfig preferences {{\n 'navigation.autocd' false\n}}\n");
        assert!(
            fixture
                .edit(
                    &mut prefs,
                    PreferenceEdit::Set("navigation.autocd".into(), Value::Bool(true), None)
                )
                .is_err()
        );
        assert!(fixture.shell.autocd_enabled());
        fixture.refresh(&mut prefs).unwrap();
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Reset("navigation.autocd".into(), Some(Value::Bool(false))),
            )
            .unwrap();
        assert_eq!(fixture.shell.variable(b"rcrs_autocd"), None);
        assert!(!prefs.executable_changed);
    }
    const ARGUMENT_ROUTE: &str = "menu.route.completion.argument";
    const CUSTOM_ROUTE: &str = "menu.route.picker.custom.context";

    fn define_menu(fixture: &Fixture, name: &str) {
        fixture
            .menus
            .borrow_mut()
            .define(name, &Value::Dict(Vec::new()))
            .unwrap();
    }

    fn menu_command(fixture: &Fixture, args: &[&str]) {
        fixture
            .menus
            .borrow_mut()
            .command(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
            .unwrap();
    }

    #[test]
    fn menu_routes_preserve_inheritance_and_independent_startup_baselines() {
        let mut fixture = Fixture::new();
        let mut second = Fixture::new();
        for f in [&fixture, &second] {
            define_menu(f, "custom");
            menu_command(f, &["use", "completion", "custom"]);
        }
        menu_command(&second, &["use", "completion.argument", "stock"]);
        let mut prefs = fixture.initialize("");
        let mut other = second.initialize("");
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Set(ARGUMENT_ROUTE.into(), string("stock"), None),
            )
            .unwrap();
        let source = fs::read_to_string(fixture.path()).unwrap();
        second.write(&source);
        second.refresh(&mut other).unwrap();
        assert_eq!(
            fixture.menus.borrow().explicit_route("completion.argument"),
            Some("stock")
        );
        assert_eq!(
            second.menus.borrow().explicit_route("completion.argument"),
            Some("stock")
        );

        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Set(ARGUMENT_ROUTE.into(), inherit(), Some(string("stock"))),
            )
            .unwrap();
        second.write(&fs::read_to_string(fixture.path()).unwrap());
        second.refresh(&mut other).unwrap();
        assert_eq!(other.states[ARGUMENT_ROUTE].saved, Some(inherit()));
        assert_eq!(
            fixture.menus.borrow().resolve("completion.argument").name,
            "custom"
        );
        assert_eq!(
            second.menus.borrow().resolve("completion.argument").name,
            "custom"
        );

        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Reset(ARGUMENT_ROUTE.into(), Some(inherit())),
            )
            .unwrap();
        second.write(&fs::read_to_string(fixture.path()).unwrap());
        second.refresh(&mut other).unwrap();
        assert_eq!(
            fixture.menus.borrow().explicit_route("completion.argument"),
            None
        );
        assert_eq!(
            second.menus.borrow().explicit_route("completion.argument"),
            Some("stock")
        );
        assert_eq!(
            fixture.menus.borrow().explicit_route("completion"),
            Some("custom")
        );
        assert_eq!(
            second.menus.borrow().explicit_route("completion"),
            Some("custom")
        );
    }

    #[test]
    fn custom_routes_discover_direct_overrides_and_pending_frontends() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture
            .initialize("config preferences {{ 'menu.route.picker.custom.context' 'future' }}\n");
        assert!(prefs.route_ids().any(|id| id == CUSTOM_ROUTE));
        assert_eq!(
            fixture.menus.borrow().resolve("picker.custom.context").name,
            "stock"
        );
        assert!(
            prefs
                .rows(&fixture.shell, &fixture.themes, &fixture.completions)
                .iter()
                .any(|row| row.id == CUSTOM_ROUTE && row.pending.is_some())
        );
        define_menu(&fixture, "future");
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(
            fixture
                .menus
                .borrow()
                .explicit_route("picker.custom.context"),
            Some("future")
        );
        let generation = fixture.menus.borrow().route_generation();
        menu_command(&fixture, &["use", "picker.custom.context", "future"]);
        assert_eq!(fixture.menus.borrow().route_generation(), generation);
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(prefs.states[CUSTOM_ROUTE].local, None);
        menu_command(&fixture, &["reset", "picker.custom.context"]);
        assert_ne!(fixture.menus.borrow().route_generation(), generation);
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(prefs.states[CUSTOM_ROUTE].local, Some(inherit()));
        fixture.write("config preferences {{ 'menu.route.picker.custom.context' 'stock' }}\n");
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(
            fixture
                .menus
                .borrow()
                .explicit_route("picker.custom.context"),
            None
        );
        fixture
            .edit(&mut prefs, PreferenceEdit::Follow(CUSTOM_ROUTE.into()))
            .unwrap();
        assert_eq!(
            fixture
                .menus
                .borrow()
                .explicit_route("picker.custom.context"),
            Some("stock")
        );

        menu_command(&fixture, &["use", "picker.other", "future"]);
        fixture.refresh(&mut prefs).unwrap();
        assert!(prefs.route_ids().any(|id| id == "menu.route.picker.other"));
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Follow("menu.route.picker.other".into()),
            )
            .unwrap();
        assert_eq!(fixture.menus.borrow().explicit_route("picker.other"), None);
    }

    #[test]
    fn config_apply_validates_route_and_scalar_changes_as_one_batch() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize("");
        let patch = |route: Value, local: bool| {
            let mut args = vec![Argument::Word("apply".into())];
            if local {
                args.push(Argument::Word("--local".into()));
            }
            args.push(Argument::Value(Value::Dict(vec![
                ("history.private".into(), Value::Bool(true)),
                (ARGUMENT_ROUTE.into(), route),
            ])));
            args
        };
        for local in [false, true] {
            let result = prefs.command(
                &mut fixture.shell,
                &mut fixture.themes,
                &mut fixture.completions,
                &patch(string("missing"), local),
            );
            assert!(result.is_err());
            assert_eq!(fixture.shell.variable(b"rcrs_history_private"), None);
            assert_eq!(
                fixture.menus.borrow().explicit_route("completion.argument"),
                None
            );
            assert_eq!(fs::read_to_string(fixture.path()).unwrap(), "");
        }
        prefs
            .command(
                &mut fixture.shell,
                &mut fixture.themes,
                &mut fixture.completions,
                &patch(string("stock"), false),
            )
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"rcrs_history_private").unwrap(),
            ["1"]
        );
        assert_eq!(
            fixture.menus.borrow().explicit_route("completion.argument"),
            Some("stock")
        );
        let profile =
            parse_profile(&fs::read(fixture.path()).unwrap(), fixture.shell.dialect()).unwrap();
        assert_eq!(profile.values["history.private"], Value::Bool(true));
        assert_eq!(profile.values[ARGUMENT_ROUTE], string("stock"));

        prefs
            .command(
                &mut fixture.shell,
                &mut fixture.themes,
                &mut fixture.completions,
                &patch(Value::Dict(vec![("inherit".into(), string("true"))]), true),
            )
            .unwrap();
        assert_eq!(
            fixture.menus.borrow().explicit_route("completion.argument"),
            None
        );
        assert_eq!(prefs.states[ARGUMENT_ROUTE].saved, Some(string("stock")));
        assert_eq!(prefs.states[ARGUMENT_ROUTE].local, Some(inherit()));
        assert_eq!(
            prefs.states["history.private"].local,
            Some(Value::Bool(true))
        );
    }

    #[test]
    fn route_and_scalar_batch_conflict_preserves_every_runtime_value() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize("");
        fixture.write("config preferences {{ 'menu.route.completion.argument' 'stock' }}\n");
        let result = fixture.edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set("history.private".into(), Value::Bool(true), None),
                PreferenceEdit::Set(ARGUMENT_ROUTE.into(), inherit(), None),
                PreferenceEdit::Try("navigation.autocd".into(), Value::Bool(true)),
            ]),
        );
        assert!(result.is_err());
        assert_eq!(fixture.shell.variable(b"rcrs_history_private"), None);
        assert_eq!(
            fixture.menus.borrow().explicit_route("completion.argument"),
            None
        );
        assert!(!fixture.shell.autocd_enabled());
        let profile =
            parse_profile(&fs::read(fixture.path()).unwrap(), fixture.shell.dialect()).unwrap();
        assert_eq!(profile.values.len(), 1);
        assert_eq!(profile.values[ARGUMENT_ROUTE], string("stock"));
    }
}
