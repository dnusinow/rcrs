//! Native child state is prepared as a complete, validated snapshot before exec.
use super::{Argument, Bytes, Command, Error, Shell, environment, format, namespaces, syntax};
use crate::data;
use environment::{DefinitionBody, ExportedBinding, NamedDefinition, NativeChild, WireBytes};
use std::collections::{HashMap, HashSet};

pub(super) fn unexportable_variable(name: &[u8]) -> bool {
    matches!(
        name,
        b"*" | b"0" | b"status" | b"pid" | b"apid" | b"apids" | b"bqstatus"
    )
}

fn valid_namespace(name: &[u8]) -> bool {
    !name.is_empty() && !name.iter().any(|byte| b":\0".contains(byte))
}

fn valid_binding(name: &[u8]) -> bool {
    !name.is_empty()
        && !name.contains(&0)
        && namespaces::split(name).is_none_or(|(scope, member)| {
            name.first() != Some(&b':') && valid_namespace(scope) && !member.is_empty()
        })
}

fn valid_export(name: &[u8]) -> bool {
    valid_binding(name)
        && !unexportable_variable(name)
        && !matches!(name, b"RCRS_DIALECT" | b"RCRS_COMPAT" | b"version")
        && !name.iter().all(u8::is_ascii_digit)
        && !super::SEPARATORS.iter().any(|(key, _)| *key == name)
}

fn validate_imports(imports: Vec<(WireBytes, WireBytes)>) -> Result<HashMap<Bytes, Bytes>, String> {
    let mut result = HashMap::new();
    for (WireBytes(name), WireBytes(target)) in imports {
        if !valid_binding(&name)
            || !valid_binding(&target)
            || name == target
            || namespaces::split(&target).is_none()
            || result.insert(name, target).is_some()
        {
            return Err("invalid or duplicate namespace import".into());
        }
    }
    Ok(result)
}

impl Shell {
    pub(super) fn export_command(&mut self, args: &[Bytes]) -> Result<(), Error> {
        let (name, remove) = match args {
            [name] if name != b"-n" => (name, false),
            [flag, name] if flag == b"-n" => (name, true),
            _ => return Err(Error::runtime("usage: export [-n] NAME")),
        };
        let (mut key, alias) = self.resolve_name(name, false);
        let state = self.structured.as_ref().unwrap();
        if !alias
            && !self.vars.contains_key(&key)
            && !state.bindings.contains_key(&key)
            && !state.exported_bindings.contains(&key)
            && namespaces::split(name).is_none()
            && !namespaces::special(name)
        {
            key = namespaces::qualify(&state.namespaces.active, name);
        }
        let captured_key = key
            .starts_with(namespaces::CAPTURE_PREFIX)
            .then_some(key.as_slice());
        let qualified = captured_key
            .and_then(|key| {
                state
                    .namespaces
                    .capture
                    .as_ref()
                    .and_then(|(_, prefix)| key.strip_prefix(prefix.as_slice()))
            })
            .unwrap_or(&key);
        if !valid_export(qualified) {
            return Err(Error::runtime(
                "export requires a transferable variable name",
            ));
        }
        let qualified = qualified.to_vec();
        if remove {
            self.structured
                .as_mut()
                .unwrap()
                .exported_bindings
                .remove(&qualified);
        } else {
            self.serialize_binding(&key, &qualified)?;
            self.structured
                .as_mut()
                .unwrap()
                .exported_bindings
                .insert(qualified);
        }
        self.set_status(0);
        Ok(())
    }

    fn serialize_export(&self, name: &[u8]) -> Result<Option<String>, Error> {
        if namespaces::split(name).is_none()
            && !namespaces::special(name)
            && let Some(prefix) = self.root_capture_prefix()
        {
            return self.serialize_binding(&[prefix, name].concat(), name);
        }
        self.serialize_binding(name, name)
    }

    fn serialize_binding(&self, key: &[u8], name: &[u8]) -> Result<Option<String>, Error> {
        let state = self.structured.as_ref().unwrap();
        let Some(binding) = state.bindings.get(key) else {
            // Ordinary words already have their own entries. Retain the mark
            // so a later structured assignment in a child is exported too.
            return Ok(None);
        };
        let error = |reason: &str| {
            Error::runtime(format!(
                "export {}: {reason}",
                super::super::display_text(name)
            ))
        };
        let [Argument::Value(value)] = binding.slots.as_slice() else {
            return Err(error("expected one serializable structured value"));
        };
        let encoded = data::encode("rcrs", value).map_err(|err| error(&err))?;
        data::parse("rcrs", encoded.as_bytes()).map_err(|err| error(&err))?;
        Ok(Some(encoded))
    }

    pub(super) fn validate_structured_exports(&self) -> Result<(), Error> {
        if let Some(state) = &self.structured {
            for name in &state.exported_bindings {
                self.serialize_export(name)?;
            }
        }
        Ok(())
    }

    pub(super) fn native_child_environment(&self) -> Result<Option<String>, Error> {
        let Some(state) = &self.structured else {
            return Ok(None);
        };
        let child: NativeChild = NativeChild {
            namespaces: state
                .namespaces
                .names
                .keys()
                .cloned()
                .map(WireBytes)
                .collect(),
            function_imports: state
                .namespaces
                .function_imports
                .clone()
                .into_iter()
                .map(|(k, v)| (WireBytes(k), WireBytes(v)))
                .collect(),
            variable_imports: state
                .namespaces
                .variable_imports
                .clone()
                .into_iter()
                .map(|(k, v)| (WireBytes(k), WireBytes(v)))
                .collect(),
            functions: state
                .named_definitions()
                .filter_map(|(name, body, namespace, builtin)| {
                    if namespaces::is_library_name(name) {
                        return None;
                    }
                    Some(NamedDefinition {
                        name: WireBytes(name.clone()),
                        namespace: WireBytes(namespace.to_vec()),
                        body: builtin.map_or_else(
                            || {
                                DefinitionBody::Source(WireBytes(format::function_body(
                                    body,
                                    self.dialect,
                                )))
                            },
                            |name| DefinitionBody::Builtin(WireBytes(name.to_vec())),
                        ),
                    })
                })
                .collect(),
            exports: state
                .exported_bindings
                .iter()
                .map(|key| {
                    Ok(ExportedBinding {
                        name: WireBytes(key.clone()),
                        value: self.serialize_export(key)?,
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?,
        };
        if child
            .namespaces
            .iter()
            .all(|namespace| namespace.0 == b"rcrs")
            && child.function_imports.is_empty()
            && child.variable_imports.is_empty()
            && child.functions.is_empty()
            && child.exports.is_empty()
        {
            return Ok(None);
        }
        environment::encode_native_child(&child, self.dialect)
            .map(Some)
            .map_err(Error::runtime)
    }

    pub(super) fn import_native_child(
        &mut self,
        bytes: &[u8],
        import_functions: bool,
    ) -> Result<(), Error> {
        self.load_native_child(bytes, import_functions)
            .map_err(|message| Error::runtime(format!("native child environment: {message}")))
    }

    fn load_native_child(&mut self, bytes: &[u8], import_functions: bool) -> Result<(), String> {
        let child = environment::decode_native_child(bytes, self.dialect, import_functions)?;
        let mut namespaces = child
            .namespaces
            .into_iter()
            .map(|wb| wb.0)
            .collect::<HashSet<_>>();
        if namespaces.iter().any(|name| !valid_namespace(name)) {
            return Err("invalid namespace name".into());
        }
        let variable_imports = validate_imports(child.variable_imports)?;
        let mut exports = HashMap::new();
        for export in child.exports {
            let name = export.name.0;
            if !valid_export(&name) {
                return Err("invalid structured export name".into());
            }
            let value = export
                .value
                .map(|text| data::parse("rcrs", text.as_bytes()))
                .transpose()?;
            if exports.insert(name, value).is_some() {
                return Err("duplicate structured export".into());
            }
        }
        let mut definitions = HashMap::new();
        for function in child.functions {
            let name = function.name.0;
            let namespace = function.namespace.0;
            if !valid_binding(&name)
                || namespaces::is_library_name(&name)
                || (!namespace.is_empty() && !valid_namespace(&namespace))
            {
                return Err("invalid inherited function name or namespace".into());
            }
            let (body, builtin) = match function.body {
                DefinitionBody::Source(WireBytes(bytes)) => {
                    if !bytes.starts_with(b"{") {
                        return Err("expected an inherited function body".into());
                    }
                    let source = [b"fn _inherited ".as_slice(), &bytes].concat();
                    let parsed = syntax::parse_with_data(&source, self.dialect, true)
                        .map_err(|err| format!("invalid inherited function: {err}"))?;
                    let Command::List(mut commands) = parsed else {
                        return Err("expected one inherited function definition".into());
                    };
                    if commands.len() != 1 {
                        return Err("expected one inherited function definition".into());
                    }
                    let Command::Function(_, Some(body), _) = commands.remove(0) else {
                        return Err("expected one inherited function definition".into());
                    };
                    (*body, None)
                }
                DefinitionBody::Builtin(WireBytes(operation)) => {
                    if !namespaces::library_members().any(|member| member == operation) {
                        return Err("unknown inherited library callable".into());
                    }
                    (Command::List(Vec::new()), Some(operation))
                }
            };
            if !namespace.is_empty() {
                namespaces.insert(namespace.clone());
            }
            if definitions
                .insert(name, (body, namespace, builtin))
                .is_some()
            {
                return Err("duplicate inherited function".into());
            }
        }
        let function_imports = validate_imports(child.function_imports)?;
        // Commit only after definitions, alias keys and passive data validate.
        let state = self.structured.as_mut().unwrap();
        for namespace in namespaces {
            state.namespaces.ensure(&namespace);
        }
        state.namespaces.variable_imports = variable_imports;
        state.namespaces.function_imports = function_imports;
        for (name, value) in exports {
            self.structured
                .as_mut()
                .unwrap()
                .exported_bindings
                .insert(name.clone());
            if let Some(value) = value {
                self.assign_slots(name, vec![Argument::Value(value)]);
            }
        }
        for (name, (body, namespace, builtin)) in definitions {
            self.invalid_functions.remove(&name);
            self.install_named_callable(name, body, namespace, builtin);
        }
        Ok(())
    }
}
