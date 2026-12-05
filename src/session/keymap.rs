use rcrs::core::Shell;
use rcrs::data::{self, Value};
use rcrs::editor::{
    ACTIONS, BindingMap, BindingRun, Bindings, BrowserHooks, DEFAULT_CHORD_TIMEOUT, EditorAction,
};
use std::cell::{Cell, RefCell, RefMut};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct KeymapConfig {
    pub bindings: RefCell<Bindings>,
    pub active: Cell<Option<BindingMap>>,
    pub base: Cell<Option<BindingMap>>,
    pub actions: RefCell<Option<Vec<EditorAction>>>,
    legacy: RefCell<Vec<OsString>>,
}

impl KeymapConfig {
    pub fn run(
        &self,
        shell: &mut Shell,
        words: &[OsString],
        map: BindingMap,
    ) -> (Result<i32, rcrs::core::Error>, Vec<EditorAction>) {
        let previous_map = self.active.replace(Some(map));
        let previous_actions = self.actions.replace(Some(Vec::new()));
        let result = shell.run_words(words);
        let actions = self.actions.replace(previous_actions).unwrap_or_default();
        self.active.set(previous_map);
        (result, actions)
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

    pub fn editor(&self, shell: &mut Shell, args: &[OsString]) -> Result<(), String> {
        let [word] = args else {
            return Err("usage: editor ACTION | editor actions".into());
        };
        if word == "actions" {
            let actions = ACTIONS
                .iter()
                .map(|(name, description)| {
                    let action =
                        EditorAction::parse(OsStr::new(name)).expect("registered editor action");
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
            return publish(shell, Value::Vector(actions));
        }
        let action =
            EditorAction::parse(word).ok_or_else(|| format!("unknown editor action {word:?}"))?;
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
        let (result, actions) = self.keys.run(&mut shell, words, map);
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
