use super::Preferences;
use super::schema::{
    Kind, ROUTE_PREFIX, Setting, display, field, launch_record, optional, setting, string, text,
    words_value,
};
use rcrs::completion::Registry;
use rcrs::core::{Argument, Shell};
use rcrs::data::Value;
use rcrs::editor::{MenuRegistry, PreferenceEdit};
use rcrs::themes::ThemeManager;
use std::ffi::OsStr;

impl Preferences {
    pub(super) fn description(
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
            let enabled = self
                .capabilities
                .integration(self.integration_policy())
                .any();
            description.push_str(if enabled {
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

    pub(super) fn record(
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
                Value::Bool(
                    self.capabilities
                        .integration(self.integration_policy())
                        .any(),
                ),
            ));
        }
        if matches!(setting.kind, Kind::DelimitedEnvironment) {
            fields.push(("delimiter".into(), string(":")));
        }
        Value::Dict(fields)
    }

    pub(in crate::session) fn command(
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
