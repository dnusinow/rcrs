//! Session-owned preferences. The shell, theme and completion registries retain
//! their effective values; this controller records provenance and resolves changes.
use super::keymap::KeymapConfig;
use super::terminal_policy::{COLORS, INTEGRATION, TerminalCapabilities};
use crate::config::{PreferenceChange, Profile, parse_profile, save_preferences_checked};
use rcrs::completion::{Candidate, Context, Position, Registry};
use rcrs::core::{Argument, Shell};
use rcrs::data::Value;
use rcrs::editor::{
    BindingMap, Bindings, MenuRegistry, PreferenceControl, PreferenceEdit, PreferencePreview,
    PreferenceRow, PreferenceTextKind, PreferenceWordKind,
};
use rcrs::themes::ThemeManager;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::ops::{BitOr, BitOrAssign};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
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

#[derive(Clone, Copy)]
enum Kind<'a> {
    Theme,
    Route(&'a str),
    Enum(&'static [&'static str]),
    Bool,
    PositiveInteger,
    HistoryCapacity,
    HistoryRetention,
    WordList,
    TrustedDirectories,
    EnvironmentWords,
    DelimitedEnvironment,
    ExternalEditor,
    PickerProvider,
    Binding(BindingMap, &'a str),
    Abbreviation(&'a str),
}

#[derive(Clone, Copy)]
struct Setting<'a> {
    id: &'a str,
    group: &'static str,
    label: &'a str,
    description: &'static str,
    legacy: &'a str,
    variable: Option<&'a [u8]>,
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
        id: "appearance.color",
        group: "appearance",
        label: "Terminal colors",
        description: "Choose a color policy for rcrs. Auto honors terminal detection and NO_COLOR; explicit depths override detection on terminals that support ANSI styling.",
        legacy: "NO_COLOR / TERM / COLORTERM (launch defaults)",
        variable: None,
        kind: Kind::Enum(COLORS),
    },
    Setting {
        id: "system.terminal-integration",
        group: "system",
        label: "Terminal integration",
        description: "Control prompt and working-directory reports in supported Ghostty terminals. Changes take effect at the next prompt boundary.",
        legacy: "RCRS_TERMINAL_INTEGRATION",
        variable: None,
        kind: Kind::Enum(INTEGRATION),
    },
    Setting {
        id: "appearance.prompt",
        group: "appearance",
        label: "rc prompt strings",
        description: "Set the primary and continuation strings used by the rc theme and rc_prompt segments. Inherit uses the dialect defaults.",
        legacy: "prompt",
        variable: Some(b"prompt"),
        kind: Kind::WordList,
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
        id: "editor.external-command",
        group: "editor",
        label: "External editor",
        description: "Command and arguments for editing drafts and rc. Supports {file}, {line}, and {column}. Inherit uses EDITOR or vi.",
        legacy: "VISUAL",
        variable: Some(b"VISUAL"),
        kind: Kind::ExternalEditor,
    },
    Setting {
        id: "picker.provider",
        group: "menu",
        label: "Default picker provider",
        description: "Choose the function used by pick-provider when no provider is named. An empty choice requires an explicit provider.",
        legacy: "rcrs_picker_provider",
        variable: Some(b"rcrs_picker_provider"),
        kind: Kind::PickerProvider,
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
        id: "completion.trusted-directories",
        group: "completion",
        label: "Trusted completion directories",
        description: "Allow bundled executable-backed completion providers in these directories and their descendants. An empty list permits passive completion only.",
        legacy: "config preferences",
        variable: None,
        kind: Kind::TrustedDirectories,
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
        id: "history.capacity",
        group: "history",
        label: "History capacity",
        description: "Number of commands available for recall and suggestions in this terminal. Zero stops recording and clears the in-memory window. Increasing it can reload existing journal entries.",
        legacy: "RCRS_HISTORY_SIZE",
        variable: None,
        kind: Kind::HistoryCapacity,
    },
    Setting {
        id: "history.retention",
        group: "history",
        label: "Journal retention",
        description: "Shared disk journal limit. A reduction takes effect during later journal compaction and may discard old entries. This preference is shared by following terminals.",
        legacy: "RCRS_HISTORY_RETENTION (launch default)",
        variable: None,
        kind: Kind::HistoryRetention,
    },
    Setting {
        id: "history.persistence",
        group: "history",
        label: "History persistence",
        description: "Read and write the shared journal. Turning off keeps history in this terminal; enabling it again does not upload commands recorded in memory-only mode.",
        legacy: "RCRS_HISTORY_PERSIST",
        variable: None,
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
    Setting {
        id: "environment.path",
        group: "environment",
        label: "Command search path",
        description: "Ordered directories used to find external commands. Saving updates both path and child process PATH. Empty entries search the current directory.",
        legacy: "path / PATH",
        variable: Some(b"path"),
        kind: Kind::EnvironmentWords,
    },
    Setting {
        id: "environment.cdpath",
        group: "environment",
        label: "Directory search path",
        description: "Ordered directories searched by relative cd and pushd. An empty word represents the current directory. Unset uses the current directory.",
        legacy: "cdpath",
        variable: Some(b"cdpath"),
        kind: Kind::EnvironmentWords,
    },
    Setting {
        id: "environment.home",
        group: "environment",
        label: "Home for bare cd",
        description: "The rc home directory used by bare cd, prompt context and tilde expansion when HOME is empty or unset.",
        legacy: "home",
        variable: Some(b"home"),
        kind: Kind::EnvironmentWords,
    },
    Setting {
        id: "environment.exported-home",
        group: "environment",
        label: "Exported HOME",
        description: "The HOME value passed to child processes and preferred for native tilde expansion. Empty or unset falls back to rc home for tilde expansion.",
        legacy: "HOME",
        variable: Some(b"HOME"),
        kind: Kind::EnvironmentWords,
    },
    Setting {
        id: "environment.ifs",
        group: "environment",
        label: "Substitution separators",
        description: "Characters used to split command substitution output into words. Empty or unset disables splitting.",
        legacy: "ifs",
        variable: Some(b"ifs"),
        kind: Kind::EnvironmentWords,
    },
];

const LAUNCH_IDS: &[&str] = &[
    "system.dialect",
    "system.compatibility",
    "system.config-root",
    "system.state-root",
];

const BINDING_PREFIX: &str = "binding.";
const ABBREVIATION_PREFIX: &str = "abbreviation.";
const ABBREVIATIONS: &[u8] = b"rcrs_abbreviations";
const ENVIRONMENT_PREFIX: &str = "environment.";

fn environment_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('=')
        && !name.chars().any(char::is_control)
        && !name.bytes().all(|byte| byte.is_ascii_digit())
        && !matches!(
            name,
            "*" | "pid"
                | "apid"
                | "apids"
                | "status"
                | "bqstatus"
                | "space"
                | "tab"
                | "nl"
                | "cr"
                | "nul"
                | "defaultifs"
                | "rcrs_bindings"
                | "rcrs_abbreviations"
        )
}

fn colon_separated(name: &str) -> bool {
    matches!(
        name,
        "CDPATH"
            | "MANPATH"
            | "INFOPATH"
            | "FPATH"
            | "GOPATH"
            | "CLASSPATH"
            | "PYTHONPATH"
            | "PERL5LIB"
            | "RUBYLIB"
            | "PKG_CONFIG_PATH"
            | "PKG_CONFIG_LIBDIR"
            | "LIBRARY_PATH"
            | "LD_LIBRARY_PATH"
            | "DYLD_LIBRARY_PATH"
            | "DYLD_FALLBACK_LIBRARY_PATH"
            | "CPATH"
            | "C_INCLUDE_PATH"
            | "CPLUS_INCLUDE_PATH"
            | "XDG_DATA_DIRS"
            | "XDG_CONFIG_DIRS"
    )
}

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
    "menu.route.picker.preferences.binding-action",
    "menu.route.picker.preferences.provider",
];

pub(super) fn preference_ids() -> impl Iterator<Item = &'static str> {
    writable_preference_ids().chain(LAUNCH_IDS.iter().copied())
}

pub(super) fn preference_groups() -> impl Iterator<Item = &'static str> {
    [
        "appearance",
        "editor",
        "completion",
        "history",
        "navigation",
        "environment",
        "menu",
        "system",
        "bindings",
        "abbreviations",
    ]
    .into_iter()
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
    shell: &Shell,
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
        setting(id).map_or_else(
            |_| Vec::new(),
            |setting| setting.choices(shell, themes, menus),
        )
    } else {
        Vec::new()
    };
    let words = values
        .iter()
        .map(display)
        .filter(|word| !word.is_empty())
        .collect::<BTreeSet<_>>();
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
    if let Some(rest) = id.strip_prefix(BINDING_PREFIX) {
        let (map, keys) = rest.split_once('.').ok_or("expected binding.MAP.KEYS")?;
        let map = BindingMap::parse(OsStr::new(map))?;
        let canonical = Bindings::canonical_keys(keys)?;
        if canonical != keys {
            return Err(format!(
                "use the canonical preference ID binding.{}.{canonical}",
                map.name()
            ));
        }
        return Ok(Setting {
            id,
            group: "bindings",
            label: rest,
            legacy: "bind / rcrs_bindings",
            description: "Change this key sequence's command or inherit its legacy or preset binding.",
            variable: None,
            kind: Kind::Binding(map, keys),
        });
    }
    if let Some(trigger) = id.strip_prefix(ABBREVIATION_PREFIX) {
        if trigger.contains('\0')
            || rcrs::core::syntax::command_literal_at_end(
                trigger,
                trigger.len(),
                rcrs::core::Dialect::Plan9Port,
                true,
            ) != Some(0..trigger.len())
        {
            return Err(format!(
                "invalid abbreviation trigger {trigger:?}; expected a bare command word"
            ));
        }
        return Ok(Setting {
            id,
            group: "abbreviations",
            label: trigger,
            legacy: "rcrs_abbreviations",
            description: "Expand this command abbreviation into literal shell input.",
            variable: None,
            kind: Kind::Abbreviation(trigger),
        });
    }
    if let Some(setting) = SETTINGS.iter().find(|setting| setting.id == id).copied() {
        return Ok(setting);
    }
    if let Some(name) = id.strip_prefix(ENVIRONMENT_PREFIX) {
        if let Some(setting) = SETTINGS.iter().find(|setting| {
            setting.variable
                == Some(if name == "PATH" {
                    b"path"
                } else {
                    name.as_bytes()
                })
        }) {
            return Ok(*setting);
        }
        if !environment_name(name) {
            return Err(format!("{name:?} is not an editable environment variable"));
        }
        let delimited = colon_separated(name);
        return Ok(Setting {
            id,
            group: "environment",
            label: name,
            description: if delimited {
                "An ordered, colon-separated search list. Empty entries are preserved."
            } else {
                "Edit the literal rc variable. A single word is an ordinary environment string; multiple words form an rc list."
            },
            legacy: name,
            variable: Some(name.as_bytes()),
            kind: if delimited {
                Kind::DelimitedEnvironment
            } else {
                Kind::EnvironmentWords
            },
        });
    }
    Err(format!("unknown preference {id:?}; use config list"))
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

fn remove() -> Value {
    Value::Dict(vec![("remove".into(), Value::Bool(true))])
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    let Value::Dict(fields) = value else {
        return None;
    };
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn binding_value(command: &[OsString], chord: bool) -> Value {
    Value::Dict(vec![
        ("command".into(), words_value(command)),
        ("chord".into(), Value::Bool(chord)),
    ])
}

fn words_value(words: &[OsString]) -> Value {
    Value::Vector(
        words
            .iter()
            .map(|word| {
                word.to_str()
                    .map_or_else(|| Value::Bytes(word.as_bytes().to_vec()), string)
            })
            .collect(),
    )
}

fn value_words(value: &Value, allow_nul: bool) -> Result<Vec<OsString>, String> {
    let Value::Vector(words) = value else {
        return Err("expected a list of words".into());
    };
    words
        .iter()
        .map(|word| {
            let word = match word {
                Value::String(text) => OsString::from(text),
                Value::Bytes(bytes) => OsString::from_vec(bytes.clone()),
                _ => return Err("list entries must be words".into()),
            };
            if !allow_nul && word.as_bytes().contains(&0) {
                return Err("words cannot contain NUL".into());
            }
            Ok(word)
        })
        .collect()
}

fn binding_words(value: &Value) -> Result<Option<(Vec<OsString>, bool)>, String> {
    if is_inherit(value) {
        return Ok(None);
    }
    let Value::Dict(fields) = value else {
        return Err("expected a command vector and chord boolean, or inherit true".into());
    };
    let (Some(Value::Vector(command)), Some(Value::Bool(chord))) =
        (field(value, "command"), field(value, "chord"))
    else {
        return Err("expected a command vector and chord boolean, or inherit true".into());
    };
    if fields.len() != 2 {
        return Err("binding record expects exactly command and chord fields".into());
    }
    let command = command
        .iter()
        .map(|word| match word {
            Value::String(word) => Ok(OsString::from(word)),
            Value::Bytes(word) => Ok(OsString::from_vec(word.clone())),
            _ => Err("binding command arguments must be words"),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if command.first().is_none_or(|word| word.is_empty())
        || command.iter().any(|word| word.as_bytes().contains(&0))
    {
        return Err("binding needs a nonempty command and cannot contain NUL".into());
    }
    Ok(Some((command, *chord)))
}

fn abbreviation_value(shell: &Shell, trigger: &str) -> Value {
    shell
        .variable(ABBREVIATIONS)
        .and_then(|words| {
            words.as_chunks::<2>().0.iter().rev().find_map(|pair| {
                (pair[0] == trigger)
                    .then(|| pair[1].to_str())
                    .flatten()
                    .map(string)
            })
        })
        .unwrap_or_else(remove)
}

fn apply_abbreviation(shell: &mut Shell, trigger: &str, value: &Value) {
    let mut words = shell.variable(ABBREVIATIONS).unwrap_or_default();
    let tail = (words.len() % 2 == 1).then(|| words.pop().unwrap());
    if let Some(expansion) = text(value) {
        if let Some(pair) = words
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .rev()
            .find(|pair| pair[0] == trigger && pair[1].to_str().is_some())
        {
            pair[1] = expansion.into();
        } else {
            words.extend([trigger.into(), expansion.into()]);
        }
    } else {
        words = words
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|pair| pair[0] != trigger)
            .flat_map(|pair| pair.iter().cloned())
            .collect();
    }
    words.extend(tail);
    shell.set_variable_arguments(
        ABBREVIATIONS,
        Some(words.into_iter().map(Argument::Word).collect()),
    );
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
    if *value == remove() {
        return "(removed)".into();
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
    let state_root = env::var_os("XDG_STATE_HOME")
        .filter(|path| Path::new(path).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".local/state"))
        });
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
                shared_only: false,
                pending: None,
                legacy: legacy.into(),
                timing: "launch".into(),
                control: PreferenceControl::ReadOnly,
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
    fn control(&self) -> PreferenceControl {
        match self.kind {
            Kind::Theme => PreferenceControl::Choice {
                picker_context: "picker.preferences.theme",
                empty_label: None,
                preview: PreferencePreview::Theme,
                hint: None,
            },
            Kind::Route(_) => PreferenceControl::Choice {
                picker_context: "picker.preferences.menu",
                empty_label: None,
                preview: PreferencePreview::MenuRoute,
                hint: None,
            },
            Kind::PickerProvider => PreferenceControl::Choice {
                picker_context: "picker.preferences.provider",
                empty_label: Some("None (require explicit provider)"),
                preview: PreferencePreview::None,
                hint: None,
            },
            Kind::Enum(_) => PreferenceControl::Choice {
                picker_context: "picker.preferences.enum",
                empty_label: None,
                preview: match self.id {
                    "appearance.glyphs" => PreferencePreview::Theme,
                    "appearance.color" => PreferencePreview::Color,
                    _ => PreferencePreview::None,
                },
                hint: (self.id == "system.terminal-integration")
                    .then_some("Changes take effect at the next prompt boundary."),
            },
            Kind::Bool => PreferenceControl::Bool {
                hint: (self.id == "history.persistence")
                    .then_some("Off keeps commands in this terminal's memory."),
            },
            Kind::PositiveInteger => PreferenceControl::Text {
                value_kind: PreferenceTextKind::Number,
                hint: Some("milliseconds · positive integer"),
            },
            Kind::HistoryCapacity => PreferenceControl::Text {
                value_kind: PreferenceTextKind::Number,
                hint: Some("commands · 0 clears the local window and stops recording"),
            },
            Kind::HistoryRetention => PreferenceControl::Text {
                value_kind: PreferenceTextKind::Number,
                hint: Some("journal entries · later compaction may discard older commands"),
            },
            Kind::WordList => PreferenceControl::Words {
                kind: PreferenceWordKind::Prompt,
                escaped: false,
            },
            Kind::ExternalEditor => PreferenceControl::Words {
                kind: PreferenceWordKind::Command,
                escaped: false,
            },
            Kind::TrustedDirectories => PreferenceControl::Words {
                kind: PreferenceWordKind::Directories,
                escaped: false,
            },
            Kind::EnvironmentWords => PreferenceControl::Words {
                kind: PreferenceWordKind::Environment,
                escaped: self.id == "environment.ifs",
            },
            Kind::DelimitedEnvironment => PreferenceControl::Words {
                kind: PreferenceWordKind::Environment,
                escaped: false,
            },
            Kind::Binding(map, _) => PreferenceControl::Binding { map },
            Kind::Abbreviation(_) => PreferenceControl::Abbreviation,
        }
    }

    fn effects(&self) -> PreferenceEffects {
        match self.kind {
            Kind::Theme | Kind::WordList => PreferenceEffects {
                prompt: true,
                ..PreferenceEffects::NONE
            },
            Kind::Enum(_) => match self.id {
                "appearance.glyphs" | "appearance.color" | "system.terminal-integration" => {
                    PreferenceEffects {
                        prompt: true,
                        ..PreferenceEffects::NONE
                    }
                }
                "editor.keymap" => PreferenceEffects {
                    keymap: true,
                    prompt: true,
                    ..PreferenceEffects::NONE
                },
                "completion.matching" | "completion.option-prefix" => PreferenceEffects {
                    completion: true,
                    ..PreferenceEffects::NONE
                },
                _ => PreferenceEffects {
                    editor: true,
                    ..PreferenceEffects::NONE
                },
            },
            Kind::Binding(_, _) => PreferenceEffects {
                bindings: true,
                ..PreferenceEffects::NONE
            },
            Kind::TrustedDirectories => PreferenceEffects {
                completion: true,
                ..PreferenceEffects::NONE
            },
            Kind::Route(_) | Kind::PickerProvider => PreferenceEffects {
                menus: true,
                ..PreferenceEffects::NONE
            },
            Kind::EnvironmentWords | Kind::DelimitedEnvironment => PreferenceEffects {
                environment: true,
                ..PreferenceEffects::NONE
            },
            Kind::HistoryCapacity | Kind::HistoryRetention => PreferenceEffects {
                history: true,
                ..PreferenceEffects::NONE
            },
            Kind::Bool => match self.id {
                "history.private" | "history.persistence" => PreferenceEffects {
                    history: true,
                    ..PreferenceEffects::NONE
                },
                _ => PreferenceEffects {
                    editor: true,
                    ..PreferenceEffects::NONE
                },
            },
            Kind::PositiveInteger | Kind::ExternalEditor | Kind::Abbreviation(_) => {
                PreferenceEffects {
                    editor: true,
                    ..PreferenceEffects::NONE
                }
            }
        }
    }

    fn word_list(&self) -> bool {
        matches!(
            self.kind,
            Kind::WordList
                | Kind::TrustedDirectories
                | Kind::EnvironmentWords
                | Kind::DelimitedEnvironment
                | Kind::ExternalEditor
        )
    }

    fn session_policy(&self) -> bool {
        matches!(
            self.id,
            "history.capacity"
                | "history.retention"
                | "history.persistence"
                | "appearance.color"
                | "system.terminal-integration"
        )
    }

    fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Theme | Kind::Enum(_) | Kind::Route(_) => "enum",
            Kind::Bool => "boolean",
            Kind::PositiveInteger | Kind::HistoryCapacity | Kind::HistoryRetention => "integer",
            Kind::Binding(_, _) => "binding",
            Kind::Abbreviation(_) => "string",
            Kind::WordList
            | Kind::TrustedDirectories
            | Kind::EnvironmentWords
            | Kind::DelimitedEnvironment
            | Kind::ExternalEditor => "words",
            Kind::PickerProvider => "enum",
        }
    }

    fn choices(&self, shell: &Shell, themes: &ThemeManager, menus: &MenuRegistry) -> Vec<Value> {
        match self.kind {
            Kind::Theme => themes.names().map(string).collect(),
            Kind::Route(_) => std::iter::once(inherit())
                .chain(menus.frontend_names().map(string))
                .collect(),
            Kind::Enum(choices) => choices.iter().map(|choice| string(choice)).collect(),
            Kind::Bool => vec![Value::Bool(false), Value::Bool(true)],
            Kind::PickerProvider => std::iter::once("")
                .chain(
                    shell
                        .functions()
                        .filter_map(|name| std::str::from_utf8(name).ok()),
                )
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(string)
                .collect(),
            Kind::PositiveInteger
            | Kind::HistoryCapacity
            | Kind::HistoryRetention
            | Kind::Binding(_, _)
            | Kind::Abbreviation(_)
            | Kind::WordList
            | Kind::TrustedDirectories
            | Kind::EnvironmentWords
            | Kind::DelimitedEnvironment
            | Kind::ExternalEditor => Vec::new(),
        }
    }

    fn read(
        &self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
        menus: &MenuRegistry,
        bindings: &Bindings,
    ) -> Value {
        match self.kind {
            Kind::Binding(map, keys) => {
                return bindings
                    .explicit_binding(map, keys)
                    .expect("registered key sequence")
                    .map_or_else(inherit, |(command, chord)| binding_value(&command, chord));
            }
            Kind::Abbreviation(trigger) => return abbreviation_value(shell, trigger),
            Kind::DelimitedEnvironment => {
                return shell
                    .variable(self.variable.expect("environment variable"))
                    .map_or_else(inherit, |words| {
                        if let [word] = words.as_slice() {
                            words_value(
                                &word
                                    .as_bytes()
                                    .split(|byte| *byte == b':')
                                    .map(|part| OsString::from_vec(part.to_vec()))
                                    .collect::<Vec<_>>(),
                            )
                        } else {
                            words_value(&words)
                        }
                    });
            }
            Kind::TrustedDirectories => {
                return words_value(
                    &completions
                        .trusted_directories()
                        .iter()
                        .map(|path| path.as_os_str().to_owned())
                        .collect::<Vec<_>>(),
                );
            }
            Kind::WordList | Kind::EnvironmentWords | Kind::ExternalEditor => {
                return shell
                    .variable(self.variable.expect("word list variable"))
                    .map_or_else(inherit, |words| words_value(&words));
            }
            Kind::PickerProvider => {
                return shell
                    .variable(b"rcrs_picker_provider")
                    .and_then(|words| match words.as_slice() {
                        [name] => name.to_str().map(string),
                        _ => None,
                    })
                    .unwrap_or_else(|| string(""));
            }
            _ => {}
        }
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
            "appearance.color" | "system.terminal-integration" => string("auto"),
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
            "history.capacity" => Value::Number(super::history_capacity(shell).to_string()),
            "history.retention" => {
                Value::Number(rcrs::history::HistoryConfig::startup_retention().to_string())
            }
            "history.persistence" => Value::Bool(super::history_persistence(shell)),
            "navigation.autocd" => Value::Bool(shell.autocd_enabled()),
            _ => unreachable!("registered preference"),
        }
    }

    fn effective(
        &self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
        menus: &MenuRegistry,
        bindings: &Bindings,
    ) -> Value {
        match self.kind {
            Kind::ExternalEditor => {
                return words_value(&super::buffer_editor::editor_command(shell));
            }
            Kind::WordList => return words_value(&super::prompt_words(shell)),
            _ => {}
        }
        if let Kind::Binding(map, keys) = self.kind
            && let Ok(description) = bindings.describe(map, OsStr::new(keys))
            && let Some(Value::Vector(command)) = field(&description, "command")
        {
            return Value::Dict(vec![
                ("command".into(), Value::Vector(command.clone())),
                (
                    "chord".into(),
                    Value::Bool(field(&description, "kind").and_then(text) == Some("chord")),
                ),
            ]);
        }
        self.read(shell, themes, completions, menus, bindings)
    }

    fn validate(&self, value: &Value) -> Result<(), String> {
        if let Kind::Binding(_, _) = self.kind {
            return binding_words(value)
                .map(|_| ())
                .map_err(|error| format!("{}: {error}", self.id));
        }
        if self.word_list() {
            if is_inherit(value) {
                return Ok(());
            }
            let words = value_words(value, self.id == "environment.ifs")
                .map_err(|error| format!("{}: {error}", self.id))?;
            if matches!(self.kind, Kind::TrustedDirectories)
                && words.iter().any(|word| {
                    let path = Path::new(word);
                    !path.is_absolute()
                        || path
                            .components()
                            .any(|component| matches!(component, std::path::Component::ParentDir))
                })
            {
                return Err("trusted completion directories must be absolute paths".into());
            }
            if matches!(self.kind, Kind::ExternalEditor)
                && words.first().is_some_and(|word| word.is_empty())
            {
                return Err(
                    "External editor command must be nonempty, or use an empty list to inherit"
                        .into(),
                );
            }
            if matches!(self.id, "environment.home" | "environment.exported-home")
                && words.len() > 1
            {
                return Err(format!(
                    "{} expects a single directory, an empty list, or inherit",
                    self.id
                ));
            }
            if matches!(self.kind, Kind::DelimitedEnvironment)
                && words.iter().any(|word| word.as_bytes().contains(&b':'))
            {
                return Err(format!(
                    "{} expects separate list entries without colons",
                    self.id
                ));
            }
            return Ok(());
        }
        let valid = match self.kind {
            Kind::Theme => text(value).is_some_and(ThemeManager::valid_name),
            Kind::Route(_) => {
                is_inherit(value)
                    || text(value).is_some_and(|name| !name.is_empty() && !name.contains('\0'))
            }
            Kind::Enum(choices) => text(value).is_some_and(|name| choices.contains(&name)),
            Kind::Bool => matches!(value, Value::Bool(_)),
            Kind::Binding(_, _) => unreachable!(),
            Kind::WordList
            | Kind::TrustedDirectories
            | Kind::EnvironmentWords
            | Kind::DelimitedEnvironment
            | Kind::ExternalEditor => unreachable!(),
            Kind::PickerProvider => text(value).is_some_and(|word| !word.contains('\0')),
            Kind::Abbreviation(_) => {
                *value == remove() || text(value).is_some_and(|word| !word.contains('\0'))
            }
            Kind::PositiveInteger => {
                matches!(value, Value::Number(number) if number.parse::<u32>().is_ok_and(|n| n > 0))
            }
            Kind::HistoryCapacity => {
                matches!(value, Value::Number(number) if number.parse::<usize>().is_ok())
            }
            Kind::HistoryRetention => {
                matches!(value, Value::Number(number) if number.parse::<usize>().is_ok_and(|n| n > 0))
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
            Kind::HistoryCapacity => format!("a nonnegative integer (at most {})", usize::MAX),
            Kind::HistoryRetention => format!("a positive integer (at most {})", usize::MAX),
            Kind::Binding(_, _) => unreachable!(),
            Kind::WordList
            | Kind::TrustedDirectories
            | Kind::EnvironmentWords
            | Kind::DelimitedEnvironment
            | Kind::ExternalEditor => unreachable!(),
            Kind::PickerProvider => "a provider function name or an empty string".into(),
            Kind::Abbreviation(_) => "literal UTF-8 expansion or remove true".into(),
        };
        Err(format!("{} expects {expected}", self.id))
    }

    fn pending(
        &self,
        value: &Value,
        shell: &Shell,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> Option<String> {
        if self.group == "environment"
            && let Some(name) = self.variable
            && shell.variable(name).is_none()
            && shell.variable_arguments(name).is_some()
        {
            return Some(format!(
                "{} currently contains structured shell data; assign ordinary words to edit it as an environment variable",
                self.id
            ));
        }
        if self.id == "history.persistence"
            && *value == Value::Bool(true)
            && rcrs::history::HistoryConfig::journal_path().is_none()
        {
            return Some("history.persistence: no state directory is available".into());
        }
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
        if matches!(self.kind, Kind::PickerProvider) {
            let name = text(value)?;
            if !name.is_empty()
                && !shell
                    .functions()
                    .any(|function| function == name.as_bytes())
            {
                return Some(format!(
                    "{}: provider function {name:?} is unavailable in this session",
                    self.id
                ));
            }
        }
        if matches!(self.kind, Kind::ExternalEditor) {
            return self.pending_editor(value, shell, None);
        }
        None
    }

    fn pending_editor(
        &self,
        value: &Value,
        shell: &Shell,
        search_path: Option<&[OsString]>,
    ) -> Option<String> {
        let words = value_words(value, false).ok()?;
        let command = words.first()?;
        let available = match search_path {
            Some(path) => shell
                .command_paths_with_search_path(command.as_bytes(), path)
                .next()
                .is_some(),
            None => shell.command_paths(command.as_bytes()).next().is_some(),
        };
        (!available).then(|| {
            format!(
                "{}: editor {:?} is unavailable in this session",
                self.id, command
            )
        })
    }

    fn parse_argument(&self, argument: &Argument) -> Result<Value, String> {
        let value = match argument {
            Argument::Value(value)
                if (matches!(self.kind, Kind::Route(_) | Kind::Binding(_, _))
                    || self.word_list())
                    && inherit_flag(value).is_some_and(|flag| text(flag) == Some("true")) =>
            {
                inherit()
            }
            Argument::Value(value) => value.clone(),
            Argument::Word(word) if self.word_list() => {
                if word == "inherit" {
                    inherit()
                } else if matches!(self.kind, Kind::DelimitedEnvironment) {
                    words_value(
                        &word
                            .as_bytes()
                            .split(|byte| *byte == b':')
                            .map(|part| OsString::from_vec(part.to_vec()))
                            .collect::<Vec<_>>(),
                    )
                } else {
                    words_value(std::slice::from_ref(word))
                }
            }
            Argument::Word(word) => {
                let word = word
                    .to_str()
                    .ok_or_else(|| format!("{}: expected UTF-8 value", self.id))?;
                match self.kind {
                    Kind::Route(_) | Kind::Binding(_, _) if word == "inherit" => inherit(),
                    Kind::Route(_) | Kind::Theme | Kind::Enum(_) => string(word),
                    Kind::Bool if matches!(word, "true" | "1") => Value::Bool(true),
                    Kind::Bool if matches!(word, "false" | "0") => Value::Bool(false),
                    Kind::PositiveInteger => word
                        .parse::<u32>()
                        .map(|number| Value::Number(number.to_string()))
                        .unwrap_or_else(|_| string(word)),
                    Kind::HistoryCapacity | Kind::HistoryRetention => word
                        .parse::<usize>()
                        .map(|number| Value::Number(number.to_string()))
                        .unwrap_or_else(|_| string(word)),
                    _ => string(word),
                }
            }
        };
        let value = match self.kind {
            Kind::WordList
            | Kind::TrustedDirectories
            | Kind::EnvironmentWords
            | Kind::DelimitedEnvironment
            | Kind::ExternalEditor
                if matches!(value, Value::String(_) | Value::Bytes(_)) =>
            {
                Value::Vector(vec![value])
            }
            Kind::Binding(_, _) if !is_inherit(&value) => {
                // Shell dictionary expressions project ordinary words into
                // strings and single-item lists into one word.
                match (field(&value, "command"), field(&value, "chord")) {
                    (Some(command), Some(chord)) if matches!(&value, Value::Dict(fields) if fields.len() == 2) =>
                    {
                        let command = match command {
                            Value::String(_) | Value::Bytes(_) => {
                                Value::Vector(vec![command.clone()])
                            }
                            _ => command.clone(),
                        };
                        let chord = match text(chord) {
                            Some("true") => Value::Bool(true),
                            Some("false") => Value::Bool(false),
                            _ => chord.clone(),
                        };
                        Value::Dict(vec![("command".into(), command), ("chord".into(), chord)])
                    }
                    _ => value,
                }
            }
            Kind::Abbreviation(_)
                if matches!(&value, Value::Dict(fields) if fields.len() == 1)
                    && field(&value, "remove").and_then(text) == Some("true") =>
            {
                remove()
            }
            _ => value,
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
        if let Kind::Abbreviation(trigger) = self.kind {
            apply_abbreviation(shell, trigger, value);
            return;
        }
        if let Kind::Route(context) = self.kind {
            menus
                .set_route(context, text(value))
                .expect("available route selection");
            return;
        }
        if let Some(name) = self.variable {
            if self.word_list() {
                let arguments = if is_inherit(value) {
                    None
                } else {
                    let mut words =
                        value_words(value, self.id == "environment.ifs").expect("validated words");
                    if matches!(self.kind, Kind::DelimitedEnvironment) && !words.is_empty() {
                        words = vec![OsString::from_vec(
                            words
                                .iter()
                                .map(|word| word.as_bytes())
                                .collect::<Vec<_>>()
                                .join(&b':'),
                        )];
                    }
                    Some(words.into_iter().map(Argument::Word).collect())
                };
                if name == b"path" && arguments.is_none() {
                    shell.set_variable_arguments(b"PATH", None);
                }
                shell.set_variable_arguments(name, arguments);
                return;
            }
            if matches!(self.kind, Kind::PickerProvider) && text(value) == Some("") {
                shell.set_variable_arguments(name, Some(Vec::new()));
                return;
            }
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
            "completion.trusted-directories" => {
                let directories = if is_inherit(value) {
                    Vec::new()
                } else {
                    value_words(value, false)
                        .expect("validated trust list")
                        .into_iter()
                        .map(PathBuf::from)
                        .collect()
                };
                completions.set_trusted_directories(directories);
            }
            _ => unreachable!("registered adapter"),
        }
    }
}

fn validate_profile(profile: &Profile) -> Result<(), String> {
    for (id, value) in &profile.values {
        if id.starts_with(ROUTE_PREFIX)
            || id.starts_with(BINDING_PREFIX)
            || id.starts_with(ABBREVIATION_PREFIX)
        {
            setting(id)?.validate(value)?;
        } else if id.starts_with(ENVIRONMENT_PREFIX) {
            let preference = setting(id)?;
            if preference.id != id {
                return Err(format!("use the canonical preference ID {}", preference.id));
            }
            preference.validate(value)?;
        } else if let Ok(setting) = setting(id) {
            setting.validate(value)?;
        }
    }
    Ok(())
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

    fn description(
        &self,
        preference: &Setting<'_>,
        shell: &Shell,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> String {
        let mut description = preference.description.to_owned();
        if preference.id == "appearance.color" {
            description.push_str(&format!(
                " Resolved colors: {}.",
                self.capabilities.colors(self.color_policy()).name()
            ));
        }
        if preference.id == "system.terminal-integration" {
            let enabled = self.capabilities.integration(self.integration_policy());
            description.push_str(if !self.capabilities.supports_integration() {
                " Ghostty integration was not detected in this terminal."
            } else if enabled {
                " Enabled at the next prompt."
            } else {
                " Disabled at the next prompt."
            });
        }
        if let Kind::Route(context) = preference.kind {
            let resolved = menus.resolve(context);
            if let Some(route) = resolved.route {
                let id = format!("{ROUTE_PREFIX}{route}");
                let source = self.states.get(&id).map_or("local", |state| {
                    let route_setting = setting(&id).expect("registered route");
                    state.source_name(&route_setting, shell, themes, menus)
                });
                description.push_str(&format!(
                    " Effective frontend: {} via {} ({}).",
                    resolved.name, route, source
                ));
            } else {
                description.push_str(" Effective frontend: stock (default).");
            }
        }
        if let Kind::Binding(map, keys) = preference.kind {
            let bindings = self.keys.bindings.borrow();
            if let Ok(record) = bindings.describe(map, OsStr::new(keys)) {
                let source = field(&record, "source")
                    .and_then(text)
                    .unwrap_or("inherited");
                let kind = field(&record, "kind").and_then(text).unwrap_or("binding");
                if let Some(Value::Vector(command)) = field(&record, "command") {
                    let command = command.iter().map(display).collect::<Vec<_>>().join(" ");
                    description.push_str(&format!(" Effective {kind}: {command} ({source})."));
                } else {
                    description.push_str(&format!(" Effective behavior: {kind} ({source})."));
                }
            } else {
                description.push_str(" No binding is currently assigned.");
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
                string(&self.description(setting, shell, themes, menus)),
            ),
            ("type".into(), string(setting.type_name())),
            (
                "choices".into(),
                Value::Vector(setting.choices(shell, themes, menus)),
            ),
            ("startup".into(), state.startup.displayed().clone()),
            ("saved".into(), optional(state.saved.as_ref())),
            ("local".into(), optional(state.local.as_ref())),
            (
                "effective".into(),
                self.effective(
                    setting,
                    shell,
                    themes,
                    completions,
                    menus,
                    &self.keys.bindings.borrow(),
                ),
            ),
            (
                "source".into(),
                string(state.source_name(setting, shell, themes, menus)),
            ),
            ("timing".into(), string("live")),
            (
                "writable".into(),
                Value::Bool(!matches!(setting.kind, Kind::HistoryRetention) || self.path.is_some()),
            ),
            (
                "shared-only".into(),
                Value::Bool(matches!(setting.kind, Kind::HistoryRetention)),
            ),
            ("legacy".into(), string(setting.legacy)),
            (
                "pending".into(),
                self.pending_reason(setting, shell, themes, menus)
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
        if setting.id == "appearance.color" {
            fields.push((
                "resolved".into(),
                string(self.capabilities.colors(self.color_policy()).name()),
            ));
        }
        if setting.id == "system.terminal-integration" {
            fields.push((
                "resolved".into(),
                Value::Bool(self.capabilities.integration(self.integration_policy())),
            ));
        }
        if matches!(setting.kind, Kind::DelimitedEnvironment) {
            fields.push(("delimiter".into(), string(":")));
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
                if settings.is_empty()
                    && launch.is_empty()
                    && !matches!(group, Some("bindings" | "abbreviations"))
                {
                    return Err(format!(
                        "unknown preference group {:?}",
                        group.unwrap_or_default()
                    ));
                }
                let menus = &*self.menus.borrow();
                let mut lines = String::new();
                for setting in &settings {
                    let state = &self.states[setting.id];
                    let effective = self.effective(
                        setting,
                        shell,
                        themes,
                        completions,
                        menus,
                        &self.keys.bindings.borrow(),
                    );
                    lines.push_str(&format!(
                        "{}  {}  ({}, {}, live)\n",
                        setting.id,
                        display(&effective),
                        state.source_name(setting, shell, themes, menus),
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
                Self::ensure_dynamic(&mut self.states, setting.id);
                let menus = &*self.menus.borrow();
                let state = &self.states[setting.id];
                let effective = self.effective(
                    &setting,
                    shell,
                    themes,
                    completions,
                    menus,
                    &self.keys.bindings.borrow(),
                );
                let show =
                    |value: Option<&Value>| value.map(display).unwrap_or_else(|| "(none)".into());
                let mut output = format!(
                    "{} — {}\n{}\nEffective: {} ({})\nStartup: {}\nSaved: {}\nLocal: {}\nType: {}\nTiming: live\nControl: {}\n",
                    setting.id,
                    setting.label,
                    self.description(&setting, shell, themes, menus),
                    display(&effective),
                    state.source_name(&setting, shell, themes, menus),
                    display(state.startup.displayed()),
                    show(state.saved.as_ref()),
                    show(state.local.as_ref()),
                    setting.type_name(),
                    setting.legacy,
                );
                let choices = setting.choices(shell, themes, menus);
                if !choices.is_empty() {
                    output.push_str(&format!(
                        "Choices: {}\n",
                        choices.iter().map(display).collect::<Vec<_>>().join(", ")
                    ));
                }
                if let Some(reason) = self.pending_reason(&setting, shell, themes, menus) {
                    output.push_str(&format!("Pending: {reason}\n"));
                }
                Ok(Some((
                    self.record(&setting, shell, themes, completions),
                    output,
                )))
            }
            "set" | "try" if args.len() >= 3 => {
                let setting = setting(word(1).ok_or_else(usage)?)?;
                let value = match &args[2..] {
                    [argument] => setting.parse_argument(argument)?,
                    arguments if setting.word_list() => {
                        let words = arguments
                            .iter()
                            .map(|argument| match argument {
                                Argument::Word(word) => Ok(word.clone()),
                                _ => Err("expected separate literal words"),
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        let value = words_value(&words);
                        setting.validate(&value)?;
                        value
                    }
                    _ => return Err(usage()),
                };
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
                self.retry_history = true;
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
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture {
        directory: PathBuf,
        shell: Shell,
        themes: ThemeManager,
        completions: Registry,
        menus: Rc<RefCell<MenuRegistry>>,
        keys: Rc<KeymapConfig>,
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
                if let Some(name) = setting.variable
                    && !matches!(setting.kind, Kind::EnvironmentWords)
                {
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
                keys: Rc::new(KeymapConfig::default()),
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
                Rc::clone(&self.keys),
            )
        }

        fn refresh(
            &mut self,
            prefs: &mut Preferences,
        ) -> Result<PreferenceEffects, PreferenceError> {
            prefs.refresh(
                &mut self.shell,
                &mut self.themes,
                &mut self.completions,
                true,
            )
        }

        fn edit(
            &mut self,
            prefs: &mut Preferences,
            change: PreferenceEdit,
        ) -> Result<PreferenceEffects, PreferenceError> {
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
    fn completion_trust_persists_canonical_directories_and_resets_to_empty() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize("");
        let trusted = fixture.directory.join("trusted");
        let alias = fixture.directory.join("alias");
        fs::create_dir(&trusted).unwrap();
        std::os::unix::fs::symlink(&trusted, &alias).unwrap();
        let id = "completion.trusted-directories";
        let value = words_value(&[alias.into_os_string()]);
        assert!(fixture.completions.trusted_directories().is_empty());
        fixture
            .edit(&mut prefs, PreferenceEdit::Set(id.into(), value, None))
            .unwrap();
        let path = trusted.canonicalize().unwrap();
        assert_eq!(fixture.completions.trusted_directories(), &[path.clone()]);
        let source = fs::read_to_string(fixture.path()).unwrap();
        let profile = parse_profile(source.as_bytes(), fixture.shell.dialect()).unwrap();
        assert_eq!(
            profile.values.get(id),
            Some(&words_value(&[path.clone().into_os_string()]))
        );
        fixture.completions.set_trusted_directories(Vec::new());
        let mut prefs = fixture.initialize(&source);
        assert_eq!(fixture.completions.trusted_directories(), &[path]);
        let previous = profile.values.get(id).cloned();
        fixture
            .edit(&mut prefs, PreferenceEdit::Reset(id.into(), previous))
            .unwrap();
        assert!(fixture.completions.trusted_directories().is_empty());
    }

    #[test]
    fn nonregular_profile_and_failed_save_retain_accepted_preferences() {
        let mut fixture = Fixture::new();
        let mut prefs =
            fixture.initialize("config preferences {{ version: 2, 'appearance.color': ansi16 }}\n");
        let mut independent = Fixture::new();
        let mut independent_prefs = independent.initialize("");
        let original = fs::read(fixture.path()).unwrap();

        // An invalid adjacent lock makes publication fail even for a privileged
        // test runner, without changing the underlying rc file.
        let lock = fixture.directory.join(".rc.preferences.lock");
        fs::create_dir(&lock).unwrap();
        assert!(
            fixture
                .edit(
                    &mut prefs,
                    PreferenceEdit::Batch(vec![
                        PreferenceEdit::Set(
                            "appearance.color".into(),
                            string("truecolor"),
                            Some(string("ansi16"))
                        ),
                        PreferenceEdit::Try("history.private".into(), Value::Bool(true)),
                    ])
                )
                .is_err()
        );
        assert_eq!(fs::read(fixture.path()).unwrap(), original);
        assert_eq!(prefs.color_policy(), "ansi16");
        assert_ne!(
            fixture.shell.variable(b"rcrs_history_private"),
            Some(vec!["1".into()])
        );
        fs::remove_dir(lock).unwrap();

        fs::remove_file(fixture.path()).unwrap();
        let path = std::ffi::CString::new(fixture.path().as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let error = fixture.refresh(&mut prefs).unwrap_err();
        assert!(error.message.contains("expected an rc file"));
        assert_eq!(prefs.color_policy(), "ansi16");
        assert!(!prefs.valid_revision());

        fs::remove_file(fixture.path()).unwrap();
        fixture.write("config preferences {{ version: 2, 'appearance.color': truecolor }}\n");
        fixture.refresh(&mut prefs).unwrap();
        independent.refresh(&mut independent_prefs).unwrap();
        assert_eq!(prefs.color_policy(), "truecolor");
        assert!(prefs.valid_revision());
        assert_eq!(independent_prefs.color_policy(), "auto");

        fs::remove_file(fixture.path()).unwrap();
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(prefs.color_policy(), "auto");
        assert!(prefs.valid_revision());
    }

    #[test]
    fn arbitrary_environment_variables_are_discovered_saved_and_reset_independently() {
        let mut fixture = Fixture::new();
        fixture.shell.run(b"PREFS_TEST_SCALAR='initial value'; MANPATH='/first::/last'; PREFS_TEST_LIST=(one 'two words')").unwrap();
        let mut prefs = fixture.initialize("");
        let words = |items: &[&str]| Value::Vector(items.iter().map(|word| string(word)).collect());
        let scalar = "environment.PREFS_TEST_SCALAR";
        let added = "environment.PREFS_TEST_ADDED";
        let manpath = "environment.MANPATH";
        assert_eq!(
            prefs.states[scalar].startup.effective,
            words(&["initial value"])
        );
        assert_eq!(
            prefs.states[manpath].startup.effective,
            words(&["/first", "", "/last"])
        );
        assert_eq!(
            prefs.states["environment.PREFS_TEST_LIST"]
                .startup
                .effective,
            words(&["one", "two words"])
        );
        assert_eq!(setting("environment.PATH").unwrap().id, "environment.path");
        assert_eq!(
            setting("environment.HOME").unwrap().id,
            "environment.exported-home"
        );
        assert_eq!(
            setting("environment.VISUAL").unwrap().id,
            "editor.external-command"
        );
        assert!(setting("environment.status").is_err());
        assert!(setting("environment.nl").is_err());
        let list = setting(manpath)
            .unwrap()
            .parse_argument(&Argument::Word("/new::/other".into()))
            .unwrap();
        assert_eq!(list, words(&["/new", "", "/other"]));
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set(scalar.into(), words(&["saved value"]), None),
                    PreferenceEdit::Set(added.into(), words(&["literal; no execution"]), None),
                    PreferenceEdit::Set(manpath.into(), list.clone(), None),
                ]),
            )
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"MANPATH").unwrap(),
            ["/new::/other"]
        );
        assert_eq!(
            fixture.shell.variable(b"PREFS_TEST_ADDED").unwrap(),
            ["literal; no execution"]
        );
        let mut second = Fixture::new();
        second
            .shell
            .run(b"PREFS_TEST_SCALAR='other baseline'")
            .unwrap();
        let mut other = second.initialize(&fs::read_to_string(fixture.path()).unwrap());
        assert_eq!(
            second.shell.variable(b"PREFS_TEST_SCALAR").unwrap(),
            ["saved value"]
        );
        assert_eq!(second.shell.variable(b"MANPATH").unwrap(), ["/new::/other"]);
        second
            .shell
            .run(b"PREFS_TEST_SCALAR='local override'")
            .unwrap();
        second.refresh(&mut other).unwrap();
        assert_eq!(other.states[scalar].local, Some(words(&["local override"])));
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Reset(scalar.into(), Some(words(&["saved value"]))),
                    PreferenceEdit::Reset(added.into(), Some(words(&["literal; no execution"]))),
                    PreferenceEdit::Reset(manpath.into(), Some(list)),
                ]),
            )
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"MANPATH").unwrap(),
            ["/first::/last"]
        );
        assert_eq!(fixture.shell.variable(b"PREFS_TEST_ADDED"), None);
        second.write(&fs::read_to_string(fixture.path()).unwrap());
        second.refresh(&mut other).unwrap();
        assert_eq!(
            second.shell.variable(b"PREFS_TEST_SCALAR").unwrap(),
            ["local override"]
        );
        assert_eq!(second.shell.variable(b"PREFS_TEST_ADDED"), None);
        second
            .edit(&mut other, PreferenceEdit::Follow(scalar.into()))
            .unwrap();
        assert_eq!(
            second.shell.variable(b"PREFS_TEST_SCALAR").unwrap(),
            ["other baseline"]
        );

        second.shell.run(b"PREFS_TEST_LATE=local").unwrap();
        second.refresh(&mut other).unwrap();
        assert_eq!(
            other.states["environment.PREFS_TEST_LATE"].local,
            Some(words(&["local"]))
        );
        second
            .edit(
                &mut other,
                PreferenceEdit::Follow("environment.PREFS_TEST_LATE".into()),
            )
            .unwrap();
        assert_eq!(second.shell.variable(b"PREFS_TEST_LATE"), None);
    }

    #[test]
    fn environment_preferences_preserve_per_terminal_baselines_aliases_and_empty_lists() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .run(b"path=(/bin '/old path'); home=/rc-home; HOME=/exported; cdpath=(); ifs=(,:)")
            .unwrap();
        // An inherited shell can have a search path without an exported PATH.
        fixture.shell.set_variable_arguments(b"PATH", None);
        let mut prefs = fixture.initialize("");
        let path = "environment.path";
        let cdpath = "environment.cdpath";
        let words = |items: &[&str]| Value::Vector(items.iter().map(|item| string(item)).collect());
        let replacement = words(&["/usr/bin", "/new path", ""]);
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set(path.into(), replacement.clone(), None),
                    PreferenceEdit::Set(cdpath.into(), words(&["", "/elsewhere"]), None),
                    PreferenceEdit::Try("environment.home".into(), words(&["/new-home"])),
                    PreferenceEdit::Try("environment.ifs".into(), words(&[",", ":"])),
                ]),
            )
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"path").unwrap(),
            ["/usr/bin", "/new path", ""]
        );
        assert_eq!(
            fixture.shell.variable(b"PATH").unwrap(),
            ["/usr/bin:/new path:"]
        );
        assert_eq!(
            fixture.shell.variable(b"cdpath").unwrap(),
            ["", "/elsewhere"]
        );
        assert_eq!(fixture.shell.variable(b"home").unwrap(), ["/new-home"]);
        assert_eq!(fixture.shell.variable(b"HOME").unwrap(), ["/exported"]);
        assert_eq!(fixture.shell.variable(b"ifs").unwrap(), [",", ":"]);

        let mut other = Fixture::new();
        other
            .shell
            .run(b"path=/other; cdpath=/other-directory")
            .unwrap();
        let mut other_prefs = other.initialize(&fs::read_to_string(fixture.path()).unwrap());
        other.shell.run(b"PATH='/local one:/local two'").unwrap();
        other.refresh(&mut other_prefs).unwrap();
        assert_eq!(
            other_prefs.states[path].local,
            Some(words(&["/local one", "/local two"]))
        );
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Reset(path.into(), Some(replacement)),
            )
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"path").unwrap(),
            ["/bin", "/old path"]
        );
        assert_eq!(fixture.shell.variable(b"PATH"), None);
        other.write(&fs::read_to_string(fixture.path()).unwrap());
        other.refresh(&mut other_prefs).unwrap();
        assert_eq!(
            other.shell.variable(b"path").unwrap(),
            ["/local one", "/local two"]
        );
        other
            .edit(&mut other_prefs, PreferenceEdit::Follow(path.into()))
            .unwrap();
        assert_eq!(other.shell.variable(b"path").unwrap(), ["/other"]);
        assert_eq!(other.shell.variable(b"PATH").unwrap(), ["/other"]);

        fixture
            .edit(&mut prefs, PreferenceEdit::Try(path.into(), inherit()))
            .unwrap();
        assert_eq!(fixture.shell.variable(b"path"), None);
        assert_eq!(fixture.shell.variable(b"PATH"), None);
        fixture
            .edit(&mut prefs, PreferenceEdit::Follow(path.into()))
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"path").unwrap(),
            ["/bin", "/old path"]
        );
        fixture
            .edit(&mut prefs, PreferenceEdit::Try(cdpath.into(), words(&[])))
            .unwrap();
        assert_eq!(fixture.shell.variable(b"cdpath"), Some(Vec::new()));
        fixture
            .edit(&mut prefs, PreferenceEdit::Try(cdpath.into(), inherit()))
            .unwrap();
        assert_eq!(fixture.shell.variable(b"cdpath"), None);
        assert!(
            fixture
                .edit(
                    &mut prefs,
                    PreferenceEdit::Try(
                        "environment.exported-home".into(),
                        words(&["/one", "/two"])
                    )
                )
                .is_err()
        );
        assert_eq!(fixture.shell.variable(b"HOME").unwrap(), ["/exported"]);

        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Set("environment.ifs".into(), words(&["\0", "\t"]), None),
            )
            .unwrap();
        assert_eq!(fixture.shell.variable(b"ifs").unwrap(), ["\0", "\t"]);
        other.write(&fs::read_to_string(fixture.path()).unwrap());
        other.refresh(&mut other_prefs).unwrap();
        assert_eq!(other.shell.variable(b"ifs").unwrap(), ["\0", "\t"]);
    }

    #[test]
    fn command_search_path_and_external_editor_are_resolved_in_one_transaction() {
        use std::os::unix::fs::PermissionsExt;
        let mut fixture = Fixture::new();
        fixture.shell.run(b"path=(/bin /usr/bin)").unwrap();
        let mut prefs = fixture.initialize("");
        let editor = fixture.directory.join("prefs-transaction-editor");
        fs::write(&editor, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&editor, fs::Permissions::from_mode(0o700)).unwrap();
        let command = words_value(&["prefs-transaction-editor".into()]);
        let path = words_value(&[fixture.directory.as_os_str().to_owned(), "/bin".into()]);
        assert!(
            fixture
                .edit(
                    &mut prefs,
                    PreferenceEdit::Try("editor.external-command".into(), command.clone())
                )
                .is_err()
        );
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set("editor.external-command".into(), command.clone(), None),
                    PreferenceEdit::Set("environment.path".into(), path.clone(), None),
                ]),
            )
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"VISUAL").unwrap(),
            ["prefs-transaction-editor"]
        );
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Reset("environment.path".into(), Some(path)),
            )
            .unwrap();
        assert_eq!(fixture.shell.variable(b"VISUAL"), None);
        let row = prefs
            .rows(&fixture.shell, &fixture.themes, &fixture.completions)
            .into_iter()
            .find(|row| row.id == "editor.external-command")
            .unwrap();
        assert_eq!(row.saved, Some(command));
        assert!(row.pending.is_some());
    }

    #[test]
    fn terminal_policies_share_transaction_rules_and_keep_launch_environment() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .run(b"NO_COLOR=1; RCRS_TERMINAL_INTEGRATION=0")
            .unwrap();
        let mut prefs = fixture.initialize("");
        let color = "appearance.color";
        let integration = "system.terminal-integration";
        assert_eq!(prefs.color_policy(), "auto");
        assert_eq!(prefs.integration_policy(), "auto");
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set(color.into(), string("truecolor"), None),
                    PreferenceEdit::Set(integration.into(), string("on"), None),
                ]),
            )
            .unwrap();
        let saved = fs::read(fixture.path()).unwrap();
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try(color.into(), string("ansi16")),
            )
            .unwrap();
        assert_eq!(prefs.color_policy(), "ansi16");
        assert_eq!(prefs.integration_policy(), "on");
        assert!(
            fixture
                .edit(
                    &mut prefs,
                    PreferenceEdit::Batch(vec![
                        PreferenceEdit::Set(integration.into(), string("off"), None),
                        PreferenceEdit::Set(color.into(), string("invalid"), None),
                    ])
                )
                .is_err()
        );
        assert_eq!(prefs.color_policy(), "ansi16");
        assert_eq!(prefs.integration_policy(), "on");
        assert_eq!(fs::read(fixture.path()).unwrap(), saved);
        fixture
            .edit(&mut prefs, PreferenceEdit::Follow(color.into()))
            .unwrap();
        assert_eq!(prefs.color_policy(), "truecolor");
        let Value::Dict(fields) = prefs.record(
            &setting(color).unwrap(),
            &fixture.shell,
            &fixture.themes,
            &fixture.completions,
        ) else {
            panic!("expected a preference record");
        };
        assert!(fields.contains(&("effective".into(), string("truecolor"))));
        assert!(fields.contains(&("resolved".into(), string("off"))));
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Reset(integration.into(), Some(string("on"))),
            )
            .unwrap();
        assert_eq!(prefs.integration_policy(), "auto");
        assert_eq!(fixture.shell.variable(b"NO_COLOR").unwrap(), ["1"]);
        assert_eq!(
            fixture
                .shell
                .variable(b"RCRS_TERMINAL_INTEGRATION")
                .unwrap(),
            ["0"]
        );
    }

    #[test]
    fn shared_history_retention_is_independent_of_local_capacity_and_rejects_local_edits() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .run(b"RCRS_HISTORY_SIZE=25; RCRS_HISTORY_PERSIST=0")
            .unwrap();
        let mut prefs = fixture.initialize("");
        let number = |n: usize| Value::Number(n.to_string());
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set("history.capacity".into(), number(8), None),
                    PreferenceEdit::Set("history.retention".into(), number(50), None),
                ]),
            )
            .unwrap();
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("history.capacity".into(), number(2)),
            )
            .unwrap();
        assert_eq!(prefs.history_capacity(), 2);
        assert_eq!(
            fixture.shell.variable(b"RCRS_HISTORY_SIZE").unwrap(),
            ["25"]
        );
        assert_eq!(prefs.history_retention(), 50);
        let before = fs::read(fixture.path()).unwrap();
        let error = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Try("history.capacity".into(), number(0)),
                    PreferenceEdit::Try("history.retention".into(), number(1)),
                ]),
            )
            .unwrap_err();
        assert!(error.message.contains("shared journal policy"));
        assert_eq!(prefs.history_capacity(), 2);
        assert_eq!(prefs.history_retention(), 50);
        assert_eq!(fs::read(fixture.path()).unwrap(), before);
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Reset("history.capacity".into(), Some(number(8))),
            )
            .unwrap();
        assert_eq!(prefs.history_capacity(), 25);
        assert_eq!(prefs.history_retention(), 50);
        let row = prefs
            .rows(&fixture.shell, &fixture.themes, &fixture.completions)
            .into_iter()
            .find(|row| row.id == "history.retention")
            .unwrap();
        assert_eq!(row.effective, number(50));
        assert!(row.shared_only);
        assert!(row.writable);
    }

    #[test]
    fn word_list_preferences_preserve_arguments_and_restore_original_variables() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .run(b"VISUAL=(); EDITOR=(/bin/echo fallback); prompt=('original> ' 'continued> ')")
            .unwrap();
        let mut prefs = fixture.initialize("# executable source\n");
        let command = words_value(&[
            "/bin/sh".into(),
            "-c".into(),
            "two words".into(),
            "".into(),
            "{file}".into(),
        ]);
        let prompt = words_value(&["new> ".into(), "".into()]);
        let editor = "editor.external-command";
        let prompts = "appearance.prompt";
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set(editor.into(), command.clone(), None),
                    PreferenceEdit::Set(prompts.into(), prompt.clone(), None),
                ]),
            )
            .unwrap();
        assert_eq!(
            words_value(&super::super::buffer_editor::editor_command(&fixture.shell)),
            command
        );
        assert_eq!(
            words_value(&super::super::prompt_words(&fixture.shell)),
            prompt
        );
        let stored =
            parse_profile(&fs::read(fixture.path()).unwrap(), fixture.shell.dialect()).unwrap();
        assert_eq!(stored.values[editor], command);
        assert_eq!(stored.values[prompts], prompt);

        fixture.shell.run(b"VISUAL=(/bin/cat 'local arg')").unwrap();
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(
            prefs.states[editor].local,
            Some(words_value(&["/bin/cat".into(), "local arg".into()]))
        );
        fixture
            .edit(&mut prefs, PreferenceEdit::Follow(editor.into()))
            .unwrap();
        assert_eq!(
            words_value(&super::super::buffer_editor::editor_command(&fixture.shell)),
            command
        );
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Reset(editor.into(), Some(command)),
                    PreferenceEdit::Reset(prompts.into(), Some(prompt)),
                ]),
            )
            .unwrap();
        assert_eq!(fixture.shell.variable(b"VISUAL"), Some(Vec::new()));
        assert_eq!(
            super::super::buffer_editor::editor_command(&fixture.shell),
            ["/bin/echo", "fallback"]
        );
        assert_eq!(
            fixture.shell.variable(b"prompt").unwrap(),
            ["original> ", "continued> "]
        );
        assert!(
            fs::read_to_string(fixture.path())
                .unwrap()
                .starts_with("# executable source\n")
        );
    }

    #[test]
    fn picker_provider_choices_follow_functions_and_missing_saved_references_recover() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .run(b"fn baseline { yield {{}} }; rcrs_picker_provider=baseline")
            .unwrap();
        let mut prefs = fixture
            .initialize("config preferences {{ version: 2, 'picker.provider': 'future' }}\n");
        let row = |fixture: &Fixture, prefs: &Preferences| {
            prefs
                .rows(&fixture.shell, &fixture.themes, &fixture.completions)
                .into_iter()
                .find(|row| row.id == "picker.provider")
                .unwrap()
        };
        let initial = row(&fixture, &prefs);
        assert_eq!(initial.effective, string("baseline"));
        assert!(initial.pending.is_some());
        assert!(initial.choices.contains(&string("baseline")));
        fixture.shell.run(b"fn future { yield {{}} }").unwrap();
        fixture.refresh(&mut prefs).unwrap();
        let resolved = row(&fixture, &prefs);
        assert_eq!(resolved.effective, string("future"));
        assert!(resolved.pending.is_none());
        assert!(resolved.choices.contains(&string("future")));
        assert!(
            fixture
                .edit(
                    &mut prefs,
                    PreferenceEdit::Try("picker.provider".into(), string("missing"))
                )
                .is_err()
        );
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("picker.provider".into(), string("")),
            )
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"rcrs_picker_provider"),
            Some(Vec::new())
        );
        fixture
            .edit(&mut prefs, PreferenceEdit::Follow("picker.provider".into()))
            .unwrap();
        assert_eq!(
            fixture.shell.variable(b"rcrs_picker_provider").unwrap(),
            ["future"]
        );
    }

    #[test]
    fn saved_external_editor_tracks_availability_without_overwriting_startup_fallback() {
        use std::os::unix::fs::PermissionsExt;

        let mut fixture = Fixture::new();
        fixture.shell.run(b"VISUAL=(/bin/cat)").unwrap();
        let editor = fixture.directory.join("future-editor");
        let command = words_value(&[editor.clone().into_os_string(), "{file}".into()]);
        let profile = format!(
            "config preferences {{{{ version: 2, 'editor.external-command': {} }}}}\n",
            rcrs::data::encode("rcrs", &command).unwrap()
        );
        let mut prefs = fixture.initialize(&profile);
        let get_row = |fixture: &Fixture, prefs: &Preferences| {
            prefs
                .rows(&fixture.shell, &fixture.themes, &fixture.completions)
                .into_iter()
                .find(|row| row.id == "editor.external-command")
                .unwrap()
        };
        assert!(get_row(&fixture, &prefs).pending.is_some());
        assert_eq!(
            super::super::buffer_editor::editor_command(&fixture.shell),
            ["/bin/cat"]
        );
        fs::write(&editor, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&editor, fs::Permissions::from_mode(0o700)).unwrap();
        fixture.refresh(&mut prefs).unwrap();
        assert!(get_row(&fixture, &prefs).pending.is_none());
        assert_eq!(
            words_value(&super::super::buffer_editor::editor_command(&fixture.shell)),
            command
        );
        fs::remove_file(&editor).unwrap();
        fixture.refresh(&mut prefs).unwrap();
        assert!(get_row(&fixture, &prefs).pending.is_some());
        assert_eq!(
            super::super::buffer_editor::editor_command(&fixture.shell),
            ["/bin/cat"]
        );
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), profile);
    }

    #[test]
    fn collection_preferences_preserve_startup_entries_and_live_overrides() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .run(b"rcrs_abbreviations=(hi 'echo startup' other 'echo untouched')")
            .unwrap();
        let startup_command = ["editor".into(), "forward-char".into()];
        fixture
            .keys
            .bindings
            .borrow_mut()
            .set_explicit_binding(BindingMap::Emacs, "ctrl-o", Some((&startup_command, false)))
            .unwrap();
        let mut prefs = fixture.initialize("# preserve\n");
        let key = "binding.emacs.ctrl-o";
        let abbr = "abbreviation.hi";
        let command = vec!["editor".into(), "backward-char".into()];
        let value = binding_value(&command, false);
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set(key.into(), value.clone(), None),
                    PreferenceEdit::Set(abbr.into(), remove(), None),
                ]),
            )
            .unwrap();
        assert_eq!(
            fixture
                .keys
                .bindings
                .borrow()
                .explicit_binding(BindingMap::Emacs, "ctrl-o")
                .unwrap(),
            Some((command, false))
        );
        assert_eq!(abbreviation_value(&fixture.shell, "hi"), remove());
        assert_eq!(
            abbreviation_value(&fixture.shell, "other"),
            string("echo untouched")
        );
        fixture
            .shell
            .run(b"rcrs_abbreviations=(other 'echo untouched' local 'echo new')")
            .unwrap();
        fixture.refresh(&mut prefs).unwrap();
        assert_eq!(
            prefs.states["abbreviation.local"].local,
            Some(string("echo new"))
        );
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Reset(key.into(), Some(value)),
                    PreferenceEdit::Reset(abbr.into(), Some(remove())),
                ]),
            )
            .unwrap();
        assert_eq!(
            fixture
                .keys
                .bindings
                .borrow()
                .explicit_binding(BindingMap::Emacs, "ctrl-o")
                .unwrap(),
            Some((startup_command.to_vec(), false))
        );
        assert_eq!(
            abbreviation_value(&fixture.shell, "hi"),
            string("echo startup")
        );
        assert_eq!(
            abbreviation_value(&fixture.shell, "local"),
            string("echo new")
        );
        assert!(
            fs::read_to_string(fixture.path())
                .unwrap()
                .starts_with("# preserve\n")
        );
    }

    #[test]
    fn binding_conflicts_reject_the_entire_collection_transaction() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize("");
        let binding = binding_value(&["editor".into(), "backward-char".into()], false);
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("binding.emacs.ctrl-o".into(), binding.clone()),
            )
            .unwrap();
        let result = fixture.edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set("binding.emacs.ctrl-o a".into(), binding, None),
                PreferenceEdit::Set("abbreviation.xx".into(), string("echo failure"), None),
                PreferenceEdit::Set("history.private".into(), Value::Bool(true), None),
            ]),
        );
        assert!(result.unwrap_err().message.contains("conflicts"));
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), "");
        assert_eq!(abbreviation_value(&fixture.shell, "xx"), remove());
        assert_eq!(fixture.shell.variable(b"rcrs_history_private"), None);
        assert!(
            fixture
                .keys
                .bindings
                .borrow()
                .explicit_binding(BindingMap::Emacs, "ctrl-o a")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn shared_changes_follow_precedence_and_restore_startup_binding() {
        let mut fixture = Fixture::new();
        fixture
            .shell
            .set_variable_arguments(b"rcrs_keymap", Some(Vec::new()));
        let mut prefs = fixture.initialize(
            "config preferences {{\n version: 2,\n 'editor.keymap': 'vi',\n 'completion.matching': 'smart'\n}}\n",
        );
        assert_eq!(fixture.shell.variable(b"rcrs_keymap").unwrap(), ["vi"]);
        assert!(fixture.completions.smart_matching());
        fixture.shell.run(b"rcrs_keymap=emacs").unwrap();
        fixture.write("config preferences {{\n version: 2,\n 'editor.keymap': 'vi'\n}}\n");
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
            "config preferences {{\n version: 2,\n 'appearance.theme': 'custom',\n 'history.private': true\n}}\n",
        );
        assert_eq!(fixture.themes.active_name(), "workbench");
        assert_eq!(
            fixture.shell.variable(b"rcrs_history_private").unwrap(),
            ["1"]
        );
        fixture.write("config preferences {{\n version: 2,\n 'appearance.theme': 'starship',\n 'history.private': 'invalid'\n}}\n");
        assert!(fixture.refresh(&mut prefs).is_err());
        assert_eq!(fixture.themes.active_name(), "workbench");
        assert_eq!(
            fixture.shell.variable(b"rcrs_history_private").unwrap(),
            ["1"]
        );
        fixture.write(
            "config preferences {{\n version: 2,\n 'appearance.theme': 'custom',\n 'history.private': false\n}}\n",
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
        fixture.write("# comment without final newline\nconfig preferences {{\n version: 2,\n 'navigation.autocd': false\n}}\n");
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
        let mut prefs = fixture.initialize(
            "config preferences {{ version: 2, 'menu.route.picker.custom.context': 'future' }}\n",
        );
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
        fixture.write(
            "config preferences {{ version: 2, 'menu.route.picker.custom.context': 'stock' }}\n",
        );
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
        fixture.write(
            "config preferences {{ version: 2, 'menu.route.completion.argument': 'stock' }}\n",
        );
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

    #[test]
    fn every_preference_row_emits_its_expected_control_descriptor() {
        use rcrs::editor::{
            PreferenceControl, PreferencePreview, PreferenceTextKind, PreferenceWordKind,
        };

        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize("");
        prefs
            .ensure_entry(
                "binding.emacs.ctrl-o",
                &mut fixture.shell,
                &fixture.themes,
                &fixture.completions,
            )
            .unwrap();
        prefs
            .ensure_entry(
                "abbreviation.ll",
                &mut fixture.shell,
                &fixture.themes,
                &fixture.completions,
            )
            .unwrap();
        prefs
            .ensure_entry(
                "environment.CUSTOM",
                &mut fixture.shell,
                &fixture.themes,
                &fixture.completions,
            )
            .unwrap();
        prefs
            .ensure_entry(
                "environment.MANPATH",
                &mut fixture.shell,
                &fixture.themes,
                &fixture.completions,
            )
            .unwrap();

        let rows = prefs.rows(&fixture.shell, &fixture.themes, &fixture.completions);
        let by_id = |id: &str| {
            rows.iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("missing row {id}"))
        };

        assert_eq!(
            by_id("appearance.theme").control,
            PreferenceControl::Choice {
                picker_context: "picker.preferences.theme",
                empty_label: None,
                preview: PreferencePreview::Theme,
                hint: None,
            }
        );
        assert_eq!(
            by_id("appearance.glyphs").control,
            PreferenceControl::Choice {
                picker_context: "picker.preferences.enum",
                empty_label: None,
                preview: PreferencePreview::Theme,
                hint: None,
            }
        );
        assert_eq!(
            by_id("appearance.color").control,
            PreferenceControl::Choice {
                picker_context: "picker.preferences.enum",
                empty_label: None,
                preview: PreferencePreview::Color,
                hint: None,
            }
        );
        assert_eq!(
            by_id("system.terminal-integration").control,
            PreferenceControl::Choice {
                picker_context: "picker.preferences.enum",
                empty_label: None,
                preview: PreferencePreview::None,
                hint: Some("Changes take effect at the next prompt boundary."),
            }
        );
        assert_eq!(
            by_id("appearance.prompt").control,
            PreferenceControl::Words {
                kind: PreferenceWordKind::Prompt,
                escaped: false,
            }
        );
        assert_eq!(
            by_id("editor.external-command").control,
            PreferenceControl::Words {
                kind: PreferenceWordKind::Command,
                escaped: false,
            }
        );
        assert_eq!(
            by_id("completion.trusted-directories").control,
            PreferenceControl::Words {
                kind: PreferenceWordKind::Directories,
                escaped: false,
            }
        );
        assert_eq!(
            by_id("environment.ifs").control,
            PreferenceControl::Words {
                kind: PreferenceWordKind::Environment,
                escaped: true,
            }
        );
        assert_eq!(
            by_id("environment.CUSTOM").control,
            PreferenceControl::Words {
                kind: PreferenceWordKind::Environment,
                escaped: false,
            }
        );
        assert_eq!(
            by_id("environment.MANPATH").control,
            PreferenceControl::Words {
                kind: PreferenceWordKind::Environment,
                escaped: false,
            }
        );
        assert_eq!(
            by_id("picker.provider").control,
            PreferenceControl::Choice {
                picker_context: "picker.preferences.provider",
                empty_label: Some("None (require explicit provider)"),
                preview: PreferencePreview::None,
                hint: None,
            }
        );
        assert_eq!(
            by_id("menu.route.completion").control,
            PreferenceControl::Choice {
                picker_context: "picker.preferences.menu",
                empty_label: None,
                preview: PreferencePreview::MenuRoute,
                hint: None,
            }
        );
        assert_eq!(
            by_id("editor.chord-timeout").control,
            PreferenceControl::Text {
                value_kind: PreferenceTextKind::Number,
                hint: Some("milliseconds · positive integer"),
            }
        );
        assert_eq!(
            by_id("history.capacity").control,
            PreferenceControl::Text {
                value_kind: PreferenceTextKind::Number,
                hint: Some("commands · 0 clears the local window and stops recording"),
            }
        );
        assert_eq!(
            by_id("history.retention").control,
            PreferenceControl::Text {
                value_kind: PreferenceTextKind::Number,
                hint: Some("journal entries · later compaction may discard older commands"),
            }
        );
        assert_eq!(
            by_id("history.persistence").control,
            PreferenceControl::Bool {
                hint: Some("Off keeps commands in this terminal's memory."),
            }
        );
        assert_eq!(
            by_id("history.private").control,
            PreferenceControl::Bool { hint: None }
        );
        assert_eq!(
            by_id("binding.emacs.ctrl-o").control,
            PreferenceControl::Binding {
                map: BindingMap::Emacs,
            }
        );
        assert_eq!(
            by_id("abbreviation.ll").control,
            PreferenceControl::Abbreviation
        );

        for row in &rows {
            let is_launch = row.timing == "launch";
            assert_eq!(
                row.control == PreferenceControl::ReadOnly,
                is_launch,
                "row {} timing={} control={:?}",
                row.id,
                row.timing,
                row.control
            );
            if is_launch {
                assert!(!row.writable && !row.shared_only, "{}", row.id);
            }
        }

        // Without an active profile, history.retention keeps its schema control
        // while runtime editability is gated by !writable && shared_only.
        let mut fixture_no_profile = Fixture::new();
        let no_profile = Preferences::initialize(
            None,
            &mut fixture_no_profile.shell,
            &mut fixture_no_profile.themes,
            &mut fixture_no_profile.completions,
            None,
            Rc::clone(&fixture_no_profile.menus),
            Rc::clone(&fixture_no_profile.keys),
        );
        let no_profile_rows = no_profile.rows(
            &fixture_no_profile.shell,
            &fixture_no_profile.themes,
            &fixture_no_profile.completions,
        );
        let retention = no_profile_rows
            .iter()
            .find(|row| row.id == "history.retention")
            .unwrap();
        assert_eq!(
            retention.control,
            PreferenceControl::Text {
                value_kind: PreferenceTextKind::Number,
                hint: Some("journal entries · later compaction may discard older commands"),
            }
        );
        assert!(!retention.writable);
        assert!(retention.shared_only);
    }

    #[test]
    fn every_setting_declares_non_empty_domain_effects() {
        for pref in SETTINGS {
            assert!(
                pref.effects().any(),
                "static setting {} must declare at least one effect domain",
                pref.id
            );
        }
        for dynamic in [
            "binding.emacs.ctrl-o",
            "abbreviation.ll",
            "menu.route.completion",
            "environment.CUSTOM",
            "environment.MANPATH",
        ] {
            let pref = setting(dynamic).unwrap();
            assert!(
                pref.effects().any(),
                "dynamic setting {dynamic} must declare at least one effect domain"
            );
        }

        let theme = setting("appearance.theme").unwrap().effects();
        assert_eq!(
            theme,
            PreferenceEffects {
                prompt: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(!theme.resets_editor_overlays());

        let keymap = setting("editor.keymap").unwrap().effects();
        assert_eq!(
            keymap,
            PreferenceEffects {
                keymap: true,
                prompt: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(keymap.resets_editor_overlays());

        let binding = setting("binding.emacs.ctrl-o").unwrap().effects();
        assert_eq!(
            binding,
            PreferenceEffects {
                bindings: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(binding.resets_editor_overlays());

        let matching = setting("completion.matching").unwrap().effects();
        assert_eq!(
            matching,
            PreferenceEffects {
                completion: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(matching.resets_editor_overlays());

        for id in ["menu.route.completion", "picker.provider"] {
            let menus = setting(id).unwrap().effects();
            assert_eq!(
                menus,
                PreferenceEffects {
                    menus: true,
                    ..PreferenceEffects::NONE
                }
            );
            assert!(menus.resets_editor_overlays());
        }

        for id in ["environment.CUSTOM", "environment.MANPATH"] {
            let env = setting(id).unwrap().effects();
            assert_eq!(
                env,
                PreferenceEffects {
                    environment: true,
                    ..PreferenceEffects::NONE
                }
            );
            assert!(env.resets_editor_overlays());
        }

        let history = setting("history.private").unwrap().effects();
        assert_eq!(
            history,
            PreferenceEffects {
                history: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(!history.resets_editor_overlays());

        for id in [
            "editor.chord-timeout",
            "editor.prefix-hints",
            "abbreviation.ll",
            "editor.external-command",
            "navigation.autocd",
        ] {
            let editor = setting(id).unwrap().effects();
            assert_eq!(
                editor,
                PreferenceEffects {
                    editor: true,
                    ..PreferenceEffects::NONE
                },
                "unexpected effects for {id}"
            );
            assert!(!editor.resets_editor_overlays(), "{id}");
        }
    }

    #[test]
    fn edits_and_refresh_report_exact_effects_retry_and_partial_errors() {
        let mut fixture = Fixture::new();
        let mut prefs = fixture.initialize("");

        assert_eq!(
            fixture.refresh(&mut prefs).unwrap(),
            PreferenceEffects::NONE
        );

        let completion_fx = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("completion.matching".into(), string("smart")),
            )
            .unwrap();
        assert_eq!(
            completion_fx,
            PreferenceEffects {
                completion: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(completion_fx.resets_editor_overlays());

        let history_fx = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("history.private".into(), Value::Bool(true)),
            )
            .unwrap();
        assert_eq!(
            history_fx,
            PreferenceEffects {
                history: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(!history_fx.resets_editor_overlays());

        let theme_fx = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("appearance.theme".into(), string("rc")),
            )
            .unwrap();
        assert_eq!(
            theme_fx,
            PreferenceEffects {
                prompt: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(!theme_fx.resets_editor_overlays());

        let chord_fx = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("editor.chord-timeout".into(), Value::Number("250".into())),
            )
            .unwrap();
        assert_eq!(
            chord_fx,
            PreferenceEffects {
                editor: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(!chord_fx.resets_editor_overlays());

        // Retrying history.persistence = true when already true still reports history effect.
        let retry_fx = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("history.persistence".into(), Value::Bool(true)),
            )
            .unwrap();
        assert!(retry_fx.history);
        assert!(prefs.take_history_retry());

        // plan_bindings replacement sets bindings = true.
        let binding_fx = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try(
                    "binding.emacs.ctrl-o".into(),
                    binding_value(&["editor".into(), "submit".into()], false),
                ),
            )
            .unwrap();
        assert!(binding_fx.bindings);
        assert!(binding_fx.resets_editor_overlays());

        // Direct legacy rcrs_bindings mutation observed via keys.sync_legacy sets bindings = true.
        fixture
            .shell
            .run(b"rcrs_bindings=(emacs ctrl-p submit)")
            .unwrap();
        let legacy_binding_fx = fixture.refresh(&mut prefs).unwrap();
        assert!(legacy_binding_fx.bindings);
        assert!(legacy_binding_fx.resets_editor_overlays());

        // Direct shell change followed by invalid profile on disk preserves partial effects in PreferenceError.
        fixture.shell.run(b"rcrs_keymap=vi").unwrap();
        fixture.write("config preferences {{ version: 2, invalid }}\n");
        let refresh_err = fixture.refresh(&mut prefs).unwrap_err();
        assert!(refresh_err.effects.keymap && refresh_err.effects.prompt);
        assert!(refresh_err.effects.resets_editor_overlays());

        // Direct shell change followed by failing edit preserves partial effects in PreferenceError.
        fixture.write("");
        fixture.refresh(&mut prefs).unwrap();
        fixture.shell.run(b"rcrs_history_private=0").unwrap();
        let edit_err = fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("editor.chord-timeout".into(), Value::Number("0".into())),
            )
            .unwrap_err();
        assert!(edit_err.effects.history);

        // ensure_entry returns direct observation effects alongside the row.
        fixture.shell.run(b"rcrs_keymap=emacs").unwrap();
        let (row, ensure_fx) = prefs
            .ensure_entry(
                "environment.CUSTOM",
                &mut fixture.shell,
                &fixture.themes,
                &fixture.completions,
            )
            .unwrap();
        assert_eq!(row.id, "environment.CUSTOM");
        assert!(ensure_fx.keymap && ensure_fx.prompt);
    }
}
