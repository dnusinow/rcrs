use super::{Completion, PickerKind, picker};
use crate::data::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
mod config;
pub(super) mod preview;
pub use config::{MenuDefinition, MenuRegistry, ResolvedMenu};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CandidateId(pub(super) u64);

pub(super) struct CompletionMenu {
    pub(super) session_id: u64,
    pub(super) context: String,
    pub(super) frontend: Option<ResolvedMenu>,
    matched_snapshot: Option<Value>,
    annotations: Option<(Value, Value)>,
    pub(super) matching: bool,
    pub(super) private_state: Value,
    pub(super) lifecycle: VecDeque<&'static str>,
    pub(super) closing: bool,
    last_viewport: Option<(usize, usize)>,
    ids: Vec<CandidateId>,
    next_id: u64,
    pub(super) completion: Completion,
    pub(super) matches: Vec<usize>,
    pub(super) selected: usize,
    pub(super) query: Option<String>,
    pub(super) picker: Option<picker::Selection>,
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    use crate::editor::Choice;

    #[test]
    fn menu_key_replies_validate_action_arguments() {
        let reply = crate::data::parse("json", br#"{"action":"set-query","query":""}"#).unwrap();
        let (action, _) = MenuAction::from_value(&reply).unwrap();
        assert_eq!(action, MenuAction::Query(String::new()));
        let invalid = crate::data::parse("json", br#"{"action":"foreground"}"#).unwrap();
        assert!(MenuAction::from_value(&invalid).is_err());
    }

    #[test]
    fn menu_match_updates_order_atomically() {
        let mut menu = CompletionMenu::new(Completion {
            replace: 0..0,
            choices: ["east", "west"]
                .into_iter()
                .map(|value| Choice {
                    display: "Production".into(),
                    value: value.into(),
                    description: None,
                    group: None,
                })
                .collect(),
            common: None,
        });
        let west = Value::String("c1".into());
        menu.apply_matches(&Value::Vector(vec![west.clone()]))
            .unwrap();
        assert_eq!(menu.matches, vec![1]);
        assert!(
            menu.apply_matches(&Value::Vector(vec![west.clone(), west]))
                .is_err()
        );
        assert_eq!(menu.matches, vec![1]);
    }

    #[test]
    fn menu_render_rows_are_structured() {
        let value = crate::data::parse(
            "json",
            br#"{"rows":[[{"text":"main","role":"completion_selected"}]]}"#,
        )
        .unwrap();
        let rows = menu_rows(&value).unwrap();
        assert_eq!(rows[0][0].text, "main");
        assert_eq!(rows[0][0].role.as_deref(), Some("completion_selected"));
        assert!(menu_rows(&Value::Null).is_err());
    }

    #[test]
    fn program_rows_accepts_minimal_menu_hooks_only() {
        use crate::editor::{Keymap, MenuHooks, State};
        struct OnlyMenuHooks;

        impl MenuHooks for OnlyMenuHooks {
            fn menu_callback(
                &mut self,
                _session_id: u64,
                name: &str,
                _snapshot: Value,
            ) -> Option<Result<Value, String>> {
                assert_eq!(name, "render_menu");
                Some(Ok(crate::data::parse(
                    "json",
                    br#"{"rows":[[{"text":"isolated","role":"completion_selected"}]]}"#,
                )
                .unwrap()))
            }
        }

        let mut menu = CompletionMenu::new(Completion {
            replace: 0..0,
            choices: vec![Choice {
                value: "alpha".into(),
                display: "alpha".into(),
                description: None,
                group: None,
            }],
            common: None,
        });
        menu.frontend = Some(ResolvedMenu {
            name: "custom".into(),
            definition: MenuDefinition {
                render: Some("render_menu".into()),
                ..MenuDefinition::default()
            },
            ..ResolvedMenu::default()
        });
        let state = State::new(Keymap::Emacs);
        let mut hooks = OnlyMenuHooks;
        let rows = menu
            .program_rows(&state, &mut hooks, (80, 24))
            .unwrap()
            .unwrap();
        assert_eq!(rows[0][0].text, "isolated");
        assert_eq!(rows[0][0].role.as_deref(), Some("completion_selected"));
    }

    #[test]
    fn menu_routes_are_specific_atomic_and_inspectable() {
        let mut menus = MenuRegistry::default();
        menus
            .define(
                "ribbon",
                &Value::Dict(vec![("offer".into(), Value::String("query".into()))]),
            )
            .unwrap();
        menus
            .command(&["use".into(), "completion".into(), "ribbon".into()])
            .unwrap();
        menus
            .command(&["use".into(), "completion.path".into(), "stock".into()])
            .unwrap();
        assert_eq!(menus.resolve("completion.path").name, "stock");
        assert!(
            menus
                .define(
                    "ribbon",
                    &Value::Dict(vec![("offer".into(), Value::String("invalid".into()))])
                )
                .is_err()
        );
        menus
            .command(&["reset".into(), "completion.path".into()])
            .unwrap();
        let resolved = menus.resolve("completion.path");
        assert_eq!(resolved.route.as_deref(), Some("completion"));
        assert!(resolved.definition.query);
    }

    #[test]
    fn route_preview_resolves_proposed_frontend_and_inheritance_without_mutation() {
        let mut menus = MenuRegistry::default();
        menus
            .define(
                "custom",
                &Value::Dict(vec![("offer".into(), Value::String("query".into()))]),
            )
            .unwrap();
        menus
            .command(&[
                "bind".into(),
                "custom".into(),
                "ctrl-t".into(),
                "foreground".into(),
                "pick".into(),
            ])
            .unwrap();
        menus
            .command(&["match".into(), "completion".into(), "rank".into()])
            .unwrap();
        menus
            .command(&[
                "annotate".into(),
                "completion.path".into(),
                "describe".into(),
            ])
            .unwrap();
        menus.set_route("default", Some("custom")).unwrap();
        menus.set_route("completion.path", Some("stock")).unwrap();
        let generation = menus.route_generation();

        let inherited = menus.preview_route("completion.path", None).unwrap();
        assert_eq!(inherited.name, "custom");
        assert_eq!(inherited.route.as_deref(), Some("default"));
        assert_eq!(inherited.definition.matcher.as_deref(), Some("rank"));
        assert_eq!(inherited.definition.annotate.as_deref(), Some("describe"));
        assert_eq!(inherited.bindings["ctrl-t"], ["foreground", "pick"]);
        let proposed = menus
            .preview_route("completion.path", Some("custom"))
            .unwrap();
        assert_eq!(proposed.route.as_deref(), Some("completion.path"));
        assert_eq!(menus.preview_route("default", None).unwrap().name, "stock");
        assert!(
            menus
                .preview_route("completion.path", Some("missing"))
                .is_err()
        );
        assert_eq!(menus.resolve("completion.path").name, "stock");
        assert_eq!(menus.explicit_route("default"), Some("custom"));
        assert_eq!(menus.route_generation(), generation);
    }

    #[test]
    fn sample_menu_reports_marked_choices_without_changing_the_sample_draft() {
        use crate::editor::{Keymap, State, input::Event};
        let mut state = State::new(Keymap::Emacs);
        state.load("ls ".into());
        let original = state.source().to_owned();
        let sample = preview::sample("picker.file");
        assert!(sample.multiple);
        let mut menu = CompletionMenu::picker(PickerKind::MenuPreview {
            context: "picker.file".into(),
            draft: original.clone(),
            multiple: sample.multiple,
        });
        menu.receive_choices(Some(Completion {
            replace: 3..3,
            common: None,
            choices: sample.choices,
        }));
        let snapshot = menu.snapshot(&state, Value::Null, (100, 24));
        let Value::Dict(fields) = snapshot else {
            panic!("expected preview snapshot")
        };
        assert!(fields.contains(&("preview".into(), Value::Bool(true))));
        assert!(fields.contains(&("multiple".into(), Value::Bool(true))));
        assert!(fields.contains(&("context".into(), Value::String("picker.file".into()))));
        let first = menu.completion.choices[0].value.clone();
        let second = menu.completion.choices[1].value.clone();
        assert!(matches!(
            menu.picker_event(Event::Tab, &mut state),
            picker::Effect::Stay
        ));
        assert!(matches!(
            menu.picker_event(Event::Tab, &mut state),
            picker::Effect::Stay
        ));
        assert!(
            matches!(menu.picker_event(Event::Enter, &mut state), picker::Effect::Selected(value) if value == format!("{first}, {second}"))
        );
        assert_eq!(state.source(), original);
        assert!(
            preview::sample("picker.directory")
                .choices
                .iter()
                .all(|choice| choice.group.as_deref() == Some("Directories"))
        );
    }

    #[test]
    fn stale_id_does_not_resolve_to_reused_row() {
        fn choices(values: &[&str]) -> Completion {
            Completion {
                replace: 0..0,
                common: None,
                choices: values
                    .iter()
                    .map(|value| Choice {
                        value: (*value).into(),
                        display: "Production".into(),
                        description: None,
                        group: None,
                    })
                    .collect(),
            }
        }

        let mut menu = CompletionMenu::new(choices(&["prod-east", "prod-west"]));
        let old = menu.candidate_id(0);
        let west = menu.candidate_id(1);
        menu.matches.reverse();
        assert_eq!(menu.selected_id(), Some(west));
        assert_eq!(menu.match_index(west), Some(1));
        menu.replace_choices(choices(&["prod-new"]));
        assert_eq!(menu.match_index(old), None);
        assert_eq!(menu.match_index(west), None);
        assert_eq!(menu.match_index(menu.candidate_id(0)), Some(0));
    }
}

impl CompletionMenu {
    pub(super) fn new(completion: Completion) -> Self {
        static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);
        let mut menu = Self {
            session_id: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            context: "completion".into(),
            frontend: None,
            matched_snapshot: None,
            annotations: None,
            matching: false,
            private_state: Value::Dict(Vec::new()),
            lifecycle: VecDeque::from(["open"]),
            closing: false,
            last_viewport: None,
            ids: Vec::new(),
            next_id: 0,
            matches: Vec::new(),
            completion: Completion {
                replace: 0..0,
                choices: Vec::new(),
                common: None,
            },
            selected: 0,
            query: None,
            picker: None,
        };
        menu.replace_choices(completion);
        menu
    }

    pub(super) fn candidate_id(&self, index: usize) -> CandidateId {
        self.ids[index]
    }

    pub(super) fn selected_id(&self) -> Option<CandidateId> {
        self.matches
            .get(self.selected)
            .map(|&index| self.candidate_id(index))
    }

    pub(super) fn match_index(&self, id: CandidateId) -> Option<usize> {
        self.matches
            .iter()
            .copied()
            .find(|&index| self.candidate_id(index) == id)
    }

    pub(super) fn annotation(&self, index: usize) -> Option<&str> {
        let (_, Value::Dict(annotations)) = self.annotations.as_ref()? else {
            return None;
        };
        let id = format!("c{}", self.candidate_id(index).0);
        annotations.iter().find_map(|(key, value)| match value {
            Value::String(text) if *key == id => Some(text.as_str()),
            _ => None,
        })
    }

    pub(super) fn effective_bindings(&self, base: &super::Bindings) -> Option<super::Bindings> {
        let frontend = self.frontend.as_ref()?;
        (!frontend.bindings.is_empty()).then(|| base.with_menu_bindings(&frontend.bindings))
    }

    pub(super) fn ready(&self) -> bool {
        !self.matching
            && match &self.picker {
                Some(picker)
                    if self
                        .frontend
                        .as_ref()
                        .is_some_and(ResolvedMenu::is_programmed) =>
                {
                    !picker.loading
                }
                _ => true,
            }
    }

    pub(super) fn restore_stock(&mut self) {
        let selected = self.selected_id();
        self.frontend = Some(ResolvedMenu::default());
        self.lifecycle.clear();
        self.private_state = Value::Dict(Vec::new());
        self.annotations = None;
        self.update_matches();
        if let Some(id) = selected {
            self.select_id(id);
        }
    }

    pub(super) fn select_id(&mut self, id: CandidateId) -> bool {
        if let Some(index) = self.matches.iter().position(|&index| self.ids[index] == id) {
            self.selected = index;
            true
        } else {
            false
        }
    }

    pub(super) fn replace_choices(&mut self, completion: Completion) {
        let mut previous = HashMap::new();
        if self
            .picker
            .as_ref()
            .is_some_and(|selection| selection.kind == PickerKind::File)
        {
            previous.extend(
                self.completion
                    .choices
                    .iter()
                    .zip(self.ids.iter().copied())
                    .map(|(choice, id)| (choice.value.as_str(), id)),
            );
        }
        let selected = self.selected_id();
        self.ids = completion
            .choices
            .iter()
            .map(|choice| {
                previous.remove(choice.value.as_str()).unwrap_or_else(|| {
                    let id = CandidateId(self.next_id);
                    self.next_id += 1;
                    id
                })
            })
            .collect();
        self.completion = completion;
        self.update_matches();
        if let Some(id) = selected {
            self.select_id(id);
        }
    }

    pub(super) fn snapshot(
        &self,
        state: &super::State,
        cwd: Value,
        viewport: (usize, usize),
    ) -> Value {
        let string = |value: &str| Value::String(value.into());
        let id = |index: usize| format!("c{}", self.ids[index].0);
        let ids = |indices: &[usize]| {
            Value::Vector(
                indices
                    .iter()
                    .map(|&index| Value::String(id(index)))
                    .collect(),
            )
        };
        let rows = viewport
            .1
            .saturating_sub(state.source().lines().count().max(1))
            .clamp(1, 8);
        let start = self.selected.saturating_sub(rows - 1);
        let visible = self
            .matches
            .iter()
            .skip(start)
            .take(rows)
            .copied()
            .collect::<Vec<_>>();
        let items = self
            .completion
            .choices
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                (
                    id(index),
                    Value::Dict(vec![
                        (
                            "label".into(),
                            Value::String(super::render::visible(&choice.display)),
                        ),
                        (
                            "description".into(),
                            Value::String(super::render::visible(
                                choice.description.as_deref().unwrap_or_default(),
                            )),
                        ),
                        (
                            "group".into(),
                            Value::String(super::render::visible(
                                choice.group.as_deref().unwrap_or_default(),
                            )),
                        ),
                    ]),
                )
            })
            .collect();
        let picker = self.picker.as_ref();
        let marked = picker
            .map(|picker| {
                picker
                    .marked
                    .iter()
                    .filter_map(|value| {
                        self.completion
                            .choices
                            .iter()
                            .position(|choice| &choice.value == value)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Value::Dict(vec![
            ("context".into(), string(&self.context)),
            (
                "base_map".into(),
                string(super::BindingMap::from(state.mode()).name()),
            ),
            ("cwd".into(), cwd),
            ("buffer".into(), string(state.source())),
            ("cursor".into(), Value::Number(state.cursor().to_string())),
            (
                "query".into(),
                string(self.query.as_deref().unwrap_or_default()),
            ),
            ("filtering".into(), Value::Bool(self.query.is_some())),
            (
                "loading".into(),
                Value::Bool(picker.is_some_and(|picker| picker.loading)),
            ),
            (
                "multiple".into(),
                Value::Bool(picker.is_some_and(|picker| picker.kind.supports_multiple())),
            ),
            (
                "preview".into(),
                Value::Bool(
                    picker.is_some_and(|picker| {
                        matches!(picker.kind, PickerKind::MenuPreview { .. })
                    }),
                ),
            ),
            ("items".into(), Value::Dict(items)),
            ("ids".into(), ids(&(0..self.ids.len()).collect::<Vec<_>>())),
            ("matches".into(), ids(&self.matches)),
            (
                "selected".into(),
                Value::String(
                    self.selected_id()
                        .map(|id| format!("c{}", id.0))
                        .unwrap_or_default(),
                ),
            ),
            ("marked".into(), ids(&marked)),
            ("visible".into(), ids(&visible)),
            ("columns".into(), Value::Number(viewport.0.to_string())),
            ("rows".into(), Value::Number(rows.to_string())),
            ("state".into(), self.private_state.clone()),
            (
                "event".into(),
                Value::Dict(vec![("kind".into(), string("open"))]),
            ),
        ])
    }

    fn apply_matches(&mut self, result: &Value) -> Result<(), String> {
        let Value::Vector(ids) = result else {
            return Err("matcher must return a list of candidate IDs".into());
        };
        let selected = self.selected_id();
        let mut candidates: HashMap<_, _> = self
            .ids
            .iter()
            .enumerate()
            .map(|(index, id)| (format!("c{}", id.0), index))
            .collect();
        let matches = ids
            .iter()
            .map(|id| {
                let Value::String(id) = id else {
                    return Err("expected a candidate ID".to_string());
                };
                candidates
                    .remove(id)
                    .ok_or_else(|| format!("unknown or repeated candidate ID {id}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.matches = matches;
        self.selected = self
            .matches
            .iter()
            .position(|&index| Some(self.ids[index]) == selected)
            .unwrap_or(0);
        Ok(())
    }

    pub(super) fn program_rows(
        &mut self,
        state: &super::State,
        hooks: &mut impl super::MenuHooks,
        viewport: (usize, usize),
    ) -> Result<Option<Vec<Vec<MenuSpan>>>, String> {
        let definition = self.frontend.as_ref().unwrap().definition.clone();
        if definition.matcher.is_none()
            && definition.annotate.is_none()
            && definition.render.is_none()
            && definition.update.is_none()
        {
            hooks.cancel_menu_callback();
            return Ok(None);
        }
        if self
            .last_viewport
            .replace(viewport)
            .is_some_and(|previous| previous != viewport)
            && !self.lifecycle.contains(&"resize")
        {
            self.lifecycle.push_back("resize");
        }
        let mut snapshot = self.snapshot(state, hooks.menu_cwd(), viewport);
        if let Some(matcher) = &definition.matcher {
            let input = callback_snapshot(&snapshot, false);
            if self.matched_snapshot.as_ref() != Some(&input) {
                self.matching = true;
                let Some(result) = hooks.menu_callback(self.session_id, matcher, input.clone())
                else {
                    return Ok(None);
                };
                self.apply_matches(&result?)?;
                self.matched_snapshot = Some(input);
                self.matching = false;
                snapshot = self.snapshot(state, hooks.menu_cwd(), viewport);
            }
        }
        if let Some(updater) = &definition.update {
            while let Some(&event) = self.lifecycle.front() {
                let mut input = snapshot.clone();
                set_event(
                    &mut input,
                    Value::Dict(vec![("kind".into(), Value::String(event.into()))]),
                );
                let Some(result) = hooks.menu_callback(self.session_id, updater, input) else {
                    return Ok(None);
                };
                let (action, private_state) = MenuAction::from_value(&result?)?;
                match action {
                    MenuAction::Default | MenuAction::Stay => (),
                    MenuAction::Select(id) if self.select_id(id) => (),
                    MenuAction::Cancel => self.closing = true,
                    _ => return Err(format!("invalid action for menu event {event}")),
                }
                if let Some(private_state) = private_state {
                    self.private_state = private_state;
                }
                self.lifecycle.pop_front();
                hooks.cancel_menu_callback();
                if self.closing {
                    return Ok(None);
                }
                snapshot = self.snapshot(state, hooks.menu_cwd(), viewport);
            }
        } else {
            self.lifecycle.clear();
        }
        if let Some(annotator) = &definition.annotate {
            let input = callback_snapshot(&snapshot, true);
            if self.annotations.as_ref().map(|(snapshot, _)| snapshot) != Some(&input) {
                self.annotations = None;
                let Some(result) = hooks.menu_callback(self.session_id, annotator, input.clone())
                else {
                    return Ok(None);
                };
                let result = result?;
                let Value::Dict(values) = &result else {
                    return Err("annotator must return a dictionary".into());
                };
                let Value::Dict(fields) = &input else {
                    unreachable!()
                };
                let visible = fields
                    .iter()
                    .find_map(|(key, value)| (key == "visible").then_some(value));
                let Some(Value::Vector(ids)) = visible else {
                    unreachable!()
                };
                if values.iter().any(|(id, text)| {
                    !matches!(text, Value::String(_)) || !ids.contains(&Value::String(id.clone()))
                }) {
                    return Err("annotator must return text keyed by visible candidate IDs".into());
                }
                self.annotations = Some((input, result));
            }
            write_annotations(
                &mut snapshot,
                self.annotations.as_ref().map(|(_, value)| value).unwrap(),
            );
        }
        if let Some(renderer) = &definition.render {
            return hooks
                .menu_callback(self.session_id, renderer, snapshot)
                .map(|result| result.and_then(|value| menu_rows(&value)))
                .transpose();
        }
        hooks.cancel_menu_callback();
        Ok(None)
    }

    pub(super) fn navigate(&mut self, forward: bool) {
        let count = self.matches.len();
        if count > 0 {
            self.selected = if forward {
                (self.selected + 1) % count
            } else {
                (self.selected + count - 1) % count
            };
        }
    }

    pub(super) fn update_matches(&mut self) {
        self.matched_snapshot = None;
        self.annotations = None;
        self.matching = false;
        let query = self.query.as_deref().unwrap_or_default().to_lowercase();
        self.matches.clear();
        for (index, choice) in self.completion.choices.iter().enumerate() {
            let label = [
                choice.display.as_str(),
                choice.description.as_deref().unwrap_or_default(),
                choice.group.as_deref().unwrap_or_default(),
            ]
            .join(" ")
            .to_lowercase();
            if query.split_whitespace().all(|word| label.contains(word)) {
                self.matches.push(index);
            }
        }
        self.selected = 0;
    }
}

pub(super) struct MenuSpan {
    pub text: String,
    pub role: Option<String>,
}

pub(super) fn menu_rows(value: &Value) -> Result<Vec<Vec<MenuSpan>>, String> {
    fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
        let Value::Dict(fields) = value else {
            return None;
        };
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
    let Some(Value::Vector(rows)) = field(value, "rows") else {
        return Err("expected a menu frame with rows".into());
    };
    rows.iter()
        .map(|row| {
            let Value::Vector(spans) = row else {
                return Err("expected a list of menu spans".into());
            };
            spans
                .iter()
                .map(|span| {
                    let Some(Value::String(text)) = field(span, "text") else {
                        return Err("expected menu span text".into());
                    };
                    let role = match field(span, "role") {
                        None => None,
                        Some(Value::String(role)) => Some(role.clone()),
                        _ => return Err("expected a string menu role".into()),
                    };
                    Ok(MenuSpan {
                        text: super::render::visible(text),
                        role,
                    })
                })
                .collect()
        })
        .collect()
}

fn callback_snapshot(snapshot: &Value, visible_only: bool) -> Value {
    let Value::Dict(fields) = snapshot else {
        unreachable!()
    };
    let visible = fields
        .iter()
        .find_map(|(key, value)| (key == "visible").then_some(value));
    let Some(Value::Vector(page)) = visible else {
        unreachable!()
    };
    Value::Dict(
        fields
            .iter()
            .filter_map(|(key, value)| {
                let value = match key.as_str() {
                    "context" | "cwd" | "buffer" | "cursor" | "query" => value.clone(),
                    "visible" if visible_only => value.clone(),
                    "ids" if visible_only => Value::Vector(page.clone()),
                    "items" if visible_only => {
                        let Value::Dict(items) = value else {
                            unreachable!()
                        };
                        Value::Dict(
                            items
                                .iter()
                                .filter(|(id, _)| page.contains(&Value::String(id.clone())))
                                .cloned()
                                .collect(),
                        )
                    }
                    "ids" | "items" => value.clone(),
                    _ => return None,
                };
                Some((key.clone(), value))
            })
            .collect(),
    )
}

fn write_annotations(snapshot: &mut Value, annotations: &Value) {
    let (Value::Dict(fields), Value::Dict(annotations)) = (snapshot, annotations) else {
        return;
    };
    let Some((_, Value::Dict(items))) = fields.iter_mut().find(|(key, _)| key == "items") else {
        return;
    };
    for (id, item) in items {
        let Value::Dict(fields) = item else { continue };
        let annotation = annotations
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| Value::String(String::new()));
        fields.push(("annotation".into(), annotation));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum MenuAction {
    Default,
    Stay,
    Next,
    Previous,
    Select(CandidateId),
    Filter,
    Query(String),
    Mark,
    Accept(Option<CandidateId>),
    Cancel,
    Replay,
    Foreground(String),
}

impl MenuAction {
    pub(super) fn from_words(name: &str, arg: Option<&str>) -> Result<Self, String> {
        let id = |text: &str| {
            text.strip_prefix('c')
                .and_then(|id| id.parse().ok())
                .map(CandidateId)
                .ok_or_else(|| "expected a candidate ID".to_string())
        };
        Ok(match (name, arg) {
            ("default", None) => Self::Default,
            ("stay", None) => Self::Stay,
            ("next", None) => Self::Next,
            ("previous", None) => Self::Previous,
            ("select", Some(value)) => Self::Select(id(value)?),
            ("filter", None) => Self::Filter,
            ("set-query", Some(value)) => Self::Query(value.into()),
            ("toggle-mark", None) => Self::Mark,
            ("accept", arg) => Self::Accept(arg.map(id).transpose()?),
            ("cancel", None) => Self::Cancel,
            ("replay", None) => Self::Replay,
            ("foreground", Some(value)) if !value.is_empty() => Self::Foreground(value.into()),
            _ => return Err(format!("invalid menu action {name}")),
        })
    }

    pub(super) fn from_value(value: &Value) -> Result<(Self, Option<Value>), String> {
        let Value::Dict(fields) = value else {
            return Err("expected a menu action dictionary".into());
        };
        let field = |name| {
            fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        let Some(Value::String(name)) = field("action") else {
            return Err("missing menu action".into());
        };
        let arg = match name.as_str() {
            "select" | "accept" => field("id"),
            "set-query" => field("query"),
            "foreground" => field("function"),
            _ => None,
        };
        let arg = match arg {
            Some(Value::String(value)) => Some(value.as_str()),
            None => None,
            _ => return Err("expected a string menu action argument".into()),
        };
        let state = match field("state") {
            Some(value @ Value::Dict(_)) => Some(value.clone()),
            None => None,
            _ => return Err("expected a menu state dictionary".into()),
        };
        Ok((Self::from_words(name, arg)?, state))
    }
}

pub(super) fn set_event(snapshot: &mut Value, event: Value) {
    let Value::Dict(fields) = snapshot else {
        return;
    };
    if let Some((_, value)) = fields.iter_mut().find(|(key, _)| key == "event") {
        *value = event;
    }
}

pub(super) fn is_local_binding(dispatch: &super::bindings::Dispatch) -> bool {
    matches!(dispatch, super::bindings::Dispatch::Command(words) if words.first().is_some_and(|name| name == "\0menu"))
}

pub(super) fn input_event(
    dispatch: &super::bindings::Dispatch,
) -> std::io::Result<Option<(Value, MenuAction)>> {
    use super::{
        EditorAction,
        bindings::{Dispatch, key_sequence},
        input::Event,
    };
    let string = |value: &str| Value::String(value.into());
    let record = |kind, key: &str, value| {
        (
            Value::Dict(vec![("kind".into(), string(kind)), (key.into(), value)]),
            MenuAction::Default,
        )
    };
    let key_command = |name, key| {
        (
            Value::Dict(vec![
                ("kind".into(), string("command")),
                ("name".into(), string(name)),
                ("key".into(), string(key)),
            ]),
            MenuAction::Default,
        )
    };
    Ok(Some(match dispatch {
        Dispatch::Command(words) if is_local_binding(dispatch) => {
            let name = words[1].to_str().unwrap();
            let action = MenuAction::from_words(name, words.get(2).and_then(|word| word.to_str()))
                .map_err(std::io::Error::other)?;
            (record("command", "name", string(name)).0, action)
        }
        Dispatch::Action(action) => {
            let name = match action {
                EditorAction::Cancel => "cancel",
                EditorAction::CompletionAccept => "accept",
                EditorAction::CompletionNext => "next",
                EditorAction::CompletionPrevious => "previous",
                EditorAction::CompletionFilter => "filter",
                EditorAction::SearchBackwardDelete => "backspace",
                _ => return Ok(None),
            };
            record("command", "name", string(name))
        }
        Dispatch::Key(Event::Paste(text)) => record("paste", "text", string(text)),
        Dispatch::Key(Event::Text(text)) => record("text", "text", string(text)),
        Dispatch::Key(Event::Enter) => record("command", "name", string("accept")),
        Dispatch::Key(Event::Up) => key_command("previous", "up"),
        Dispatch::Key(Event::BackTab) => key_command("previous", "back-tab"),
        Dispatch::Key(Event::Down) => key_command("next", "down"),
        Dispatch::Key(Event::Ctrl(b'f')) => record("command", "name", string("filter")),
        Dispatch::Key(Event::Backspace) => record("command", "name", string("backspace")),
        Dispatch::Key(Event::Escape | Event::Ctrl(b'g')) => {
            record("command", "name", string("cancel"))
        }
        Dispatch::Key(Event::Tick | Event::End | Event::Interrupt | Event::Ctrl(b'z')) => {
            return Ok(None);
        }
        Dispatch::Key(key) => record(
            "key",
            "key",
            Value::String(key_sequence(std::slice::from_ref(key))),
        ),
        _ => return Ok(None),
    }))
}
