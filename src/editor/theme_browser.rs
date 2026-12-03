use super::Prompt;
use super::input::{Event, Terminal};
use super::render::{Display, Frame};
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;

pub struct ThemePreview {
    pub prompt: Prompt,
    pub continuation: String,
}

pub(super) struct ThemeBrowser<'a> {
    pub(super) names: &'a [String],
    pub(super) active: usize,
    pub(super) matches: Vec<usize>,
    pub(super) query: Option<String>,
    selected: usize,
}

impl<'a> ThemeBrowser<'a> {
    pub(super) fn new(names: &'a [String], active: usize) -> Self {
        Self {
            names,
            active,
            matches: (0..names.len()).collect(),
            query: None,
            selected: active.min(names.len().saturating_sub(1)),
        }
    }

    pub(super) fn selected_row(&self) -> Option<usize> {
        self.matches
            .iter()
            .position(|&index| index == self.selected)
    }

    pub(super) fn select_row(&mut self, row: usize) {
        if let Some(&index) = self.matches.get(row) {
            self.selected = index;
        }
    }

    fn navigate(&mut self, forward: bool) {
        if let Some(row) = self.selected_row() {
            self.select_row(if forward {
                row + 1
            } else {
                row.saturating_sub(1)
            });
        }
    }

    fn update_matches(&mut self) {
        let query = self.query.as_deref().unwrap_or_default().to_lowercase();
        let fragments: Vec<_> = query.split_whitespace().collect();
        self.matches.clear();
        self.matches
            .extend(self.names.iter().enumerate().filter_map(|(index, name)| {
                (fragments.is_empty() || {
                    let name = name.to_lowercase();
                    fragments.iter().all(|fragment| name.contains(fragment))
                })
                .then_some(index)
            }));
        if self.selected_row().is_none() {
            self.select_row(0);
        }
    }
}

/// Select a theme in the terminal without changing the live prompt.
pub fn browse_themes(
    names: &[String],
    active: usize,
    mut preview: impl FnMut(Option<usize>, (usize, usize)) -> Option<ThemePreview>,
) -> io::Result<Option<usize>> {
    if names.is_empty() {
        return Ok(None);
    }
    let terminal = Terminal::new(libc::STDIN_FILENO)?;
    let mut display = Display::default();
    let mut output = io::stderr().lock();
    let mut browser = ThemeBrowser::new(names, active);
    let selection = (|| -> io::Result<Option<usize>> {
        loop {
            let selected = browser.selected_row().map(|row| browser.matches[row]);
            let viewport = terminal.viewport();
            let preview = preview(selected, viewport);
            let frame = Frame::theme_browser(&browser, preview.as_ref(), viewport);
            display.draw(&mut output, frame)?;
            match terminal.read_event()? {
                Event::Up | Event::Ctrl(b'p') => browser.navigate(false),
                Event::Down | Event::Ctrl(b'n') => browser.navigate(true),
                Event::Home => browser.select_row(0),
                Event::LineEnd => browser.select_row(browser.matches.len().saturating_sub(1)),
                Event::Enter if selected.is_some() => return Ok(selected),
                Event::Escape if browser.query.is_some() => {
                    browser.query = None;
                    browser.update_matches();
                }
                Event::Escape | Event::Interrupt | Event::End | Event::Ctrl(b'd') => {
                    return Ok(None);
                }
                Event::Text(text) | Event::Paste(text) if let Some(query) = &mut browser.query => {
                    query.extend(
                        text.chars()
                            .map(|ch| if ch.is_whitespace() { ' ' } else { ch }),
                    );
                    browser.update_matches();
                }
                Event::Backspace if let Some(query) = &mut browser.query => {
                    if let Some((start, _)) = query.grapheme_indices(true).next_back() {
                        query.truncate(start);
                        browser.update_matches();
                    }
                }
                Event::Text(key) if key == "/" => browser.query = Some(String::new()),
                Event::Text(key) if key == "k" => browser.navigate(false),
                Event::Text(key) if key == "j" => browser.navigate(true),
                Event::Text(key) if key == "q" => return Ok(None),
                Event::Ctrl(b'z') => {
                    display.erase(&mut output)?;
                    terminal.suspend(&mut output)?;
                }
                _ => {}
            }
        }
    })();
    let cleanup = display.erase(&mut output).and_then(|()| output.flush());
    let selected = selection?;
    cleanup?;
    Ok(selected)
}
