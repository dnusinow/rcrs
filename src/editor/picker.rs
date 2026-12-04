use super::{Completion, CompletionMenu, State, input::Event};
use crate::completion::quote;
use std::ffi::OsString;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, PartialEq, Eq)]
pub enum PickerKind {
    File,
    Directory,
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
    pub(super) marked: Vec<usize>,
}

impl CompletionMenu {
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
        selection.marked.clear();
        self.completion.choices.clear();
        self.update_matches();
    }

    pub(super) fn picker_event(&mut self, event: Event, state: &mut State) -> Effect {
        let kind = &self.picker.as_ref().unwrap().kind;
        match event {
            Event::Escape | Event::Ctrl(b'g') | Event::Interrupt => return Effect::Close,
            Event::Up | Event::Ctrl(b'p') => self.navigate(false),
            Event::Down | Event::Ctrl(b'n') => self.navigate(true),
            Event::Tab | Event::BackTab if *kind == PickerKind::Directory => {
                self.navigate(event == Event::Tab);
            }
            Event::Tab | Event::BackTab => {
                if let Some(&index) = self.matches.get(self.selected) {
                    let marked = &mut self.picker.as_mut().unwrap().marked;
                    if let Some(position) = marked.iter().position(|&value| value == index) {
                        marked.remove(position);
                    } else {
                        marked.push(index);
                    }
                    self.navigate(event == Event::Tab);
                }
            }
            Event::Enter => {
                let marked = &self.picker.as_ref().unwrap().marked;
                let choices = if marked.is_empty() {
                    let Some(index) = self.matches.get(self.selected) else {
                        return Effect::Stay;
                    };
                    std::slice::from_ref(index)
                } else {
                    marked
                };
                if *kind == PickerKind::Directory {
                    return Effect::ChangeDirectory(
                        self.completion.choices[choices[0]].value.clone(),
                    );
                }
                let value = choices
                    .iter()
                    .map(|&index| quote(&self.completion.choices[index].value))
                    .collect::<Vec<_>>()
                    .join(" ");
                state.replace(self.completion.replace.clone(), &value);
                return Effect::Close;
            }
            Event::Text(text) | Event::Paste(text) => {
                let dynamic = matches!(kind, PickerKind::Provider(_));
                self.query.as_mut().unwrap().push_str(&text);
                if dynamic {
                    return Effect::QueryChanged;
                }
                self.update_matches();
            }
            Event::Backspace => {
                let query = self.query.as_mut().unwrap();
                if let Some((index, _)) = query.grapheme_indices(true).next_back() {
                    query.truncate(index);
                    if matches!(kind, PickerKind::Provider(_)) {
                        return Effect::QueryChanged;
                    }
                    self.update_matches();
                }
            }
            _ => {}
        }
        Effect::Stay
    }
}
