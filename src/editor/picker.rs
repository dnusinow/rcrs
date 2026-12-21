use super::{
    ACTIONS, BindingMap, Choice, Completion, CompletionMenu, EditorAction, State, input::Event,
};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, PartialEq, Eq)]
pub enum PickerKind {
    File,
    Directory,
    KillRing,
    EditorActions,
    Preferences,
    PreferenceValue(String),
    MenuPreview {
        context: String,
        draft: String,
        multiple: bool,
    },
    Provider(Option<OsString>),
}

impl PickerKind {
    pub(super) fn is_local(&self) -> bool {
        matches!(
            self,
            Self::KillRing
                | Self::EditorActions
                | Self::Preferences
                | Self::PreferenceValue(_)
                | Self::MenuPreview { .. }
        )
    }

    pub(super) fn supports_multiple(&self) -> bool {
        matches!(
            self,
            Self::File | Self::Provider(_) | Self::MenuPreview { multiple: true, .. }
        )
    }
}

pub(super) enum Effect {
    Stay,
    Close,
    ChangeDirectory(String),
    RunAction(EditorAction),
    Selected(String),
    QueryChanged,
}

pub(super) struct Selection {
    pub(super) kind: PickerKind,
    pub(super) loading: bool,
    pub(super) marked: Vec<String>,
}

impl CompletionMenu {
    pub(super) fn editor_actions(
        map: BindingMap,
        shortcuts: &HashMap<EditorAction, Vec<String>>,
    ) -> Self {
        let mut menu = Self::picker(PickerKind::EditorActions);
        let mut choices: Vec<_> = ACTIONS
            .iter()
            .filter_map(|(name, description)| {
                let action = EditorAction::parse(OsStr::new(name))?;
                (action != EditorAction::BrowseEditorActions && action.maps().contains(&map)).then(
                    || Choice {
                        display: (*name).into(),
                        value: (*name).into(),
                        description: Some(shortcuts.get(&action).map_or_else(
                            || (*description).into(),
                            |keys| format!("{}  ·  {description}", keys.join(", ")),
                        )),
                        group: None,
                    },
                )
            })
            .collect();
        choices.sort_unstable_by(|left, right| left.value.cmp(&right.value));
        menu.receive_choices(Some(Completion {
            replace: 0..0,
            choices,
            common: None,
        }));
        menu
    }

    pub(super) fn kill_ring(state: &State) -> Self {
        let mut menu = Self::picker(PickerKind::KillRing);
        let replace = state
            .yank_cycle
            .as_ref()
            .map_or(state.cursor..state.cursor, |cycle| cycle.range.clone());
        let choices = state
            .kill_ring
            .iter()
            .map(|text| Choice {
                display: text.clone(),
                value: text.clone(),
                description: None,
                group: None,
            })
            .collect();
        menu.receive_choices(Some(Completion {
            replace,
            choices,
            common: None,
        }));
        if let Some(cycle) = &state.yank_cycle {
            menu.selected = cycle.index;
        }
        menu
    }

    pub(super) fn picker(kind: PickerKind) -> Self {
        let mut menu = Self::new(Completion {
            replace: 0..0,
            choices: Vec::new(),
            common: None,
        });
        menu.context = match &kind {
            PickerKind::File => "picker.file",
            PickerKind::Directory => "picker.directory",
            PickerKind::KillRing => "picker.kill-ring",
            PickerKind::EditorActions => "picker.editor-actions",
            PickerKind::Preferences => "picker.preferences.settings",
            PickerKind::PreferenceValue(context) => context,
            PickerKind::MenuPreview { context, .. } => context,
            PickerKind::Provider(_) => "picker.provider",
        }
        .into();
        menu.query = Some(String::new());
        menu.picker = Some(Selection {
            kind,
            loading: true,
            marked: Vec::new(),
        });
        menu
    }

    pub(super) fn receive_choices(&mut self, completion: Option<Completion>) {
        self.picker.as_mut().unwrap().loading = false;
        if let Some(completion) = completion {
            self.replace_choices(completion);
        }
    }

    pub(super) fn reset_choices(&mut self, loading: bool) {
        let selection = self.picker.as_mut().unwrap();
        selection.loading = loading;
        if matches!(selection.kind, PickerKind::Provider(_)) {
            selection.marked.clear();
            self.replace_choices(Completion {
                replace: self.completion.replace.clone(),
                choices: Vec::new(),
                common: None,
            });
        }
        self.update_matches();
    }

    pub(super) fn toggle_current_mark(&mut self) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        if !picker.kind.supports_multiple() {
            return;
        }
        if let Some(&index) = self.matches.get(self.selected) {
            let value = &self.completion.choices[index].value;
            if let Some(position) = picker.marked.iter().position(|marked| marked == value) {
                picker.marked.remove(position);
            } else {
                picker.marked.push(value.clone());
            }
        }
    }

    pub(super) fn picker_event(&mut self, event: Event, state: &mut State) -> Effect {
        let kind = &self.picker.as_ref().unwrap().kind;
        let local = kind.is_local();
        let waiting = self.matching
            || (self.picker.as_ref().unwrap().loading
                && self
                    .frontend
                    .as_ref()
                    .is_some_and(|frontend| frontend.is_programmed()));
        match event {
            Event::Escape | Event::Ctrl(b'g') | Event::Interrupt => return Effect::Close,
            Event::Up | Event::Ctrl(b'p') => self.navigate(false),
            Event::Down | Event::Ctrl(b'n') => self.navigate(true),
            Event::Tab | Event::BackTab
                if (local && !kind.supports_multiple()) || *kind == PickerKind::Directory =>
            {
                self.navigate(event == Event::Tab);
            }
            Event::Tab | Event::BackTab => {
                if !waiting && let Some(&index) = self.matches.get(self.selected) {
                    let value = &self.completion.choices[index].value;
                    let marked = &mut self.picker.as_mut().unwrap().marked;
                    if let Some(position) = marked.iter().position(|marked| marked == value) {
                        marked.remove(position);
                    } else {
                        marked.push(value.clone());
                    }
                    self.navigate(event == Event::Tab);
                }
            }
            Event::Enter => {
                if waiting {
                    return Effect::Stay;
                }
                if *kind == PickerKind::EditorActions {
                    return self
                        .selected_id()
                        .and_then(|id| self.match_index(id))
                        .and_then(|index| {
                            EditorAction::parse(OsStr::new(&self.completion.choices[index].value))
                        })
                        .map_or(Effect::Stay, Effect::RunAction);
                }
                if matches!(
                    kind,
                    PickerKind::Preferences | PickerKind::PreferenceValue(_)
                ) {
                    return self
                        .selected_id()
                        .and_then(|id| self.match_index(id))
                        .map_or(Effect::Stay, |index| {
                            Effect::Selected(self.completion.choices[index].value.clone())
                        });
                }
                if matches!(kind, PickerKind::MenuPreview { .. }) {
                    let picker = self.picker.as_ref().unwrap();
                    if !picker.marked.is_empty() {
                        return Effect::Selected(picker.marked.join(", "));
                    }
                    return self
                        .selected_id()
                        .and_then(|id| self.match_index(id))
                        .map_or(Effect::Stay, |index| {
                            Effect::Selected(self.completion.choices[index].value.clone())
                        });
                }
                if *kind == PickerKind::KillRing {
                    let Some(index) = self.selected_id().and_then(|id| self.match_index(id)) else {
                        return Effect::Stay;
                    };
                    state.yank_from_ring(self.completion.replace.clone(), index);
                    return Effect::Close;
                }
                let marked = &self.picker.as_ref().unwrap().marked;
                let choices = if marked.is_empty() {
                    let Some(index) = self.selected_id().and_then(|id| self.match_index(id)) else {
                        return Effect::Stay;
                    };
                    std::slice::from_ref(&self.completion.choices[index].value)
                } else {
                    marked
                };
                if *kind == PickerKind::Directory {
                    return Effect::ChangeDirectory(choices[0].clone());
                }
                let mut value = choices
                    .iter()
                    .map(|value| format!("'{}'", value.replace('\'', "''")))
                    .collect::<Vec<_>>()
                    .join(" ");
                let replace = self.completion.replace.clone();
                // A comment marker must begin a token.
                if state.source().as_bytes().get(replace.end) == Some(&b'#') {
                    value.push(' ');
                }
                state.replace(replace, &value);
                return Effect::Close;
            }
            Event::Text(text) | Event::Paste(text) => {
                self.query.get_or_insert_with(String::new).push_str(&text);
                self.update_picker_matches();
                if !local {
                    return Effect::QueryChanged;
                }
            }
            Event::Backspace => {
                if let Some(query) = self.query.as_mut()
                    && let Some((index, _)) = query.grapheme_indices(true).next_back()
                {
                    query.truncate(index);
                    self.update_picker_matches();
                    if !local {
                        return Effect::QueryChanged;
                    }
                }
            }
            _ => {}
        }
        Effect::Stay
    }

    fn update_picker_matches(&mut self) {
        self.update_matches();
        if self.picker.as_ref().unwrap().kind == PickerKind::EditorActions {
            let query = self.query.as_deref().unwrap_or_default().trim();
            if let Some(exact) = self.matches.iter().position(|&index| {
                self.completion.choices[index]
                    .value
                    .eq_ignore_ascii_case(query)
            }) {
                self.selected = exact;
            }
        }
    }
}

pub(super) fn bound_event(action: EditorAction) -> Option<Option<Event>> {
    use EditorAction::*;
    Some(match action {
        CompletionNext => Some(Event::Down),
        CompletionPrevious => Some(Event::Up),
        CompletionAccept => Some(Event::Enter),
        SearchBackwardDelete => Some(Event::Backspace),
        Cancel => Some(Event::Escape),
        CompletionFilter | Ignore => None,
        _ => return None,
    })
}
