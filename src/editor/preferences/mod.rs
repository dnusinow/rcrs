//! Search and edit preferences without evaluating shell source from the UI.
mod browser;
mod render;
#[cfg(test)]
mod tests;
mod widgets;

use self::browser::{Browser, Command, Overlay, start_row};
use self::render::{action_key, frame};
use self::widgets::{Pane, Scope};
use super::help_browser::{BrowserEvent, BrowserInput};
use super::input::{Event, Terminal};
use super::render::Display;
use super::{BindingMap, BrowserHooks, Choice, ThemePreview};
use crate::data::Value;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferencePreview {
    None,
    Theme,
    Color,
    MenuRoute,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferenceWordKind {
    Prompt,
    Command,
    Directories,
    Environment,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferenceTextKind {
    Number,
    String,
    Data,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferenceControl {
    ReadOnly,
    Bool {
        hint: Option<&'static str>,
    },
    Choice {
        picker_context: &'static str,
        empty_label: Option<&'static str>,
        preview: PreferencePreview,
        hint: Option<&'static str>,
    },
    Text {
        value_kind: PreferenceTextKind,
        hint: Option<&'static str>,
    },
    Words {
        kind: PreferenceWordKind,
        escaped: bool,
    },
    Binding {
        map: BindingMap,
    },
    Abbreviation,
}

#[derive(Clone, Debug)]
pub struct PreferenceRow {
    pub id: String,
    pub group: String,
    pub label: String,
    pub description: String,
    pub effective: Value,
    pub saved: Option<Value>,
    pub local: Option<Value>,
    pub startup: Value,
    pub choices: Vec<Value>,
    pub writable: bool,
    pub shared_only: bool,
    pub pending: Option<String>,
    pub legacy: String,
    pub timing: String,
    pub control: PreferenceControl,
}

/// The expected saved value is captured when a persistent edit begins.
#[derive(Clone, Debug)]
pub enum PreferenceEdit {
    Set(String, Value, Option<Value>),
    Try(String, Value),
    Reset(String, Option<Value>),
    Follow(String),
    Batch(Vec<PreferenceEdit>),
}

pub trait PreferencesHooks: BrowserHooks {
    fn rows(&mut self) -> Vec<PreferenceRow>;
    fn ensure_entry(&mut self, _id: &str) -> Result<PreferenceRow, String> {
        Err("Adding preferences is unavailable".into())
    }
    fn edit(&mut self, edit: PreferenceEdit) -> Result<(), String>;
    fn persistent(&self) -> bool;

    fn has_preferences_picker(&self) -> bool {
        false
    }
    fn find_preference(&mut self, _query: &str) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn has_preference_value_picker(&self, _context: &str) -> bool {
        false
    }
    fn choose_preference_value(
        &mut self,
        _context: &str,
        _choices: Vec<Choice>,
        _query: &str,
    ) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn preview_menu(&mut self, _id: &str, _value: &Value) -> io::Result<Option<String>> {
        Err(io::Error::other("Menu preview unavailable"))
    }
    fn edit_rc(&mut self) -> io::Result<()> {
        Err(io::Error::other("External editing unavailable"))
    }
    fn show_documentation(&mut self, _id: &str) -> io::Result<()> {
        Err(io::Error::other("Documentation unavailable"))
    }
    fn theme_preview(
        &mut self,
        _id: &str,
        _value: &Value,
        _viewport: (usize, usize),
    ) -> Option<ThemePreview> {
        None
    }
    fn color_preview_samples(&mut self, _value: &Value) -> Vec<String> {
        Vec::new()
    }
    fn diagnostic(&self) -> Option<String> {
        None
    }
    fn preference_style(&self, _role: &str) -> Option<String> {
        None
    }
}

pub fn browse_preferences(hooks: &mut dyn PreferencesHooks, start: Option<&str>) -> io::Result<()> {
    let terminal = Terminal::new(libc::STDIN_FILENO)?;
    let mut output = io::stderr();
    let mut display = Display::default();
    let mut input = BrowserInput::default();
    let rows = hooks.rows();
    let mut browser = Browser::new(&rows, start);
    if let Some(start) = start
        && let Some(row) = start_row(&rows, start).filter(|row| row.writable)
    {
        let scope = if hooks.persistent() {
            Scope::Saved
        } else {
            Scope::Local
        };
        browser.overlay = browser.open_edit(row, scope);
    }
    let result = (|| -> io::Result<()> {
        loop {
            let rows = hooks.rows();
            browser.reconcile(&rows);
            display.draw(
                &mut output,
                frame(&browser, &rows, hooks, terminal.viewport()),
            )?;
            let next_event = if browser.raw_input() {
                // Captured events must reach the editor before any keymap can
                // dispatch them as browser actions or run bound commands.
                input = BrowserInput::default();
                BrowserEvent::Key(terminal.read_event()?)
            } else {
                input.read_text(
                    &terminal,
                    &mut output,
                    &mut display,
                    BindingMap::PreferencesBrowser,
                    Some(hooks),
                    browser.literal(),
                )?
            };
            let (event, action) = match next_event {
                BrowserEvent::Exited => return Ok(()),
                BrowserEvent::Key(key) => (key, false),
                BrowserEvent::Action(action) => match action_key(action) {
                    Some(key) => (key, true),
                    None => continue,
                },
            };
            if matches!(event, Event::Interrupt | Event::End)
                || (event == Event::Ctrl(b'd') && !browser.capturing())
            {
                return Ok(());
            }
            if event == Event::Ctrl(b'z') {
                display.erase(&mut output)?;
                terminal.suspend(&mut output)?;
                continue;
            }
            if event == Event::Tick {
                continue;
            }
            match browser.handle(event, &rows, hooks, action) {
                Command::Close => return Ok(()),
                Command::Search => {
                    if hooks.has_preferences_picker() {
                        display.erase(&mut output)?;
                        terminal.leave(&mut output)?;
                        let selection = hooks.find_preference(&browser.query.text);
                        terminal.resume(&mut output)?;
                        match selection {
                            Ok(Some(id)) => browser.reveal(&id, &hooks.rows(), hooks.persistent()),
                            Ok(None) => {}
                            Err(error) => {
                                browser.status = Some(error.to_string());
                                browser.pane = Pane::Search;
                            }
                        }
                    } else {
                        browser.pane = Pane::Search;
                    }
                }
                Command::SearchValue => {
                    if let Overlay::Edit(pending) = &mut browser.overlay {
                        display.erase(&mut output)?;
                        terminal.leave(&mut output)?;
                        pending.search_choices(hooks);
                        terminal.resume(&mut output)?;
                    }
                }
                Command::PreviewMenu => {
                    if let Overlay::Edit(pending) = &mut browser.overlay {
                        display.erase(&mut output)?;
                        terminal.leave(&mut output)?;
                        pending.preview_menu(hooks);
                        terminal.resume(&mut output)?;
                    }
                }
                Command::Docs(id) => {
                    display.erase(&mut output)?;
                    terminal.leave(&mut output)?;
                    if let Err(error) = hooks.show_documentation(&id) {
                        browser.status = Some(error.to_string());
                    }
                    terminal.resume(&mut output)?;
                }
                Command::EditRc => {
                    display.erase(&mut output)?;
                    terminal.leave(&mut output)?;
                    if let Err(error) = hooks.edit_rc() {
                        browser.status = Some(error.to_string());
                    }
                    terminal.resume(&mut output)?;
                }
                Command::None => {}
            }
        }
    })();
    result.and(display.erase(&mut output).and_then(|()| output.flush()))
}
