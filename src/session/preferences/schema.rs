use super::PreferenceEffects;
use crate::config::Profile;
use crate::session::terminal_policy::{COLORS, INTEGRATION};
use rcrs::completion::{Candidate, Context, Position, Registry};
use rcrs::core::{Argument, Shell};
use rcrs::data::Value;
use rcrs::editor::{
    BindingMap, Bindings, MenuRegistry, PreferenceControl, PreferencePreview, PreferenceRow,
    PreferenceTextKind, PreferenceWordKind,
};
use rcrs::themes::ThemeManager;
use std::collections::BTreeSet;
use std::env;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub(super) enum Kind<'a> {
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
pub(super) struct Setting<'a> {
    pub(super) id: &'a str,
    pub(super) group: &'static str,
    pub(super) label: &'a str,
    pub(super) description: &'static str,
    pub(super) legacy: &'a str,
    pub(super) variable: Option<&'a [u8]>,
    pub(super) kind: Kind<'a>,
}

pub(super) const SETTINGS: &[Setting<'static>] = &[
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
        description: "Control OSC prompt and working-directory reports. Auto enables each report according to the detected terminal profile. On enables both reports on an interactive terminal. Off disables both. Changes take effect at the next prompt boundary.",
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

pub(super) const BINDING_PREFIX: &str = "binding.";
pub(super) const ABBREVIATION_PREFIX: &str = "abbreviation.";
pub(super) const ABBREVIATIONS: &[u8] = b"rcrs_abbreviations";
pub(super) const ENVIRONMENT_PREFIX: &str = "environment.";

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

pub(super) const ROUTE_PREFIX: &str = "menu.route.";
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

pub(in crate::session) fn preference_ids() -> impl Iterator<Item = &'static str> {
    writable_preference_ids().chain(LAUNCH_IDS.iter().copied())
}

pub(in crate::session) fn preference_groups() -> impl Iterator<Item = &'static str> {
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

pub(in crate::session) fn writable_preference_ids() -> impl Iterator<Item = &'static str> {
    SETTINGS
        .iter()
        .map(|setting| setting.id)
        .chain(COMMON_ROUTE_IDS.iter().copied())
}

/// Use the same choices as the preferences browser, including names registered
/// in this session. An empty list is intentional for an open-ended value.
pub(in crate::session) fn argument_choices(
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

pub(super) fn setting(id: &str) -> Result<Setting<'_>, String> {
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
pub(super) fn inherit() -> Value {
    Value::Dict(vec![("inherit".into(), Value::Bool(true))])
}

pub(super) fn is_inherit(value: &Value) -> bool {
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

pub(super) fn remove() -> Value {
    Value::Dict(vec![("remove".into(), Value::Bool(true))])
}

pub(super) fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    let Value::Dict(fields) = value else {
        return None;
    };
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

pub(super) fn binding_value(command: &[OsString], chord: bool) -> Value {
    Value::Dict(vec![
        ("command".into(), words_value(command)),
        ("chord".into(), Value::Bool(chord)),
    ])
}

pub(super) fn words_value(words: &[OsString]) -> Value {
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

pub(super) fn value_words(value: &Value, allow_nul: bool) -> Result<Vec<OsString>, String> {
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

pub(super) fn binding_words(value: &Value) -> Result<Option<(Vec<OsString>, bool)>, String> {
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

pub(super) fn abbreviation_value(shell: &Shell, trigger: &str) -> Value {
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

pub(super) fn string(value: &str) -> Value {
    Value::String(value.into())
}

pub(super) fn text(value: &Value) -> Option<&str> {
    match value {
        Value::String(value) => Some(value),
        Value::Bytes(value) => std::str::from_utf8(value).ok(),
        _ => None,
    }
}

pub(super) fn display(value: &Value) -> String {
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

pub(super) fn optional(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or(Value::Null)
}

fn path_value(path: Option<&Path>) -> Value {
    path.map(|path| Value::Bytes(path.as_os_str().as_encoded_bytes().to_vec()))
        .unwrap_or(Value::Null)
}

pub(super) fn launch_rows(path: Option<&Path>, shell: &Shell) -> Vec<PreferenceRow> {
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

pub(super) fn launch_record(row: &PreferenceRow) -> Value {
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
    pub(super) fn control(&self) -> PreferenceControl {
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

    pub(super) fn effects(&self) -> PreferenceEffects {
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

    pub(super) fn word_list(&self) -> bool {
        matches!(
            self.kind,
            Kind::WordList
                | Kind::TrustedDirectories
                | Kind::EnvironmentWords
                | Kind::DelimitedEnvironment
                | Kind::ExternalEditor
        )
    }

    pub(super) fn session_policy(&self) -> bool {
        matches!(
            self.id,
            "history.capacity"
                | "history.retention"
                | "history.persistence"
                | "appearance.color"
                | "system.terminal-integration"
        )
    }

    pub(super) fn type_name(&self) -> &'static str {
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

    pub(super) fn choices(
        &self,
        shell: &Shell,
        themes: &ThemeManager,
        menus: &MenuRegistry,
    ) -> Vec<Value> {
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

    pub(super) fn read(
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
            "editor.chord-timeout" => Value::Number(
                super::super::keymap::chord_timeout(shell)
                    .as_millis()
                    .to_string(),
            ),
            "editor.prefix-hints" => Value::Bool(super::super::prefix_hints_enabled(shell)),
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
            "history.capacity" => Value::Number(super::super::history_capacity(shell).to_string()),
            "history.retention" => {
                Value::Number(rcrs::history::HistoryConfig::startup_retention().to_string())
            }
            "history.persistence" => Value::Bool(super::super::history_persistence(shell)),
            "navigation.autocd" => Value::Bool(shell.autocd_enabled()),
            _ => unreachable!("registered preference"),
        }
    }

    pub(super) fn effective(
        &self,
        shell: &Shell,
        themes: &ThemeManager,
        completions: &Registry,
        menus: &MenuRegistry,
        bindings: &Bindings,
    ) -> Value {
        match self.kind {
            Kind::ExternalEditor => {
                return words_value(&super::super::buffer_editor::editor_command(shell));
            }
            Kind::WordList => return words_value(&super::super::prompt_words(shell)),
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

    pub(super) fn validate(&self, value: &Value) -> Result<(), String> {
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

    pub(super) fn pending(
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

    pub(super) fn pending_editor(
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

    pub(super) fn parse_argument(&self, argument: &Argument) -> Result<Value, String> {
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

    pub(super) fn apply(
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

pub(super) fn validate_profile(profile: &Profile) -> Result<(), String> {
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
