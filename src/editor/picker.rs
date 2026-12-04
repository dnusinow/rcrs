use super::{Completion, CompletionMenu, State, input::Event};
use crate::completion::quote;
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct Selection {
    pub(super) loading: bool,
    pub(super) marked: Vec<usize>,
}

impl CompletionMenu {
    pub(super) fn picker() -> Self {
        let mut menu = Self::new(Completion {
            replace: 0..0,
            choices: Vec::new(),
            common: None,
        });
        menu.query = Some(String::new());
        menu.picker = Some(Selection {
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

    /// Handle picker keys and return whether to close the picker.
    pub(super) fn picker_event(&mut self, event: Event, state: &mut State) -> bool {
        match event {
            Event::Escape | Event::Ctrl(b'g') | Event::Interrupt => return true,
            Event::Up | Event::Ctrl(b'p') => self.navigate(false),
            Event::Down | Event::Ctrl(b'n') => self.navigate(true),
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
                        return false;
                    };
                    std::slice::from_ref(index)
                } else {
                    marked
                };
                let value = choices
                    .iter()
                    .map(|&index| quote(&self.completion.choices[index].value))
                    .collect::<Vec<_>>()
                    .join(" ");
                state.replace(self.completion.replace.clone(), &value);
                return true;
            }
            Event::Text(text) | Event::Paste(text) => {
                self.query.as_mut().unwrap().push_str(&text);
                self.update_matches();
            }
            Event::Backspace => {
                let query = self.query.as_mut().unwrap();
                if let Some((index, _)) = query.grapheme_indices(true).next_back() {
                    query.truncate(index);
                    self.update_matches();
                }
            }
            _ => {}
        }
        false
    }
}
