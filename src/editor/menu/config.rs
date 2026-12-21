use crate::data::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;

#[derive(Clone, Debug, Default)]
pub struct MenuDefinition {
    pub query: bool,
    pub render: Option<String>,
    pub update: Option<String>,
    pub matcher: Option<String>,
    pub annotate: Option<String>,
}

impl MenuDefinition {
    fn value(&self) -> Value {
        let offer = if self.query { "query" } else { "standard" };
        let mut fields = vec![("offer".into(), string(offer))];
        for (key, name) in [
            ("render", &self.render),
            ("update", &self.update),
            ("match", &self.matcher),
            ("annotate", &self.annotate),
        ] {
            if let Some(name) = name {
                fields.push((key.into(), string(name)));
            }
        }
        Value::Dict(fields)
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedMenu {
    pub name: String,
    pub route: Option<String>,
    pub definition: MenuDefinition,
    pub bindings: BTreeMap<String, Vec<String>>,
}

impl Default for ResolvedMenu {
    fn default() -> Self {
        Self {
            name: "stock".into(),
            route: None,
            definition: MenuDefinition::default(),
            bindings: BTreeMap::new(),
        }
    }
}

impl ResolvedMenu {
    pub(in crate::editor) fn is_programmed(&self) -> bool {
        self.name != "stock"
            || self.definition.matcher.is_some()
            || self.definition.annotate.is_some()
    }
}

#[derive(Default)]
pub struct MenuRegistry {
    definitions: BTreeMap<String, MenuDefinition>,
    routes: BTreeMap<String, String>,
    bindings: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    matchers: BTreeMap<String, String>,
    annotators: BTreeMap<String, String>,
    route_generation: u64,
}

impl MenuRegistry {
    pub fn frontend_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once("stock").chain(self.definitions.keys().map(String::as_str))
    }

    pub fn has_frontend(&self, name: &str) -> bool {
        name == "stock" || self.definitions.contains_key(name)
    }

    pub fn route_contexts(&self) -> impl Iterator<Item = &str> {
        self.routes.keys().map(String::as_str)
    }

    /// Inspect the exact selection without walking parent contexts.
    pub fn explicit_route(&self, context: &str) -> Option<&str> {
        self.routes.get(context).map(String::as_str)
    }

    pub fn valid_context(context: &str) -> bool {
        !context.contains('\0') && !context.split('.').any(str::is_empty)
    }

    pub fn route_generation(&self) -> u64 {
        self.route_generation
    }

    pub fn set_route(&mut self, context: &str, name: Option<&str>) -> Result<(), String> {
        if !Self::valid_context(context) {
            return Err("invalid menu context".into());
        }
        if let Some(name) = name
            && !self.has_frontend(name)
        {
            return Err(format!("unknown frontend {name}"));
        }
        if self.explicit_route(context) != name {
            match name {
                Some(name) => self.routes.insert(context.into(), name.into()),
                None => self.routes.remove(context),
            };
            self.route_generation = self.route_generation.wrapping_add(1);
        }
        Ok(())
    }

    pub fn define(&mut self, name: &str, value: &Value) -> Result<(), String> {
        if name.is_empty() || name == "stock" {
            return Err("expected a frontend name other than stock".into());
        }
        let Value::Dict(fields) = value else {
            return Err("expected a frontend definition dictionary".into());
        };
        let mut definition = MenuDefinition::default();
        for (key, value) in fields {
            let Value::String(value) = value else {
                return Err(format!("{key} requires a string"));
            };
            if value.is_empty() || value.contains('\0') {
                return Err(format!("invalid value for {key}"));
            }
            match (key.as_str(), value.as_str()) {
                ("offer", "query") => definition.query = true,
                ("offer", "standard") => definition.query = false,
                ("render", _) => definition.render = Some(value.clone()),
                ("update", _) => definition.update = Some(value.clone()),
                ("match", _) => definition.matcher = Some(value.clone()),
                ("annotate", _) => definition.annotate = Some(value.clone()),
                _ => return Err(format!("invalid frontend field {key}")),
            }
        }
        self.definitions.insert(name.into(), definition);
        Ok(())
    }

    pub fn resolve(&self, context: &str) -> ResolvedMenu {
        self.resolve_with(context, None)
    }

    /// Resolve a hypothetical exact route, retaining the real contextual
    /// matcher and annotator overrides without publishing a route change.
    pub fn preview_route(&self, context: &str, name: Option<&str>) -> Result<ResolvedMenu, String> {
        if !Self::valid_context(context) {
            return Err("invalid menu context".into());
        }
        if let Some(name) = name
            && !self.has_frontend(name)
        {
            return Err(format!("unknown frontend {name}"));
        }
        Ok(self.resolve_with(context, Some(name)))
    }

    fn resolve_with(&self, context: &str, proposed: Option<Option<&str>>) -> ResolvedMenu {
        let parents = std::iter::successors(Some(context), |context| {
            context.rsplit_once('.').map(|(parent, _)| parent)
        })
        .chain(std::iter::once("default"));
        let mut resolved = ResolvedMenu::default();
        for parent in parents.clone() {
            let name = if parent == context {
                proposed.unwrap_or_else(|| self.explicit_route(parent))
            } else {
                self.explicit_route(parent)
            };
            if let Some(name) = name {
                resolved = ResolvedMenu {
                    name: name.into(),
                    route: Some(parent.into()),
                    definition: self.definitions.get(name).cloned().unwrap_or_default(),
                    bindings: self.bindings.get(name).cloned().unwrap_or_default(),
                };
                break;
            }
        }
        for (overrides, function) in [
            (&self.matchers, &mut resolved.definition.matcher),
            (&self.annotators, &mut resolved.definition.annotate),
        ] {
            if let Some(name) = parents.clone().find_map(|parent| overrides.get(parent)) {
                *function = (name != "stock").then(|| name.clone());
            }
        }
        resolved
    }

    pub fn command(&mut self, args: &[OsString]) -> Result<Option<Value>, String> {
        let words = args
            .iter()
            .map(|arg| arg.to_str().ok_or("expected UTF-8 menu arguments"))
            .collect::<Result<Vec<_>, _>>()?;
        match words.as_slice() {
            ["bind", name, keys, action, tail @ ..] if tail.len() <= 1 => {
                if !self.definitions.contains_key(*name) {
                    return Err(format!("unknown frontend {name}"));
                }
                super::MenuAction::from_words(action, tail.first().copied())?;
                let sequence = crate::editor::bindings::parse_keys(std::ffi::OsStr::new(keys))?;
                if sequence.iter().any(|key| {
                    matches!(
                        key,
                        crate::editor::input::Event::Interrupt
                            | crate::editor::input::Event::Ctrl(b'z')
                    )
                }) {
                    return Err("terminal recovery keys are reserved".into());
                }
                let keys = crate::editor::bindings::key_sequence(&sequence);
                let mut bindings = crate::editor::Bindings::default();
                if let Some(existing) = self.bindings.get(*name) {
                    for other in existing.keys() {
                        let sequence =
                            crate::editor::bindings::parse_keys(std::ffi::OsStr::new(other))?;
                        bindings.set(
                            crate::editor::BindingMap::Completion,
                            sequence,
                            &["menu".into()],
                            false,
                        )?;
                    }
                }
                bindings.set(
                    crate::editor::BindingMap::Completion,
                    sequence,
                    &["menu".into()],
                    false,
                )?;
                let operation = std::iter::once(*action)
                    .chain(tail.iter().copied())
                    .map(str::to_owned)
                    .collect();
                self.bindings
                    .entry((*name).into())
                    .or_default()
                    .insert(keys, operation);
            }
            ["unbind", name, keys] => {
                if !self.definitions.contains_key(*name) {
                    return Err(format!("unknown frontend {name}"));
                }
                let keys = crate::editor::bindings::parse_keys(std::ffi::OsStr::new(keys))?;
                if let Some(bindings) = self.bindings.get_mut(*name) {
                    bindings.remove(&crate::editor::bindings::key_sequence(&keys));
                }
            }
            ["use", context, name] => {
                self.set_route(context, Some(name))?;
            }
            [operation @ ("match" | "annotate"), context, function] => {
                if context.split('.').any(str::is_empty) || function.is_empty() {
                    return Err("expected a menu context and function".into());
                }
                let overrides = if *operation == "match" {
                    &mut self.matchers
                } else {
                    &mut self.annotators
                };
                overrides.insert((*context).into(), (*function).into());
            }
            ["reset", context, operation @ ("match" | "annotate")] => {
                let overrides = if *operation == "match" {
                    &mut self.matchers
                } else {
                    &mut self.annotators
                };
                overrides.remove(*context);
            }
            ["reset", context] => {
                self.set_route(context, None)?;
            }
            ["list"] => {
                let definitions =
                    std::iter::once(("stock".into(), MenuDefinition::default().value()))
                        .chain(
                            self.definitions
                                .iter()
                                .map(|(name, definition)| (name.clone(), definition.value())),
                        )
                        .collect();
                let routes = self
                    .routes
                    .iter()
                    .map(|(context, name)| (context.clone(), string(name)))
                    .collect();
                return Ok(Some(Value::Dict(vec![
                    ("definitions".into(), Value::Dict(definitions)),
                    ("routes".into(), Value::Dict(routes)),
                ])));
            }
            ["show", context] => {
                let resolved = self.resolve(context);
                return Ok(Some(Value::Dict(vec![
                    ("context".into(), string(context)),
                    (
                        "route".into(),
                        resolved.route.as_deref().map_or(Value::Null, string),
                    ),
                    ("frontend".into(), string(&resolved.name)),
                    ("definition".into(), resolved.definition.value()),
                    (
                        "bindings".into(),
                        Value::Dict(
                            resolved
                                .bindings
                                .iter()
                                .map(|(keys, words)| {
                                    (
                                        keys.clone(),
                                        Value::Vector(
                                            words.iter().map(|word| string(word)).collect(),
                                        ),
                                    )
                                })
                                .collect(),
                        ),
                    ),
                ])));
            }
            _ => return Err("expected menu define, use, reset, list, or show".into()),
        }
        Ok(None)
    }
}

fn string(value: &str) -> Value {
    Value::String(value.into())
}
