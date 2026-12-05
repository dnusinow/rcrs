use super::{Choice, Completion, CompletionMenu, EditorAction, State, input::Event};
use std::ffi::OsString;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, PartialEq, Eq)]
pub enum PickerKind {
    File,
    Directory,
    KillRing,
    Provider(Option<OsString>),
}

pub(super) enum Effect {
    Stay,
    Close,
    ChangeDirectory(String),
    QueryChanged,
}

pub(super) struct Selection {
    pub(super) kind: PickerKind,
    pub(super) loading: bool,
    pub(super) marked: Vec<String>,
}

impl CompletionMenu {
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
            self.completion = completion;
            self.update_matches();
        }
    }

    pub(super) fn reset_choices(&mut self, loading: bool) {
        let selection = self.picker.as_mut().unwrap();
        selection.loading = loading;
        if matches!(selection.kind, PickerKind::Provider(_)) {
            selection.marked.clear();
            self.completion.choices.clear();
        }
        self.update_matches();
    }

    pub(super) fn picker_event(&mut self, event: Event, state: &mut State) -> Effect {
        let kind = &self.picker.as_ref().unwrap().kind;
        match event {
            Event::Escape | Event::Ctrl(b'g') | Event::Interrupt => return Effect::Close,
            Event::Up | Event::Ctrl(b'p') => self.navigate(false),
            Event::Down | Event::Ctrl(b'n') => self.navigate(true),
            Event::Tab | Event::BackTab
                if matches!(kind, PickerKind::Directory | PickerKind::KillRing) =>
            {
                self.navigate(event == Event::Tab);
            }
            Event::Tab | Event::BackTab => {
                if let Some(&index) = self.matches.get(self.selected) {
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
                if *kind == PickerKind::KillRing {
                    let Some(&index) = self.matches.get(self.selected) else {
                        return Effect::Stay;
                    };
                    state.yank_from_ring(self.completion.replace.clone(), index);
                    return Effect::Close;
                }
                let marked = &self.picker.as_ref().unwrap().marked;
                let choices = if marked.is_empty() {
                    let Some(index) = self.matches.get(self.selected) else {
                        return Effect::Stay;
                    };
                    std::slice::from_ref(&self.completion.choices[*index].value)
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
                let local = *kind == PickerKind::KillRing;
                self.query.as_mut().unwrap().push_str(&text);
                self.update_matches();
                if !local {
                    return Effect::QueryChanged;
                }
            }
            Event::Backspace => {
                let query = self.query.as_mut().unwrap();
                if let Some((index, _)) = query.grapheme_indices(true).next_back() {
                    query.truncate(index);
                    let local = *kind == PickerKind::KillRing;
                    self.update_matches();
                    if !local {
                        return Effect::QueryChanged;
                    }
                }
            }
            _ => {}
        }
        Effect::Stay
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
