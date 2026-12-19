use super::bindings::{ChordState, Dispatch};
use super::input::{Event, Terminal};
use super::render::{Display, Frame, theme_search_heading};
use super::{BindingMap, BindingRun, Bindings, EditorAction};
use crate::help_catalog::rank;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Write};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub struct HelpTopic {
    pub name: String,
    pub details: Vec<String>,
    pub category: String,
    pub summary: String,
    pub keywords: Vec<String>,
    pub related: Vec<HelpLink>,
}

pub struct HelpLink {
    pub category: String,
    pub name: String,
}

pub enum HelpStart<'a> {
    Home,
    Browse,
    Search(&'a str),
    Page(usize),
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
        self.read_text(terminal, output, display, map, hooks, false)
    }

    pub(super) fn read_text(
        &mut self,
        terminal: &Terminal,
        output: &mut impl Write,
        display: &mut Display,
        map: BindingMap,
        hooks: Option<&mut dyn BrowserHooks>,
        literal_text: bool,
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
                if literal_text && matches!(key, Event::Text(_) | Event::Paste(_)) {
                    self.chord.discard();
                    return Ok(BrowserEvent::Key(key));
                }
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
    browse_help_from(topics, HelpStart::Browse, hooks)
}

pub fn browse_help_from(
    topics: &[HelpTopic],
    start: HelpStart<'_>,
    hooks: Option<&mut dyn BrowserHooks>,
) -> io::Result<()> {
    let view = match start {
        HelpStart::Home => View::Home { selected: 0 },
        HelpStart::Browse => View::List(TopicList::new(topics, None, None)),
        HelpStart::Search(query) => {
            View::List(TopicList::new(topics, None, Some(query.to_owned())))
        }
        HelpStart::Page(index) if index < topics.len() => View::page(index),
        HelpStart::Page(_) => return Err(io::Error::other("help topic is unavailable")),
    };
    display_help(topics, hooks, view)
}

/// Open a single help page directly from the command-line editor.
pub fn show_help_topic(topic: &HelpTopic) -> io::Result<()> {
    display_help(std::slice::from_ref(topic), None, View::page(0))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Actions,
    Keys,
    Settings,
    Syntax,
}

impl Group {
    const ALL: [Self; 4] = [Self::Actions, Self::Keys, Self::Settings, Self::Syntax];

    fn label(self) -> &'static str {
        match self {
            Self::Actions => "Editor actions",
            Self::Keys => "Key bindings",
            Self::Settings => "Shell settings",
            Self::Syntax => "Language syntax",
        }
    }

    fn includes(self, topic: &HelpTopic) -> bool {
        match self {
            Self::Actions => topic.category == "action",
            Self::Keys => {
                topic.category == "keys" || topic.name == "bind" || topic.name.starts_with("bind ")
            }
            Self::Settings => topic.category == "setting",
            Self::Syntax => topic.category == "syntax",
        }
    }
}

struct TopicList {
    group: Option<Group>,
    query: Option<String>,
    matches: Vec<usize>,
    selected: usize,
}

impl TopicList {
    fn new(topics: &[HelpTopic], group: Option<Group>, query: Option<String>) -> Self {
        let mut list = Self {
            group,
            query,
            matches: Vec::new(),
            selected: 0,
        };
        list.refresh(topics);
        list
    }

    fn refresh(&mut self, topics: &[HelpTopic]) {
        let query = self.query.as_deref().unwrap_or_default();
        let mut ranked: Vec<_> = topics
            .iter()
            .enumerate()
            .filter(|(_, topic)| self.group.is_none_or(|group| group.includes(topic)))
            .filter_map(|(index, topic)| {
                let rank = rank(
                    query,
                    &topic.name,
                    &topic.summary,
                    &topic.keywords.join(" "),
                )?;
                Some((rank, topic.name.as_str(), topic.category.as_str(), index))
            })
            .collect();
        ranked.sort_unstable();
        self.matches = ranked.into_iter().map(|(_, _, _, index)| index).collect();
        self.selected = 0;
    }
}

enum View {
    Home {
        selected: usize,
    },
    List(TopicList),
    Page {
        index: usize,
        offset: usize,
        link: usize,
    },
}

impl View {
    fn page(index: usize) -> Self {
        Self::Page {
            index,
            offset: 0,
            link: 0,
        }
    }

    fn accepts_search_text(&self) -> bool {
        matches!(
            self,
            Self::Home { .. } | Self::List(TopicList { query: Some(_), .. })
        )
    }
}

struct HelpBrowser<'a> {
    topics: &'a [HelpTopic],
    view: View,
    back: Vec<View>,
}

impl HelpBrowser<'_> {
    fn open(&mut self, view: View) {
        self.back.push(std::mem::replace(&mut self.view, view));
    }

    fn related(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        self.topics[index].related.iter().filter_map(|reference| {
            self.topics.iter().position(|topic| {
                topic.category == reference.category && topic.name == reference.name
            })
        })
    }

    fn accept(&mut self) {
        let view = match &self.view {
            View::Home { selected } => View::List(TopicList::new(
                self.topics,
                Some(Group::ALL[*selected]),
                None,
            )),
            View::List(list) => {
                let Some(&index) = list.matches.get(list.selected) else {
                    return;
                };
                View::page(index)
            }
            View::Page { index, link, .. } => {
                let Some(target) = self.related(*index).nth(*link) else {
                    return;
                };
                View::page(target)
            }
        };
        self.open(view);
    }

    fn back(&mut self) -> bool {
        if let View::List(list) = &mut self.view
            && list.query.take().is_some()
        {
            list.refresh(self.topics);
            return true;
        }
        if let Some(previous) = self.back.pop() {
            self.view = previous;
            true
        } else {
            false
        }
    }

    fn search(&mut self, text: &str) {
        if matches!(self.view, View::Page { .. })
            && let Some(list) = self
                .back
                .iter()
                .rposition(|view| matches!(view, View::List(_)))
        {
            self.view = self.back.remove(list);
            self.back.truncate(list);
        }
        if !matches!(self.view, View::List(_)) {
            self.open(View::List(TopicList::new(
                self.topics,
                None,
                Some(String::new()),
            )));
        }
        let View::List(list) = &mut self.view else {
            unreachable!("search opens a list");
        };
        list.query.get_or_insert_with(String::new).extend(
            text.chars()
                .map(|ch| if ch.is_whitespace() { ' ' } else { ch }),
        );
        list.refresh(self.topics);
    }

    fn delete(&mut self) {
        if let View::List(list) = &mut self.view
            && let Some(query) = &mut list.query
            && let Some((start, _)) = query.grapheme_indices(true).next_back()
        {
            query.truncate(start);
            list.refresh(self.topics);
        }
    }

    fn navigate(&mut self, delta: isize, detail_limit: usize) {
        let (position, last) = match &mut self.view {
            View::Home { selected } => (selected, Group::ALL.len() - 1),
            View::List(list) => (&mut list.selected, list.matches.len().saturating_sub(1)),
            View::Page { offset, .. } => (offset, detail_limit),
        };
        *position = position.saturating_add_signed(delta).min(last);
    }

    fn next_link(&mut self, delta: isize) {
        if let View::Page { index, link, .. } = self.view {
            let count = self.related(index).count();
            if count > 0
                && let View::Page { link: choice, .. } = &mut self.view
            {
                *choice = (link as isize + delta).rem_euclid(count as isize) as usize;
            }
        }
    }

    fn frame(&self, viewport: (usize, usize)) -> (Frame, usize) {
        match &self.view {
            View::Home { selected } => (
                rows_frame(
                    "Help Home   Search: type a task or topic   Esc Close",
                    Group::ALL.len(),
                    *selected,
                    None,
                    viewport,
                    |row| Group::ALL[row].label().to_owned(),
                ),
                0,
            ),
            View::List(list) => {
                let label = list.group.map_or("Help", Group::label);
                let escape = if self.back.is_empty() {
                    "Close"
                } else {
                    "Back"
                };
                let caption =
                    format!("{label}   / Search   ↑/↓ Navigate   Enter Open   Esc {escape}");
                let count = list.matches.len();
                let search = list
                    .query
                    .as_deref()
                    .map(|query| theme_search_heading(query, count, viewport.0));
                (
                    rows_frame(&caption, count, list.selected, search, viewport, |row| {
                        let topic = &self.topics[list.matches[row]];
                        if topic.summary.is_empty() {
                            topic.name.clone()
                        } else {
                            format!("{} [{}]   {}", topic.name, topic.category, topic.summary)
                        }
                    }),
                    0,
                )
            }
            View::Page {
                index,
                offset,
                link,
            } => {
                let topic = &self.topics[*index];
                let related = self
                    .related(*index)
                    .nth(*link)
                    .map(|target| &self.topics[target]);
                let lines = details(topic, viewport.0);
                let footer = related.is_some() && viewport.1 >= 3;
                let page = viewport.1.saturating_sub(1 + usize::from(footer));
                let limit = lines.len().saturating_sub(page);
                let offset = (*offset).min(limit);
                let escape = if self.back.is_empty() {
                    "Close"
                } else {
                    "Back"
                };
                let mut rows = vec![format!("Help · {}   ↑/↓ Scroll   Esc {escape}", topic.name)];
                rows.extend(lines.into_iter().skip(offset).take(page));
                if footer && let Some(target) = related {
                    rows.push(format!("Tab Related   Enter Open   > {}", target.name));
                }
                (Frame::browser_rows(rows, (0, 0), viewport), limit)
            }
        }
    }
}

fn display_help(
    topics: &[HelpTopic],
    mut hooks: Option<&mut dyn BrowserHooks>,
    view: View,
) -> io::Result<()> {
    let terminal = Terminal::new(libc::STDIN_FILENO)?;
    let mut browser = HelpBrowser {
        topics,
        view,
        back: Vec::new(),
    };
    let mut keys = BrowserInput::default();
    let mut display = Display::default();
    let mut output = io::stderr().lock();
    let result = (|| -> io::Result<()> {
        loop {
            let (frame, detail_limit) = browser.frame(terminal.viewport());
            if let View::Page { offset, .. } = &mut browser.view {
                *offset = (*offset).min(detail_limit);
            }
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
                BrowserEvent::Action(action) => match action {
                    EditorAction::Cancel => Event::Escape,
                    EditorAction::BrowserPrevious => Event::Up,
                    EditorAction::BrowserNext => Event::Down,
                    EditorAction::BrowserFirst => Event::Home,
                    EditorAction::BrowserLast => Event::LineEnd,
                    EditorAction::BrowserSearch => {
                        browser.search("");
                        continue;
                    }
                    EditorAction::BrowserAccept => Event::Enter,
                    EditorAction::SearchBackwardDelete => Event::Backspace,
                    _ => continue,
                },
            };

            match event {
                Event::Interrupt | Event::End | Event::Ctrl(b'd') => return Ok(()),
                Event::Ctrl(b'z') => {
                    display.erase(&mut output)?;
                    terminal.suspend(&mut output)?;
                }
                Event::Escape => {
                    if !browser.back() {
                        return Ok(());
                    }
                }
                Event::Backspace if matches!(browser.view, View::Page { .. }) => {
                    if !browser.back() {
                        return Ok(());
                    }
                }
                Event::Backspace => browser.delete(),
                Event::Enter => browser.accept(),
                Event::Up | Event::Ctrl(b'p') => browser.navigate(-1, detail_limit),
                Event::Down | Event::Ctrl(b'n') => browser.navigate(1, detail_limit),
                Event::Home => browser.navigate(isize::MIN, detail_limit),
                Event::LineEnd => browser.navigate(isize::MAX, detail_limit),
                Event::Tab => browser.next_link(1),
                Event::BackTab => browser.next_link(-1),
                Event::Text(text)
                    if text == "/"
                        && !matches!(
                            browser.view,
                            View::List(TopicList { query: Some(_), .. })
                        ) =>
                {
                    browser.search("")
                }
                Event::Text(text) | Event::Paste(text) if browser.view.accepts_search_text() => {
                    browser.search(&text)
                }
                Event::Text(key) if key == "j" => browser.navigate(1, detail_limit),
                Event::Text(key) if key == "k" => browser.navigate(-1, detail_limit),
                Event::Text(key) if key == "q" => return Ok(()),
                _ => {}
            }
        }
    })();
    let cleanup = display.erase(&mut output).and_then(|()| output.flush());
    result.and(cleanup)
}

fn rows_frame(
    caption: &str,
    count: usize,
    selected: usize,
    search: Option<(String, usize)>,
    viewport: (usize, usize),
    entry: impl Fn(usize) -> String,
) -> Frame {
    let mut rows = Vec::new();
    let query_cursor = if let Some((heading, column)) = search {
        rows.push(heading);
        Some((0, column))
    } else {
        if viewport.1 > 1 {
            rows.push(caption.into());
        }
        None
    };
    let heading_len = rows.len();
    let page = viewport.1.saturating_sub(heading_len).min(count);
    let start = selected.saturating_sub(page / 2).min(count - page);
    if count == 0 {
        rows.push("No matches".into());
    }
    rows.extend((start..start + page).map(|row| {
        let marker = if row == selected { "> " } else { "  " };
        format!("{marker}{}", entry(row))
    }));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn topic(name: &str, category: &str, keywords: &[&str]) -> HelpTopic {
        HelpTopic {
            name: name.into(),
            category: category.into(),
            keywords: keywords.iter().map(|keyword| (*keyword).into()).collect(),
            ..HelpTopic::default()
        }
    }

    #[test]
    fn home_opens_filtered_groups_and_searches_task_phrases() {
        let topics = [
            topic("editor push-line", "action", &["save draft"]),
            topic("bind", "command", &["key bindings"]),
            topic("rcrs_chord_timeout_ms", "setting", &["chord timeout"]),
            topic("data-pipe", "syntax", &["structured pipeline"]),
        ];
        let mut browser = HelpBrowser {
            topics: &topics,
            view: View::Home { selected: 0 },
            back: Vec::new(),
        };
        browser.navigate(2, 0);
        browser.accept();
        assert!(matches!(&browser.view, View::List(list) if list.matches == [2]));
        assert!(browser.back());
        assert!(matches!(&browser.view, View::Home { selected: 2 }));
        browser.search("SAVE draft");
        assert!(matches!(&browser.view, View::List(list) if list.matches == [0]));
    }

    #[test]
    fn related_topics_restore_selected_page_and_seeded_search() {
        let mut topics = [
            topic("editor push-line", "action", &[]),
            topic("editor push-line advanced", "action", &[]),
            topic("editor yank-pop", "action", &["editor push-line"]),
            topic("data-pipe", "syntax", &[]),
        ];
        topics[0].related = [1, 3]
            .map(|index| HelpLink {
                name: topics[index].name.clone(),
                category: topics[index].category.clone(),
            })
            .into();
        let query = "editor push-line";
        let list = TopicList::new(&topics, None, Some(query.to_owned()));
        assert_eq!(list.matches, [0, 1, 2]);
        let mut browser = HelpBrowser {
            topics: &topics,
            view: View::List(list),
            back: Vec::new(),
        };
        browser.accept();
        browser.navigate(5, 10);
        browser.next_link(1);
        browser.accept();
        assert!(matches!(browser.view, View::Page { index: 3, .. }));
        assert!(browser.back());
        assert!(matches!(
            browser.view,
            View::Page {
                index: 0,
                offset: 5,
                link: 1
            }
        ));
        assert!(browser.back());
        assert!(
            matches!(&browser.view, View::List(list) if list.query.as_deref() == Some(query) && list.selected == 0)
        );
    }
}
