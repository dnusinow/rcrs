use super::bindings::{ChordState, Dispatch};
use super::input::{Event, Terminal};
use super::render::{Display, Frame, theme_search_heading};
use super::theme_browser::ThemeBrowser;
use super::{BindingMap, BindingRun, Bindings, EditorAction};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Write};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub struct HelpTopic {
    pub name: String,
    pub details: Vec<String>,
}

pub trait BrowserHooks {
    fn bindings(&self) -> &RefCell<Bindings>;
    fn chord_timeout(&self) -> Duration;
    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction>;
    fn run_binding(&mut self, words: &[OsString], map: BindingMap) -> io::Result<BindingRun>;
}

pub(super) enum BrowserEvent {
    Key(Event),
    Action(EditorAction),
    Exited,
}

#[derive(Default)]
pub(super) struct BrowserInput {
    chord: ChordState,
    pending: VecDeque<Dispatch>,
    actions: VecDeque<EditorAction>,
}

impl BrowserInput {
    pub(super) fn read(
        &mut self,
        terminal: &Terminal,
        output: &mut impl Write,
        display: &mut Display,
        map: BindingMap,
        hooks: Option<&mut dyn BrowserHooks>,
    ) -> io::Result<BrowserEvent> {
        let Some(hooks) = hooks else {
            return terminal.read_event().map(BrowserEvent::Key);
        };
        if let Some(action) = self.actions.pop_front() {
            return Ok(BrowserEvent::Action(action));
        }
        let dispatch = match self.pending.pop_front() {
            Some(Dispatch::Retry(key)) => self.feed(hooks, map, key),
            Some(dispatch) => dispatch,
            None => {
                let key = terminal.read_event_until(self.chord.deadline())?;
                self.feed(hooks, map, key)
            }
        };
        let words = match dispatch {
            Dispatch::Key(key) => return Ok(BrowserEvent::Key(key)),
            Dispatch::Action(action) => return Ok(BrowserEvent::Action(action)),
            Dispatch::Command(words) => words,
            Dispatch::Retry(_) => unreachable!("retry follows an earlier dispatch"),
        };
        if let Some(action) = hooks.binding_action(&words) {
            return Ok(BrowserEvent::Action(action));
        }
        display.erase(output)?;
        terminal.leave(output)?;
        let result = hooks.run_binding(&words, map);
        if result.as_ref().is_ok_and(|run| run.exited) {
            return Ok(BrowserEvent::Exited);
        }
        terminal.resume(output)?;
        self.actions.extend(result?.actions);
        Ok(self
            .actions
            .pop_front()
            .map_or(BrowserEvent::Key(Event::Tick), BrowserEvent::Action))
    }

    fn feed(&mut self, hooks: &dyn BrowserHooks, map: BindingMap, key: Event) -> Dispatch {
        let dispatches = self.chord.feed(
            &hooks.bindings().borrow(),
            map,
            key,
            Instant::now(),
            hooks.chord_timeout(),
        );
        self.pending.extend(dispatches);
        if let Some(Dispatch::Retry(key)) = self.pending.front() {
            let key = key.clone();
            self.pending.pop_front();
            // A mode mismatch or canceled prefix can retry on its own. Once
            // the old pending state is cleared, the new lookup is ordinary.
            return self.feed(hooks, map, key);
        }
        self.pending
            .pop_front()
            .unwrap_or(Dispatch::Key(Event::Tick))
    }
}

/// Browse command documentation without invoking the commands.
pub fn browse_help(topics: &[HelpTopic], hooks: Option<&mut dyn BrowserHooks>) -> io::Result<()> {
    display_help(topics, hooks, false)
}

/// Open a single help page directly from the command-line editor.
pub fn show_help_topic(topic: &HelpTopic) -> io::Result<()> {
    display_help(std::slice::from_ref(topic), None, true)
}

fn display_help(
    topics: &[HelpTopic],
    mut hooks: Option<&mut dyn BrowserHooks>,
    direct: bool,
) -> io::Result<()> {
    let names: Vec<_> = topics.iter().map(|topic| topic.name.clone()).collect();
    let terminal = Terminal::new(libc::STDIN_FILENO)?;
    let mut browser = ThemeBrowser::new(&names, 0);
    let mut detail = direct.then_some((0, 0));
    let mut keys = BrowserInput::default();
    let mut display = Display::default();
    let mut output = io::stderr().lock();
    let result = (|| -> io::Result<()> {
        loop {
            let viewport = terminal.viewport();
            let mut detail_limit = 0;
            let frame = if let Some((index, offset)) = &mut detail {
                let lines = details(&topics[*index], viewport.0);
                let page = viewport.1.saturating_sub(1);
                detail_limit = lines.len().saturating_sub(page);
                *offset = (*offset).min(detail_limit);
                let escape = if direct { "Close" } else { "Back" };
                let mut rows = vec![format!(
                    "Help · {}   ↑/↓ Scroll   Esc {escape}",
                    names[*index]
                )];
                rows.extend(lines.into_iter().skip(*offset).take(page));
                Frame::browser_rows(rows, (0, 0), viewport)
            } else {
                list_frame(&browser, viewport)
            };
            display.draw(&mut output, frame)?;

            let event = match keys.read(
                &terminal,
                &mut output,
                &mut display,
                BindingMap::HelpBrowser,
                hooks
                    .as_mut()
                    .map(|hooks| &mut **hooks as &mut dyn BrowserHooks),
            )? {
                BrowserEvent::Exited => return Ok(()),
                BrowserEvent::Key(event) => event,
                BrowserEvent::Action(action) => {
                    if let Some((_, offset)) = &mut detail {
                        match action {
                            EditorAction::Cancel | EditorAction::SearchBackwardDelete => {
                                detail = None
                            }
                            EditorAction::BrowserPrevious => *offset = offset.saturating_sub(1),
                            EditorAction::BrowserNext => *offset = (*offset + 1).min(detail_limit),
                            EditorAction::BrowserFirst => *offset = 0,
                            EditorAction::BrowserLast => *offset = detail_limit,
                            EditorAction::BrowserSearch => {
                                detail = None;
                                browser.query.get_or_insert_with(String::new);
                            }
                            _ => {}
                        }
                    } else {
                        match action {
                            EditorAction::Cancel if browser.query.is_some() => {
                                browser.query = None;
                                browser.update_matches();
                            }
                            EditorAction::Cancel => return Ok(()),
                            EditorAction::BrowserPrevious => browser.navigate(false),
                            EditorAction::BrowserNext => browser.navigate(true),
                            EditorAction::BrowserFirst => browser.select_row(0),
                            EditorAction::BrowserLast => {
                                browser.select_row(browser.matches.len().saturating_sub(1))
                            }
                            EditorAction::BrowserAccept => {
                                detail =
                                    browser.selected_row().map(|row| (browser.matches[row], 0));
                            }
                            EditorAction::BrowserSearch => {
                                browser.query.get_or_insert_with(String::new);
                            }
                            EditorAction::SearchBackwardDelete => delete_query_char(&mut browser),
                            _ => {}
                        }
                    }
                    continue;
                }
            };
            match event {
                Event::Interrupt | Event::End | Event::Ctrl(b'd') => return Ok(()),
                Event::Ctrl(b'z') => {
                    display.erase(&mut output)?;
                    terminal.suspend(&mut output)?;
                    continue;
                }
                _ => {}
            }
            if let Some((_, offset)) = &mut detail {
                match event {
                    Event::Escape | Event::Backspace if direct => return Ok(()),
                    Event::Escape | Event::Backspace => detail = None,
                    Event::Up | Event::Ctrl(b'p') => *offset = offset.saturating_sub(1),
                    Event::Down | Event::Ctrl(b'n') => *offset = (*offset + 1).min(detail_limit),
                    Event::Home => *offset = 0,
                    Event::LineEnd => *offset = detail_limit,
                    Event::Text(key) if key == "q" => return Ok(()),
                    _ => {}
                }
                continue;
            }

            match event {
                Event::Up | Event::Ctrl(b'p') => browser.navigate(false),
                Event::Down | Event::Ctrl(b'n') => browser.navigate(true),
                Event::Home => browser.select_row(0),
                Event::LineEnd => browser.select_row(browser.matches.len().saturating_sub(1)),
                Event::Enter => {
                    detail = browser.selected_row().map(|row| (browser.matches[row], 0));
                }
                Event::Escape if browser.query.is_some() => {
                    browser.query = None;
                    browser.update_matches();
                }
                Event::Escape => return Ok(()),
                Event::Text(text) | Event::Paste(text) if let Some(query) = &mut browser.query => {
                    query.extend(
                        text.chars()
                            .map(|ch| if ch.is_whitespace() { ' ' } else { ch }),
                    );
                    browser.update_matches();
                }
                Event::Backspace => delete_query_char(&mut browser),
                Event::Text(key) if key == "/" => browser.query = Some(String::new()),
                Event::Text(key) if key == "k" => browser.navigate(false),
                Event::Text(key) if key == "j" => browser.navigate(true),
                Event::Text(key) if key == "q" => return Ok(()),
                _ => {}
            }
        }
    })();
    let cleanup = display.erase(&mut output).and_then(|()| output.flush());
    result.and(cleanup)
}

fn delete_query_char(browser: &mut ThemeBrowser<'_>) {
    if let Some(query) = &mut browser.query
        && let Some((start, _)) = query.grapheme_indices(true).next_back()
    {
        query.truncate(start);
        browser.update_matches();
    }
}

fn list_frame(browser: &ThemeBrowser<'_>, viewport: (usize, usize)) -> Frame {
    let mut rows = Vec::new();
    let query_cursor = if let Some(query) = &browser.query {
        let (heading, column) = theme_search_heading(query, browser.matches.len(), viewport.0);
        rows.push(heading);
        Some((0, column))
    } else {
        if viewport.1 > 1 {
            rows.push("Help   / Search   ↑/↓ Navigate   Enter Open   Esc Close".into());
        }
        None
    };
    let heading_len = rows.len();
    let page = viewport
        .1
        .saturating_sub(heading_len)
        .min(browser.matches.len());
    let selected = browser.selected_row().unwrap_or_default();
    let start = selected
        .saturating_sub(page / 2)
        .min(browser.matches.len() - page);
    if browser.matches.is_empty() {
        rows.push("No matches".into());
    }
    rows.extend(
        browser
            .matches
            .iter()
            .enumerate()
            .skip(start)
            .take(page)
            .map(|(row, &index)| {
                let marker = if row == selected { "> " } else { "  " };
                format!("{marker}{}", browser.names[index])
            }),
    );
    Frame::browser_rows(
        rows,
        query_cursor.unwrap_or((heading_len + selected.saturating_sub(start), 0)),
        viewport,
    )
}

fn details(topic: &HelpTopic, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for paragraph in &topic.details {
        for line in paragraph.split('\n') {
            let mut row = String::new();
            let mut cells = 0;
            for grapheme in line.graphemes(true) {
                let size = grapheme.width();
                if cells + size > width && !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                    cells = 0;
                }
                row.push_str(grapheme);
                cells += size;
            }
            rows.push(row);
        }
    }
    rows
}
