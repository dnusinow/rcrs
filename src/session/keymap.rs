use super::watch::{WatchRegistry, args_to_words, parse_fd};
use rcrs::core::{Argument, Shell, syntax};
use rcrs::data::{self, Value};
use rcrs::editor::{
    ACTIONS, BindingMap, BindingRun, Bindings, BrowserHooks, DEFAULT_CHORD_TIMEOUT, EditorAction,
    Inspection, Keymap, State,
};
use std::cell::{Cell, RefCell, RefMut};
use std::collections::HashMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(crate) struct KeymapConfig {
    pub bindings: RefCell<Bindings>,
    pub active: Cell<Option<BindingMap>>,
    pub base: Cell<Option<BindingMap>>,
    pub actions: RefCell<Option<Vec<EditorAction>>>,
    pub draft: RefCell<Option<State>>,
    pub watches: RefCell<WatchRegistry>,
    pub last_inspection: RefCell<Option<Inspection>>,
    legacy: RefCell<Vec<OsString>>,
}

struct DraftGuard<'a> {
    slot: &'a RefCell<Option<State>>,
    target: Option<&'a mut State>,
    previous: Option<State>,
}

impl<'a> DraftGuard<'a> {
    fn install(slot: &'a RefCell<Option<State>>, target: Option<&'a mut State>) -> Self {
        let (target, previous) = match target {
            Some(state) => {
                let moved = std::mem::replace(state, State::new(Keymap::Emacs));
                let previous = slot.borrow_mut().replace(moved);
                (Some(state), previous)
            }
            None => (None, None),
        };
        Self {
            slot,
            target,
            previous,
        }
    }
}

impl Drop for DraftGuard<'_> {
    fn drop(&mut self) {
        if let Some(target) = self.target.take()
            && let Some(updated) = self.slot.borrow_mut().take()
        {
            *target = updated;
        }
        if let Some(previous) = self.previous.take() {
            *self.slot.borrow_mut() = Some(previous);
        }
    }
}

impl KeymapConfig {
    pub fn run(
        &self,
        shell: &mut Shell,
        draft: Option<&mut State>,
        words: &[OsString],
        map: BindingMap,
    ) -> (Result<i32, rcrs::core::Error>, Vec<EditorAction>) {
        let previous_map = self.active.replace(Some(map));
        let previous_actions = self.actions.replace(Some(Vec::new()));
        let _draft_guard = DraftGuard::install(&self.draft, draft);
        let result = shell.run_words(words);
        drop(_draft_guard);
        let actions = self.actions.replace(previous_actions).unwrap_or_default();
        self.active.set(previous_map);
        (result, actions)
    }

    pub fn run_in_draft(
        &self,
        shell: &mut Shell,
        draft: &mut State,
        words: &[OsString],
    ) -> Result<i32, rcrs::core::Error> {
        let _draft_guard = DraftGuard::install(&self.draft, Some(draft));
        shell.run_words(words)
    }

    pub fn sync_legacy(&self, shell: &Shell) -> Result<(), String> {
        let words = shell.variable(b"rcrs_bindings").unwrap_or_default();
        let mut previous = self.legacy.borrow_mut();
        if *previous == words {
            return Ok(());
        }
        *previous = words;
        self.bindings.borrow_mut().set_legacy(&previous)
    }

    fn configured_bindings(
        &self,
        shell: &Shell,
    ) -> Result<(RefMut<'_, Bindings>, BindingMap), String> {
        self.sync_legacy(shell)?;
        let base = self.base.get().unwrap_or_else(|| {
            if shell
                .variable(b"rcrs_keymap")
                .is_some_and(|value| value == ["vi"])
            {
                BindingMap::ViInsert
            } else {
                BindingMap::Emacs
            }
        });
        let map = self.active.get().unwrap_or(base);
        let mut bindings = self.bindings.borrow_mut();
        bindings.set_chord_timeout(chord_timeout(shell));
        bindings.set_base_map(base);
        Ok((bindings, map))
    }

    pub fn command(&self, shell: &mut Shell, args: &[OsString]) -> Result<(), String> {
        let value = {
            let (mut bindings, map) = self.configured_bindings(shell)?;
            bindings.command(args, map)?
        };
        if let Some(value) = value {
            publish(shell, value)?;
        }
        Ok(())
    }

    pub(crate) fn describe(&self, shell: &Shell, keys: &OsStr) -> Result<Value, String> {
        let (bindings, map) = self.configured_bindings(shell)?;
        bindings.describe(map, keys)
    }

    pub(crate) fn shortcuts(
        &self,
        shell: &Shell,
    ) -> Result<HashMap<EditorAction, Vec<String>>, String> {
        let (bindings, map) = self.configured_bindings(shell)?;
        Ok(bindings.action_keys(map, |words| binding_action(shell, words)))
    }

    pub fn editor(&self, shell: &mut Shell, args: &[Argument]) -> Result<(), String> {
        let Some(first) = args.first() else {
            return Err(
                "usage: editor ACTION | editor actions | editor state | editor replace --if-revision REV SOURCE | editor meta get|set|clear KEY [VALUE] | editor watch add|remove|list|job ... | editor redraw"
                    .into(),
            );
        };
        let subcommand = arg_as_str(first, "subcommand")?;
        match subcommand {
            "actions" => {
                if args.len() != 1 {
                    return Err("usage: editor actions".into());
                }
                let actions = ACTIONS
                    .iter()
                    .map(|(name, description)| {
                        let action = EditorAction::parse(OsStr::new(name))
                            .expect("registered editor action");
                        Value::Dict(vec![
                            ("name".into(), Value::String((*name).into())),
                            ("description".into(), Value::String((*description).into())),
                            (
                                "maps".into(),
                                Value::Vector(
                                    action
                                        .maps()
                                        .iter()
                                        .map(|map| Value::String(map.name().into()))
                                        .collect(),
                                ),
                            ),
                        ])
                    })
                    .collect();
                publish(shell, Value::Vector(actions))
            }
            "state" => {
                if args.len() != 1 {
                    return Err("usage: editor state".into());
                }
                let draft = self.draft.borrow();
                let state = draft
                    .as_ref()
                    .ok_or("editor state requires an active or suspended draft")?;
                let value = build_editor_state(shell, state);
                drop(draft);
                publish(shell, value)
            }
            "replace" => self.editor_replace(shell, &args[1..]),
            "meta" => self.editor_meta(shell, &args[1..]),
            "watch" => self.editor_watch(shell, &args[1..]),
            "inspect" => self.editor_inspect(shell, &args[1..]),
            "inspection" => self.editor_inspection(shell, &args[1..]),
            "redraw" => {
                if args.len() != 1 {
                    return Err("usage: editor redraw".into());
                }
                if shell.is_subshell() {
                    return Err("editor redraw requires the active shell".into());
                }
                self.watches.borrow_mut().request_redraw();
                Ok(())
            }
            _ => {
                if args.len() != 1 {
                    return Err("usage: editor ACTION".into());
                }
                let action = EditorAction::parse(OsStr::new(subcommand))
                    .ok_or_else(|| format!("unknown editor action {subcommand:?}"))?;
                if shell.is_subshell() {
                    return Err("editor action requires the active shell".into());
                }
                let mut queue = self.actions.borrow_mut();
                let queue = queue
                    .as_mut()
                    .ok_or("editor action requires an active key binding")?;
                queue.push(action);
                Ok(())
            }
        }
    }

    fn editor_replace(&self, shell: &Shell, args: &[Argument]) -> Result<(), String> {
        let [flag, rev_arg, source_arg] = args else {
            return Err("usage: editor replace --if-revision REV SOURCE".into());
        };
        if arg_as_str(flag, "flag")? != "--if-revision" {
            return Err("usage: editor replace --if-revision REV SOURCE".into());
        }
        let expected = parse_revision(rev_arg)?;
        let source = arg_as_str(source_arg, "source")?;
        if shell.is_subshell() {
            return Err("editor replace requires the active shell".into());
        }
        let mut draft = self.draft.borrow_mut();
        let state = draft
            .as_mut()
            .ok_or("editor replace requires an active or suspended draft")?;
        state
            .replace_if_revision(expected, source)
            .map_err(|actual| {
                format!("revision mismatch: expected {expected}, current is {actual}")
            })
    }

    fn editor_meta(&self, shell: &mut Shell, args: &[Argument]) -> Result<(), String> {
        match args {
            [] => {
                let draft = self.draft.borrow();
                let state = draft
                    .as_ref()
                    .ok_or("editor meta requires an active or suspended draft")?;
                let entries = state
                    .meta_entries()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                drop(draft);
                publish(shell, Value::Dict(entries))
            }
            [op, rest @ ..] => match arg_as_str(op, "meta operation")? {
                "list" => {
                    if !rest.is_empty() {
                        return Err("usage: editor meta list".into());
                    }
                    let draft = self.draft.borrow();
                    let state = draft
                        .as_ref()
                        .ok_or("editor meta requires an active or suspended draft")?;
                    let entries = state
                        .meta_entries()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    drop(draft);
                    publish(shell, Value::Dict(entries))
                }
                "get" => {
                    let [key_arg] = rest else {
                        return Err("usage: editor meta get KEY".into());
                    };
                    let key = arg_as_str(key_arg, "key")?;
                    let draft = self.draft.borrow();
                    let state = draft
                        .as_ref()
                        .ok_or("editor meta get requires an active or suspended draft")?;
                    let value = state
                        .meta(key)
                        .cloned()
                        .ok_or_else(|| format!("meta key {key:?} is not set"))?;
                    drop(draft);
                    publish(shell, value)
                }
                "set" => {
                    let [key_arg, value_arg] = rest else {
                        return Err("usage: editor meta set KEY VALUE".into());
                    };
                    if shell.is_subshell() {
                        return Err("editor meta set requires the active shell".into());
                    }
                    let key = arg_as_str(key_arg, "key")?.to_owned();
                    let value = arg_to_value(value_arg);
                    let mut draft = self.draft.borrow_mut();
                    let state = draft
                        .as_mut()
                        .ok_or("editor meta set requires an active or suspended draft")?;
                    state.set_meta(key, value);
                    Ok(())
                }
                "clear" => {
                    let [key_arg] = rest else {
                        return Err("usage: editor meta clear KEY".into());
                    };
                    if shell.is_subshell() {
                        return Err("editor meta clear requires the active shell".into());
                    }
                    let key = arg_as_str(key_arg, "key")?;
                    let mut draft = self.draft.borrow_mut();
                    let state = draft
                        .as_mut()
                        .ok_or("editor meta clear requires an active or suspended draft")?;
                    state.clear_meta(key);
                    Ok(())
                }
                other => Err(format!(
                    "unknown editor meta operation {other:?} (expected get, set, clear, or list)"
                )),
            },
        }
    }

    fn editor_watch(&self, shell: &mut Shell, args: &[Argument]) -> Result<(), String> {
        let Some(op) = args.first() else {
            return Err(
                "usage: editor watch add FD CALLBACK [ARG ...] | remove FD | list | job [CALLBACK [ARG ...] | --clear]"
                    .into(),
            );
        };
        match arg_as_str(op, "watch subcommand")? {
            "add" => {
                if args.len() < 3 {
                    return Err("usage: editor watch add FD CALLBACK [ARG ...]".into());
                }
                if shell.is_subshell() {
                    return Err("editor watch add requires the active shell".into());
                }
                let fd = parse_fd(&args[1])?;
                let command = args_to_words(&args[2..])?;
                self.watches.borrow_mut().add(fd, command)
            }
            "remove" => {
                let [_, fd_arg] = args else {
                    return Err("usage: editor watch remove FD".into());
                };
                if shell.is_subshell() {
                    return Err("editor watch remove requires the active shell".into());
                }
                let fd = parse_fd(fd_arg)?;
                self.watches.borrow_mut().remove(fd);
                Ok(())
            }
            "list" => {
                if args.len() != 1 {
                    return Err("usage: editor watch list".into());
                }
                let value = self.watches.borrow().list_value();
                publish(shell, value)
            }
            "job" => {
                let rest = &args[1..];
                if rest.is_empty() {
                    let value = self.watches.borrow().job_value();
                    return publish(shell, value);
                }
                if shell.is_subshell() {
                    return Err("editor watch job requires the active shell".into());
                }
                if rest.len() == 1 && arg_as_str(&rest[0], "option").ok() == Some("--clear") {
                    self.watches.borrow_mut().set_job_callback(None);
                    return Ok(());
                }
                let command = args_to_words(rest)?;
                self.watches.borrow_mut().set_job_callback(Some(command));
                Ok(())
            }
            other => Err(format!(
                "unknown editor watch subcommand {other:?} (expected add, remove, list, or job)"
            )),
        }
    }

    pub fn inspect_draft(
        &self,
        shell: &mut Shell,
        state: &mut State,
    ) -> Result<Inspection, String> {
        let (prefix, stage_index) = syntax::inspectable_data_pipeline_prefix(
            state.source(),
            state.cursor(),
            shell.dialect(),
            shell.structured_data(),
        )?;
        let saved_status = shell.status();
        let saved_words = shell.variable(b"status").unwrap_or_default();
        let _ = shell.take_data_result();
        let run_result = shell.run(prefix.as_bytes());
        let captured = match run_result {
            Ok(0) => shell
                .take_data_result()
                .ok_or_else(|| "prefix did not yield a native structured value".to_owned()),
            Ok(code) => {
                let _ = shell.take_data_result();
                Err(format!("prefix exited with status {code}"))
            }
            Err(error) => {
                let _ = shell.take_data_result();
                Err(error.to_string())
            }
        };
        shell.restore_status(saved_status, saved_words);
        let value = captured?;
        let cwd = env::current_dir().unwrap_or_default();
        let cwd_value = cwd.to_str().map_or_else(
            || Value::Bytes(cwd.as_os_str().as_bytes().to_vec()),
            |path| Value::String(path.into()),
        );
        let inspection = Inspection {
            value,
            source_revision: state.revision(),
            command_prefix: prefix,
            stage_index,
            cwd: cwd_value,
            captured_at: utc_rfc3339_now(),
        };
        state.set_inspection(inspection.clone());
        *self.last_inspection.borrow_mut() = Some(inspection.clone());
        Ok(inspection)
    }

    fn editor_inspect(&self, shell: &mut Shell, args: &[Argument]) -> Result<(), String> {
        if !args.is_empty() {
            return Err("usage: editor inspect".into());
        }
        if shell.is_subshell() {
            return Err("editor inspect requires the active shell".into());
        }
        let mut state = self
            .draft
            .borrow_mut()
            .take()
            .ok_or("editor inspect requires an active or suspended draft")?;
        let result = self.inspect_draft(shell, &mut state);
        *self.draft.borrow_mut() = Some(state);
        let inspection = result?;
        publish(shell, inspection.to_value())
    }

    fn editor_inspection(&self, shell: &mut Shell, args: &[Argument]) -> Result<(), String> {
        match args {
            [] => {
                let inspection = {
                    let draft = self.draft.borrow();
                    if let Some(state) = draft.as_ref() {
                        state.inspection().cloned()
                    } else {
                        self.last_inspection.borrow().clone()
                    }
                };
                let inspection = inspection.ok_or("no captured inspection available")?;
                publish(shell, inspection.to_value())
            }
            [arg] => match arg_as_str(arg, "option")? {
                "--draft" => {
                    let inspection = {
                        let draft = self.draft.borrow();
                        let state = draft.as_ref().ok_or(
                            "editor inspection --draft requires an active or suspended draft",
                        )?;
                        state.inspection().cloned()
                    };
                    let inspection =
                        inspection.ok_or("no captured inspection for current draft")?;
                    publish(shell, inspection.to_value())
                }
                "clear" => {
                    if shell.is_subshell() {
                        return Err("editor inspection clear requires the active shell".into());
                    }
                    let mut draft = self.draft.borrow_mut();
                    if let Some(state) = draft.as_mut() {
                        state.clear_inspection();
                    } else {
                        *self.last_inspection.borrow_mut() = None;
                    }
                    Ok(())
                }
                other => Err(format!(
                    "usage: editor inspection [--draft | clear] (unexpected {other:?})"
                )),
            },
            _ => Err("usage: editor inspection [--draft | clear]".into()),
        }
    }
}

pub(super) fn print_inspection_preview(inspection: &Inspection) {
    let shape = match &inspection.value {
        Value::Vector(items) => format!("vector ({} items)", items.len()),
        Value::Dict(fields) => format!("dict ({} keys)", fields.len()),
        Value::String(s) => format!("string ({} bytes)", s.len()),
        Value::Bytes(b) => format!("bytes ({} bytes)", b.len()),
        Value::Number(_) => "number".into(),
        Value::Bool(_) => "bool".into(),
        Value::Null => "null".into(),
        Value::Function(_) => "function".into(),
        Value::Namespace(_) => "namespace".into(),
        Value::DateTime(_) => "datetime".into(),
        Value::NonFinite(_) => "number".into(),
    };
    eprintln!(
        "inspect stage {} (rev {}): {} — {}",
        inspection.stage_index, inspection.source_revision, shape, inspection.command_prefix
    );
    if let Ok(encoded) = data::encode("rcrs", &inspection.value) {
        let mut lines = encoded.lines();
        for line in lines.by_ref().take(12) {
            eprintln!("  {line}");
        }
        if lines.next().is_some() {
            eprintln!("  … (captured; run `editor inspection` to use full value)");
        }
    }
}

fn utc_rfc3339_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;
    // Civil date from Unix epoch days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn build_editor_state(shell: &Shell, state: &State) -> Value {
    let (stages, stage_index) = syntax::pipeline_stages(
        state.source(),
        state.cursor(),
        shell.dialect(),
        shell.structured_data(),
    );
    let stage_values = stages
        .into_iter()
        .map(|stage| {
            Value::Dict(vec![
                ("index".into(), Value::Number(stage.index.to_string())),
                (
                    "start_byte".into(),
                    Value::Number(stage.start_byte.to_string()),
                ),
                ("end_byte".into(), Value::Number(stage.end_byte.to_string())),
                ("complete".into(), Value::Bool(stage.complete)),
            ])
        })
        .collect();
    let cwd = env::current_dir().unwrap_or_default();
    let cwd_value = cwd.to_str().map_or_else(
        || Value::Bytes(cwd.as_os_str().as_bytes().to_vec()),
        |path| Value::String(path.into()),
    );
    let mut fields = vec![
        ("source".into(), Value::String(state.source().to_owned())),
        (
            "revision".into(),
            Value::Number(state.revision().to_string()),
        ),
        (
            "cursor_byte".into(),
            Value::Number(state.cursor().to_string()),
        ),
    ];
    if let Some(selection) = state.selection() {
        fields.push((
            "selection".into(),
            Value::Dict(vec![
                (
                    "start_byte".into(),
                    Value::Number(selection.start.to_string()),
                ),
                ("end_byte".into(), Value::Number(selection.end.to_string())),
            ]),
        ));
    }
    fields.push(("stages".into(), Value::Vector(stage_values)));
    if let Some(index) = stage_index {
        fields.push(("stage_index".into(), Value::Number(index.to_string())));
    }
    fields.push(("cwd".into(), cwd_value));
    Value::Dict(fields)
}

fn arg_as_str<'a>(arg: &'a Argument, label: &str) -> Result<&'a str, String> {
    match arg {
        Argument::Word(word) => word
            .to_str()
            .ok_or_else(|| format!("expected UTF-8 {label}")),
        Argument::Value(Value::String(text)) => Ok(text.as_str()),
        Argument::Value(Value::Number(text)) => Ok(text.as_str()),
        Argument::Value(_) => Err(format!("expected string {label}")),
    }
}

fn arg_to_value(arg: &Argument) -> Value {
    match arg {
        Argument::Value(value) => value.clone(),
        Argument::Word(word) => word.to_str().map_or_else(
            || Value::Bytes(word.as_bytes().to_vec()),
            |text| Value::String(text.into()),
        ),
    }
}

fn parse_revision(arg: &Argument) -> Result<u64, String> {
    let text = arg_as_str(arg, "revision")?;
    text.parse::<u64>()
        .map_err(|_| format!("invalid revision {text:?}"))
}

pub(super) struct BrowserAdapter<'a, 'shell> {
    pub keys: &'a KeymapConfig,
    pub shell: &'a RefCell<&'shell mut Shell>,
}

impl BrowserHooks for BrowserAdapter<'_, '_> {
    fn bindings(&self) -> &RefCell<Bindings> {
        &self.keys.bindings
    }

    fn chord_timeout(&self) -> Duration {
        chord_timeout(&self.shell.borrow())
    }

    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
        binding_action(&self.shell.borrow(), words)
    }

    fn run_binding(&mut self, words: &[OsString], map: BindingMap) -> io::Result<BindingRun> {
        let mut shell = self.shell.borrow_mut();
        let (result, actions) = self.keys.run(&mut shell, None, words, map);
        if let Err(error) = result {
            eprintln!("rcrs: {error}");
            shell.set_status(1);
        } else {
            super::display_data_result(&mut shell);
        }
        if let Err(error) = self.keys.sync_legacy(&shell) {
            eprintln!("rcrs: bindings: {error}");
        }
        Ok(BindingRun {
            actions,
            exited: shell.exited(),
            refresh: true,
            ..BindingRun::default()
        })
    }
}

pub(super) fn binding_action(shell: &Shell, words: &[OsString]) -> Option<EditorAction> {
    let (shadow, action) = match words {
        [name, action] if name == "editor" => (name, action),
        [name, builtin, action] if name == "builtin" && builtin == "editor" => (name, action),
        _ => return None,
    };
    if shell.functions().any(|name| name == shadow.as_bytes()) {
        return None;
    }
    EditorAction::parse(action)
}

pub(crate) fn chord_timeout(shell: &Shell) -> Duration {
    shell
        .variable(b"rcrs_chord_timeout_ms")
        .and_then(|words| {
            let [word] = words.as_slice() else {
                return None;
            };
            word.to_str()?
                .parse::<u32>()
                .ok()
                .filter(|value| *value > 0)
        })
        .map(|timeout| Duration::from_millis(timeout.into()))
        .unwrap_or(DEFAULT_CHORD_TIMEOUT)
}

fn publish(shell: &mut Shell, value: Value) -> Result<(), String> {
    if shell.structured_data() {
        shell.set_data_result(value);
    } else {
        println!("{}", data::encode("rcrs", &value)?);
    }
    Ok(())
}
