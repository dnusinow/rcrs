use super::{Argument, Bytes, Shell};
use crate::core::{Error, syntax::Command};
use crate::data::{Value, operations};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::sync::atomic::{AtomicU64, Ordering};

/// Names remain qualified in the evaluator's existing separate binding tables.
/// Imports store binding keys, never the current contents of a member.
#[derive(Default)]
pub(super) struct Namespaces {
    pub(super) active: Bytes,
    names: HashMap<Bytes, u64>,
    variable_imports: HashMap<Bytes, Bytes>,
    function_imports: HashMap<Bytes, Bytes>,
    pub(super) capture: Option<(Bytes, Bytes)>,
}

static NEXT_NAMESPACE: AtomicU64 = AtomicU64::new(1);

pub(super) fn split(name: &[u8]) -> Option<(&[u8], &[u8])> {
    let offset = name.iter().position(|byte| *byte == b':')?;
    let (prefix, member) = name.split_at(offset);
    Some((
        if prefix.is_empty() { b"rcrs" } else { prefix },
        &member[1..],
    ))
}

fn qualify(namespace: &[u8], name: &[u8]) -> Bytes {
    if namespace.is_empty() {
        name.to_vec()
    } else {
        [namespace, b":", name].concat()
    }
}

pub(super) fn library_members() -> impl Iterator<Item = &'static [u8]> {
    operations::OPERATIONS
        .iter()
        .copied()
        .chain([b"to".as_slice(), b"ref"])
}

pub(super) fn is_library_name(name: &[u8]) -> bool {
    split(name).is_some_and(|(namespace, member)| {
        namespace == b"rcrs" && library_members().any(|name| name == member)
    })
}

pub(super) const CAPTURE_PREFIX: &[u8] = b"\0capture-";

pub(super) fn special(name: &[u8]) -> bool {
    matches!(
        name,
        b"*" | b"status"
            | b"bqstatus"
            | b"pid"
            | b"apid"
            | b"apids"
            | b"path"
            | b"PATH"
            | b"cdpath"
            | b"ifs"
            | b"home"
            | b"HOME"
            | b"prompt"
            | b"version"
            | b"SHELL"
            | b"RCRS_COMPAT"
            | b"RCRS_DIALECT"
            | b"RCRS_HISTORY_SIZE"
            | b"RCRS_HISTORY_PERSIST"
            | b"rcrs_autocd"
            | b"rcrs_history_private"
            | b"rcrs_keymap"
            | b"rcrs_prefix_hints"
            | b"rcrs_picker_provider"
            | b"rcrs_abbreviations"
            | b"rcrs_bindings"
            | b"rcrs_chord_timeout_ms"
            | b"rcrs_prompt_glyphs"
            | b"RCRS_TERMINAL_INTEGRATION"
    ) || (!name.is_empty() && name.iter().all(u8::is_ascii_digit))
        || super::SEPARATORS.iter().any(|(key, _)| *key == name)
}

impl Namespaces {
    fn ensure(&mut self, name: &[u8]) -> u64 {
        *self
            .names
            .entry(name.to_vec())
            .or_insert_with(|| NEXT_NAMESPACE.fetch_add(1, Ordering::Relaxed))
    }

    fn name(&self, id: u64) -> Option<&[u8]> {
        self.names
            .iter()
            .find_map(|(name, value)| (*value == id).then_some(name.as_slice()))
    }
}

impl Shell {
    pub(super) fn namespace_active(&self) -> Bytes {
        self.structured
            .as_ref()
            .map(|s| s.namespaces.active.clone())
            .unwrap_or_default()
    }

    pub(super) fn enter_namespace(&mut self, name: Bytes) -> Bytes {
        std::mem::replace(
            &mut self.structured.as_mut().unwrap().namespaces.active,
            name,
        )
    }

    pub(super) fn definition_name(&mut self, name: Bytes, function: bool) -> Bytes {
        if self.structured.is_none() {
            return name;
        }
        if let Some((namespace, member)) = split(&name) {
            self.structured
                .as_mut()
                .unwrap()
                .namespaces
                .ensure(namespace);
            qualify(namespace, member)
        } else if !function && special(&name) {
            name
        } else if !function && let Some(key) = self.capture_key(&name) {
            key
        } else {
            qualify(&self.namespace_active(), &name)
        }
    }

    pub(super) fn root_capture_prefix(&self) -> Option<&[u8]> {
        let state = self.structured.as_ref()?;
        let (namespace, prefix) = state.namespaces.capture.as_ref()?;
        (namespace.is_empty() && state.namespaces.active.is_empty()).then_some(prefix)
    }

    fn capture_key(&self, name: &[u8]) -> Option<Bytes> {
        let state = self.structured.as_ref()?;
        let (namespace, prefix) = state.namespaces.capture.as_ref()?;
        (namespace == &state.namespaces.active && split(name).is_none() && !special(name))
            .then(|| [prefix.as_slice(), name].concat())
    }

    pub(super) fn visible_variable_names(&self) -> Vec<Bytes> {
        let state = self.structured.as_ref().unwrap();
        let active = &state.namespaces.active;
        let mut names: Vec<_> = self
            .vars
            .keys()
            .chain(state.bindings.keys())
            .chain(state.namespaces.variable_imports.keys())
            .filter_map(|key| {
                if key.starts_with(CAPTURE_PREFIX) {
                    return None;
                }
                match split(key) {
                    Some((ns, member)) if ns == active => Some(member.to_vec()),
                    Some(_) => None,
                    None => Some(key.clone()),
                }
            })
            .collect();
        if let Some((namespace, prefix)) = &state.namespaces.capture
            && namespace == active
        {
            names.extend(
                self.vars
                    .keys()
                    .chain(state.bindings.keys())
                    .filter_map(|key| key.strip_prefix(prefix.as_slice()).map(<[u8]>::to_vec)),
            );
        }
        names.retain(|name| !special(name));
        names.sort();
        names.dedup();
        names
    }

    fn has_binding_key(&self, key: &[u8], function: bool) -> bool {
        let state = self.structured.as_ref().unwrap();
        if function {
            state.named_functions.contains_key(key)
        } else {
            self.vars.contains_key(key) || state.bindings.contains_key(key)
        }
    }

    /// Return the actual storage key and whether an alias was selected.
    pub(super) fn resolve_name(&self, name: &[u8], function: bool) -> (Bytes, bool) {
        let Some(state) = &self.structured else {
            return (name.to_vec(), false);
        };
        if !function && (special(name) || name.starts_with(CAPTURE_PREFIX)) {
            return (name.to_vec(), false);
        }
        if !function && let Some(key) = self.capture_key(name) {
            return (key, false);
        }
        let imports = if function {
            &state.namespaces.function_imports
        } else {
            &state.namespaces.variable_imports
        };
        let explicit = split(name);
        let local = explicit
            .map(|(ns, member)| qualify(ns, member))
            .unwrap_or_else(|| qualify(&state.namespaces.active, name));
        for key in std::iter::once(local).chain(explicit.is_none().then(|| name.to_vec())) {
            if self.has_binding_key(&key, function) {
                return (key, false);
            }
            if let Some(target) = imports.get(&key) {
                return (target.clone(), true);
            }
            if explicit.is_some() {
                return (key, false);
            }
        }
        (name.to_vec(), false)
    }

    /// The explicit builtin escape bypasses local named functions but
    /// still respects the active namespace's import bindings.
    pub(super) fn imported_function_key(&self, name: &[u8]) -> Option<&[u8]> {
        let state = self.structured.as_ref()?;
        let imports = &state.namespaces.function_imports;
        let local = qualify(&state.namespaces.active, name);
        imports
            .get(&local)
            .or_else(|| imports.get(name))
            .map(Vec::as_slice)
    }

    pub(super) fn visible_aliases(&self, function: bool) -> impl Iterator<Item = &[u8]> {
        self.structured.iter().flat_map(move |state| {
            let imports = if function {
                &state.namespaces.function_imports
            } else {
                &state.namespaces.variable_imports
            };
            imports.iter().filter_map(move |(key, target)| {
                if self.has_binding_key(key, function) || !self.has_binding_key(target, function) {
                    return None;
                }
                let member = match split(key) {
                    None => key.as_slice(),
                    Some((namespace, member)) if namespace == state.namespaces.active => member,
                    Some(_) => return None,
                };
                let (resolved, is_alias) = self.resolve_name(member, function);
                (is_alias && resolved == *target).then_some(member)
            })
        })
    }

    pub(super) fn missing_alias(&self, name: &[u8], function: bool) -> bool {
        let (name, alias) = self.resolve_name(name, function);
        alias && !self.has_binding_key(&name, function)
    }

    pub(super) fn initialize_namespace_library(&mut self) {
        self.structured.as_mut().unwrap().namespaces.ensure(b"rcrs");
        for member in library_members() {
            self.define_library_callable(qualify(b"rcrs", member), member.to_vec());
        }
    }

    fn namespace_argument(&mut self, arg: &Argument, create: bool) -> Result<(Bytes, u64), Error> {
        let state = self.structured.as_mut().unwrap();
        match arg {
            Argument::Value(Value::Namespace(id)) => {
                let name = state
                    .namespaces
                    .name(*id)
                    .ok_or_else(|| Error::runtime("unknown namespace handle"))?;
                Ok((name.to_vec(), *id))
            }
            Argument::Word(word) => {
                let name = word.as_bytes();
                if name.is_empty() || name.iter().any(|byte| b":/\0".contains(byte)) {
                    return Err(Error::runtime(
                        "namespace name must be nonempty and cannot contain colons, slashes, or NUL",
                    ));
                }
                let id =
                    if create {
                        state.namespaces.ensure(name)
                    } else {
                        *state.namespaces.names.get(name).ok_or_else(|| {
                            Error::runtime(format!("unknown namespace {:?}", word))
                        })?
                    };
                Ok((name.to_vec(), id))
            }
            _ => Err(Error::runtime(
                "namespace requires a name or namespace handle",
            )),
        }
    }

    pub(super) fn namespace_command(&mut self, args: &[Argument]) -> Result<(), Error> {
        let [argument] = args else {
            return Err(Error::runtime("usage: namespace NAME"));
        };
        let (_, id) = self.namespace_argument(argument, false)?;
        self.set_data_result(Value::Namespace(id));
        self.set_status(0);
        Ok(())
    }

    pub(super) fn namespace_group(
        &mut self,
        argument: &super::Word,
        body: &Command,
        bind_result: bool,
    ) -> Result<(), Error> {
        let args = self.typed_arguments(std::slice::from_ref(argument))?;
        let [arg] = args.as_slice() else {
            return Err(Error::runtime("namespace group requires one namespace"));
        };
        let (name, _) = self.namespace_argument(arg, true)?;
        let previous = self.enter_namespace(name);
        let captured = self.structured.as_mut().unwrap().namespaces.capture.take();
        let result = self.eval_mode(body, bind_result);
        self.structured.as_mut().unwrap().namespaces.capture = captured;
        self.enter_namespace(previous);
        result
    }

    fn members(&self, namespace: &[u8], function: bool) -> Vec<(Bytes, Bytes)> {
        let state = self.structured.as_ref().unwrap();
        let keys: Vec<_> = if function {
            state.named_functions.keys().collect()
        } else {
            self.vars.keys().chain(state.bindings.keys()).collect()
        };
        let mut result: Vec<_> = keys
            .into_iter()
            .filter_map(|key| {
                let (ns, member) = split(key)?;
                (ns == namespace).then(|| (member.to_vec(), key.clone()))
            })
            .collect();
        result.sort();
        result.dedup();
        result
    }

    pub(super) fn import_namespace(&mut self, args: &[Argument]) -> Result<(), Error> {
        let Some((namespace, requested)) = args.split_first() else {
            return Err(Error::runtime("usage: import NAME [MEMBER ...]"));
        };
        let (namespace, _) = self.namespace_argument(namespace, false)?;
        let active = self.namespace_active();
        let requested = requested
            .iter()
            .map(|arg| arg.bytes().map(<[u8]>::to_vec))
            .collect::<Result<Vec<_>, _>>()?;
        let mut pending = Vec::new();
        for function in [false, true] {
            for (member, target) in self.members(&namespace, function) {
                if requested.is_empty() || requested.contains(&member) {
                    let local = qualify(&active, &member);
                    if local == target {
                        continue;
                    }
                    let state = self.structured.as_ref().unwrap();
                    let imports = if function {
                        &state.namespaces.function_imports
                    } else {
                        &state.namespaces.variable_imports
                    };
                    if imports
                        .get(&local)
                        .is_some_and(|existing| *existing != target)
                    {
                        return Err(Error::runtime(format!(
                            "conflicting import {:?}",
                            OsStr::from_bytes(&member)
                        )));
                    }
                    pending.push((function, local, target));
                }
            }
        }
        for member in requested {
            if ![false, true]
                .into_iter()
                .any(|function| self.has_binding_key(&qualify(&namespace, &member), function))
            {
                return Err(Error::runtime(format!(
                    "missing namespace member {:?}",
                    OsStr::from_bytes(&member)
                )));
            }
        }
        let state = self.structured.as_mut().unwrap();
        for (function, local, target) in pending {
            let imports = if function {
                &mut state.namespaces.function_imports
            } else {
                &mut state.namespaces.variable_imports
            };
            imports.insert(local, target);
        }
        self.set_status(0);
        Ok(())
    }

    pub(super) fn namespace_snapshot(&self, id: u64) -> Result<Value, String> {
        let state = self.structured.as_ref().ok_or("unknown namespace handle")?;
        let namespace = state
            .namespaces
            .name(id)
            .ok_or("unknown namespace handle")?;
        let mut sections = vec![(
            "name".to_owned(),
            operations::as_value(&Argument::Word(OsString::from_vec(namespace.to_vec())))?,
        )];
        for (function, label) in [(false, "variables"), (true, "functions")] {
            let mut entries = Vec::new();
            for (member, key) in self.members(namespace, function) {
                let name =
                    String::from_utf8(member).map_err(|_| "namespace member name is not UTF-8")?;
                let value = if function {
                    Value::Function(state.named_functions[&key])
                } else {
                    let slots = self.lookup_slots(&key).unwrap_or_default();
                    if slots.len() == 1 {
                        operations::as_value(&slots[0])?
                    } else {
                        super::structured::list_value(slots)
                    }
                };
                entries.push((name, value));
            }
            sections.push((label.to_owned(), Value::Dict(entries)));
        }
        Ok(Value::Dict(sections))
    }
}
