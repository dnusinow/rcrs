//! Stateful line editing and terminal rendering for an interactive session.
mod bindings;
mod input;
mod prompt;
mod render;
mod theme_browser;

pub use prompt::{PromptLayout, PromptNode, render_prompt_nodes};
pub use render::render_prompt;
pub use theme_browser::{ThemePreview, browse_themes};

use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{self, Write};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keymap {
    Emacs,
    Vi,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Mode {
    Emacs,
    ViInsert,
    ViNormal,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Prompt {
    pub left: String,
    pub right: String,
    pub layout: Option<PromptLayout>,
}

pub fn terminal_viewport() -> (usize, usize) {
    input::viewport(libc::STDIN_FILENO)
}

#[derive(Debug, Eq, PartialEq)]
pub enum Validation {
    Complete,
    Incomplete,
    Error(String),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Submitted(String),
    Interrupted,
    Rejected,
    Eof,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Choice {
    pub value: String,
    pub display: String,
    pub description: Option<String>,
    pub group: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Completion {
    pub replace: Range<usize>,
    pub choices: Vec<Choice>,
    pub common: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Highlight {
    pub range: Range<usize>,
    pub style: String,
}

pub trait Hooks {
    fn prompt(&mut self, continuation: bool, mode: Mode) -> Prompt;

    fn check(&mut self, source: &str) -> Validation;

    fn prompt_open(&mut self, _continuation: bool) {}

    fn prompt_viewport(&mut self, _viewport: (usize, usize)) {}

    /// Refresh the primary and right fallbacks while editing continuation lines.
    fn redraw_primary(&mut self) -> Option<(String, String)> {
        None
    }

    fn semantic_prompt(&self) -> bool {
        false
    }

    /// Return immediate candidates or start a request that can be polled while editing.
    fn complete(&mut self, _source: &str, _cursor: usize) -> Option<Completion> {
        None
    }

    /// A completed request may have no candidates. An outer `None` means no reply is ready.
    fn poll_completion(&mut self) -> Option<Option<Completion>> {
        None
    }

    /// Invalidate any pending request before acting on another key.
    fn cancel_completion(&mut self) {}

    fn history(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn suggestion(&self, _prefix: &str) -> Option<&str> {
        None
    }

    fn notifications(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn style(&mut self, _role: &str) -> Option<String> {
        None
    }

    fn highlight(&mut self, _source: &str) -> Vec<Highlight> {
        Vec::new()
    }
}

#[derive(Clone)]
struct Snapshot {
    text: String,
    cursor: usize,
}

pub struct State {
    text: String,
    cursor: usize,
    mode: Mode,
    undo: Vec<Snapshot>,
    kill: String,
}

impl State {
    pub fn new(keymap: Keymap) -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            mode: match keymap {
                Keymap::Emacs => Mode::Emacs,
                Keymap::Vi => Mode::ViInsert,
            },
            undo: Vec::new(),
            kill: String::new(),
        }
    }

    pub fn source(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor;
    }

    fn record(&mut self) {
        const MAX_UNDO: usize = 128;
        if self.undo.len() == MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(self.snapshot());
    }

    fn undo(&mut self) {
        if let Some(snapshot) = self.undo.pop() {
            self.restore(snapshot);
        }
    }

    fn previous(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .take_while(|&index| index < self.cursor)
            .last()
            .unwrap_or(0)
    }

    fn next(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|&index| index > self.cursor)
            .unwrap_or(self.text.len())
    }

    fn left(&mut self) {
        self.cursor = self.previous();
    }

    fn right(&mut self) {
        self.cursor = self.next();
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |index| self.cursor + index)
    }

    fn word_back(&self) -> usize {
        let mut previous = self.text[..self.cursor]
            .grapheme_indices(true)
            .rev()
            .peekable();
        while previous.peek().is_some_and(|(_, g)| !is_word(g)) {
            previous.next();
        }
        let mut start = previous.peek().map_or(0, |(index, _)| *index);
        for (index, grapheme) in previous {
            if !is_word(grapheme) {
                break;
            }
            start = index;
        }
        start
    }

    fn word_forward(&self) -> usize {
        let mut following = self.text[self.cursor..].grapheme_indices(true).peekable();
        while following.peek().is_some_and(|(_, g)| !is_word(g)) {
            following.next();
        }
        while following.peek().is_some_and(|(_, g)| is_word(g)) {
            following.next();
        }
        following
            .peek()
            .map_or(self.text.len(), |(index, _)| self.cursor + index)
    }

    fn vi_next_word(&self) -> usize {
        self.text[self.word_forward()..]
            .grapheme_indices(true)
            .find(|(_, grapheme)| is_word(grapheme))
            .map_or(self.text.len(), |(offset, _)| self.word_forward() + offset)
    }

    fn replace(&mut self, range: Range<usize>, value: &str) {
        self.record();
        self.cursor = range.start + value.len();
        self.text.replace_range(range, value);
        // Combining marks may have joined the inserted text to a neighbor.
        if self.cursor < self.text.len()
            && !self
                .text
                .grapheme_indices(true)
                .any(|(start, _)| start == self.cursor)
        {
            self.cursor = self.next();
        }
    }

    pub fn insert(&mut self, value: &str) {
        if !value.is_empty() {
            self.replace(self.cursor..self.cursor, value);
        }
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.replace(self.previous()..self.cursor, "");
        true
    }

    fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.replace(self.cursor..self.next(), "");
        }
    }

    fn kill(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.kill = self.text[range.clone()].to_owned();
            self.replace(range, "");
        }
    }

    fn yank(&mut self) {
        self.insert(&self.kill.clone());
    }

    pub fn apply_completion(&mut self, completion: &Completion, index: usize) {
        if let Some(choice) = completion.choices.get(index) {
            self.replace_completion(completion.replace.clone(), &choice.value);
        }
    }

    fn replace_completion(&mut self, range: Range<usize>, value: &str) {
        if range.end >= range.start
            && self.text.is_char_boundary(range.start)
            && self.text.is_char_boundary(range.end)
        {
            self.replace(range, value);
        }
    }

    fn load(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }
}

fn is_word(grapheme: &str) -> bool {
    grapheme
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

#[derive(Default)]
struct History {
    entries: Vec<String>,
    position: Option<usize>,
    draft: Option<Snapshot>,
}

impl History {
    fn move_to(&mut self, state: &mut State, older: bool, hooks: &mut impl Hooks) {
        if self.position.is_none() && older {
            self.entries = hooks.history();
            if self.entries.is_empty() {
                return;
            }
            self.draft = Some(state.snapshot());
            self.position = Some(self.entries.len() - 1);
        } else if let Some(position) = self.position {
            self.position = if older {
                Some(position.saturating_sub(1))
            } else if position + 1 < self.entries.len() {
                Some(position + 1)
            } else {
                None
            };
        }
        if let Some(position) = self.position {
            state.load(self.entries[position].clone());
        } else if let Some(draft) = self.draft.take() {
            state.restore(draft);
        }
    }
}

struct Search {
    entries: Vec<String>,
    unique: Vec<usize>,
    query: String,
    matches: Vec<usize>,
    selected: usize,
}

impl Search {
    fn new(entries: Vec<String>) -> Self {
        let mut seen = HashSet::new();
        let unique: Vec<_> = entries
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(index, source)| seen.insert(source.as_str()).then_some(index))
            .collect();
        Self {
            entries,
            matches: unique.clone(),
            unique,
            query: String::new(),
            selected: 0,
        }
    }

    fn update_matches(&mut self) {
        let query = self.query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        self.matches.clear();
        self.matches
            .extend(self.unique.iter().copied().filter(|&index| {
                if words.is_empty() {
                    return true;
                }
                let source = self.entries[index].to_lowercase();
                words.iter().all(|word| source.contains(word))
            }));
        self.selected = 0;
    }

    fn navigate(&mut self, older: bool) {
        let count = self.matches.len();
        if count != 0 {
            self.selected = if older {
                (self.selected + 1) % count
            } else {
                (self.selected + count - 1) % count
            };
        }
    }

    fn selected(&self) -> Option<&str> {
        self.matches
            .get(self.selected)
            .map(|&index| self.entries[index].as_str())
    }
}

struct CompletionMenu {
    completion: Completion,
    matches: Vec<usize>,
    selected: usize,
    query: Option<String>,
}

impl CompletionMenu {
    fn new(completion: Completion) -> Self {
        Self {
            matches: (0..completion.choices.len()).collect(),
            completion,
            selected: 0,
            query: None,
        }
    }

    fn navigate(&mut self, forward: bool) {
        let count = self.matches.len();
        if count > 0 {
            self.selected = if forward {
                (self.selected + 1) % count
            } else {
                (self.selected + count - 1) % count
            };
        }
    }

    fn update_matches(&mut self) {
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

pub struct Editor {
    keymap: Keymap,
    kill: String,
    bindings: bindings::Bindings,
}

impl Editor {
    pub fn new(keymap: Keymap) -> Self {
        Self {
            keymap,
            kill: String::new(),
            bindings: bindings::Bindings::default(),
        }
    }

    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
    }

    /// Replace custom bindings with an rc list of MODE KEY ACTION triples.
    /// An empty list restores the presets. Invalid lists preserve the current bindings.
    pub fn set_bindings(&mut self, words: &[OsString]) -> Result<(), String> {
        self.bindings = bindings::Bindings::parse(words)?;
        Ok(())
    }

    pub fn read(&mut self, hooks: &mut impl Hooks) -> io::Result<Outcome> {
        hooks.prompt_open(false);
        let terminal = input::Terminal::new(libc::STDIN_FILENO)?;
        let mut state = State::new(self.keymap);
        state.kill = std::mem::take(&mut self.kill);
        let mut history = History::default();
        let mut search = None::<Search>;
        let mut menu = None::<CompletionMenu>;
        let mut delete_pending = false;
        let mut prompt_count = 0;
        let mut prompts = Vec::new();
        let mut right = String::new();
        let mut display = render::Display::default();
        let mut output = io::stderr().lock();
        loop {
            let notifications = hooks.notifications();
            if !notifications.is_empty() {
                display.erase(&mut output)?;
                if hooks.semantic_prompt() {
                    // End the input region at a newline without starting a foreground command.
                    output.write_all(b"\x1b]133;I\x07\r\n")?;
                }
                for notice in notifications {
                    writeln!(output, "{}\r", render::visible(&notice))?;
                }
            }
            let logical_lines = state.source().bytes().filter(|byte| *byte == b'\n').count();
            if logical_lines != prompt_count {
                prompt_count = logical_lines;
                prompts.truncate(prompt_count + 1);
                hooks.prompt_open(prompt_count > 0);
            }
            let viewport = terminal.viewport();
            hooks.prompt_viewport(viewport);
            let prompt = hooks.prompt(prompt_count > 0, state.mode());
            if prompt_count == 0 {
                right = prompt.right;
            }
            if prompts.len() <= prompt_count {
                prompts.resize(prompt_count + 1, prompt.left.clone());
            }
            prompts[prompt_count] = prompt.left;
            if prompt_count > 0
                && let Some((primary, updated_right)) = hooks.redraw_primary()
            {
                prompts[0] = primary;
                right = updated_right;
                let (earlier, current) = prompts.split_at_mut(prompt_count);
                for line in &mut earlier[1..] {
                    line.clone_from(&current[0]);
                }
            }
            let highlights = hooks.highlight(state.source());
            let menu_styles = if menu.is_some() {
                (
                    hooks.style("completion_selected"),
                    hooks.style("completion_description"),
                )
            } else {
                (None, None)
            };
            let can_suggest = search.is_none()
                && menu.is_none()
                && state.mode != Mode::ViNormal
                && state.cursor == state.text.len()
                && !state.text.trim().is_empty();
            let suggestion = can_suggest
                .then(|| hooks.suggestion(state.source()))
                .flatten();
            let frame = render::Frame::build(
                &state,
                render::Prompts {
                    left: &prompts,
                    right: &right,
                    layout: prompt.layout.as_ref(),
                    semantic: hooks.semantic_prompt(),
                },
                &highlights,
                search.as_ref(),
                menu.as_ref().map(|menu| render::Menu {
                    state: menu,
                    selection_style: menu_styles.0.as_deref(),
                    description_style: menu_styles.1.as_deref(),
                }),
                suggestion,
                viewport,
            );
            display.draw(&mut output, frame)?;
            let event = terminal.read_event();
            use input::Event;
            if matches!(event, Ok(Event::Tick)) {
                if let Some(Some(completion)) = hooks.poll_completion() {
                    menu = offer_completion(&mut state, completion);
                }
                continue;
            }
            hooks.cancel_completion();
            let event = event?;
            match event {
                Event::Ctrl(b'z') => {
                    display.erase(&mut output)?;
                    terminal.suspend(&mut output)?;
                    continue;
                }
                Event::Interrupt => {
                    display.erase(&mut output)?;
                    write!(output, "^C\r\n")?;
                    output.flush()?;
                    self.kill = state.kill;
                    return Ok(Outcome::Interrupted);
                }
                Event::End => {
                    display.finish(&mut output)?;
                    self.kill = state.kill;
                    return Ok(Outcome::Eof);
                }
                _ => {}
            }
            if let Some(search_state) = &mut search {
                match event {
                    Event::Escape | Event::Ctrl(b'g') => search = None,
                    Event::Enter | Event::Left | Event::Right => {
                        if let Some(selected) = search_state.selected() {
                            state.record();
                            state.load(selected.to_owned());
                            search = None;
                        }
                    }
                    Event::Down | Event::Ctrl(b'n' | b'r') => search_state.navigate(true),
                    Event::Up | Event::Ctrl(b'p') => search_state.navigate(false),
                    Event::Backspace => {
                        if let Some((last, _)) =
                            search_state.query.grapheme_indices(true).next_back()
                        {
                            search_state.query.truncate(last);
                            search_state.update_matches();
                        }
                    }
                    Event::Text(text) | Event::Paste(text) => {
                        search_state.query.push_str(&text);
                        search_state.update_matches();
                    }
                    _ => {}
                }
                continue;
            }
            if let Some(active_menu) = &mut menu {
                match event {
                    Event::Tab | Event::Down => {
                        active_menu.navigate(true);
                        continue;
                    }
                    Event::BackTab | Event::Up => {
                        active_menu.navigate(false);
                        continue;
                    }
                    Event::Enter => {
                        if let Some(&index) = active_menu.matches.get(active_menu.selected) {
                            state.apply_completion(&active_menu.completion, index);
                            menu = None;
                        }
                        continue;
                    }
                    Event::Escape | Event::Ctrl(b'g') => {
                        menu = None;
                        continue;
                    }
                    Event::Ctrl(b'f') => {
                        active_menu.query.get_or_insert_with(String::new);
                        continue;
                    }
                    Event::Text(text) | Event::Paste(text)
                        if let Some(query) = &mut active_menu.query =>
                    {
                        query.push_str(&text);
                        active_menu.update_matches();
                        continue;
                    }
                    Event::Backspace if let Some(query) = &mut active_menu.query => {
                        if let Some((last, _)) = query.grapheme_indices(true).next_back() {
                            query.truncate(last);
                            active_menu.update_matches();
                        }
                        continue;
                    }
                    _ => menu = None,
                }
            }
            let (event, rebound) = self.bindings.apply(state.mode, event);
            if rebound {
                delete_pending = false;
            }
            match event {
                Event::Enter => match hooks.check(state.source()) {
                    Validation::Incomplete => {
                        state.cursor = state.text.len();
                        state.insert("\n");
                    }
                    Validation::Complete => {
                        display.finish(&mut output)?;
                        self.kill = state.kill;
                        return Ok(Outcome::Submitted(state.text));
                    }
                    Validation::Error(message) => {
                        display.finish(&mut output)?;
                        let style = hooks.style("diagnostic").unwrap_or_default();
                        writeln!(output, "{style}{}\x1b[0m\r", render::visible(&message))?;
                        output.flush()?;
                        self.kill = state.kill;
                        return Ok(Outcome::Rejected);
                    }
                },
                Event::Ctrl(b'd') if state.text.is_empty() => {
                    display.erase(&mut output)?;
                    self.kill = state.kill;
                    return Ok(Outcome::Eof);
                }
                Event::Tab if state.mode != Mode::ViNormal || rebound => {
                    if let Some(completion) = hooks.complete(&state.text, state.cursor) {
                        menu = offer_completion(&mut state, completion);
                    }
                }
                Event::Up | Event::Ctrl(b'p') => history.move_to(&mut state, true, hooks),
                Event::Down | Event::Ctrl(b'n') => history.move_to(&mut state, false, hooks),
                Event::Ctrl(b'r') => {
                    search = Some(Search::new(hooks.history()));
                }
                Event::Paste(text) => state.insert(&text),
                other if state.mode == Mode::ViNormal => {
                    vi(&mut state, &mut delete_pending, other);
                }
                other => {
                    let suffix = match other {
                        Event::Right | Event::Ctrl(b'f') | Event::Alt(b'f') if can_suggest => {
                            hooks.suggestion(state.source())
                        }
                        _ => None,
                    };
                    if !accept_suggestion(&mut state, &other, suffix) {
                        insert_mode(&mut state, other);
                    }
                }
            }
        }
    }
}

fn offer_completion(state: &mut State, completion: Completion) -> Option<CompletionMenu> {
    match completion.choices.len() {
        0 => {}
        1 => state.apply_completion(&completion, 0),
        _ => {
            if let Some(common) = completion.common {
                state.replace_completion(completion.replace, &common);
            } else {
                return Some(CompletionMenu::new(completion));
            }
        }
    }
    None
}

fn accept_suggestion(state: &mut State, event: &input::Event, suffix: Option<&str>) -> bool {
    use input::Event;
    let Some(suffix) = suffix.filter(|suffix| !suffix.is_empty()) else {
        return false;
    };
    match event {
        Event::Right | Event::Ctrl(b'f') => state.insert(suffix),
        Event::Alt(b'f') => {
            state.insert(suggestion_word(&state.text, suffix));
        }
        _ => return false,
    }
    true
}

fn suggestion_word<'a>(prefix: &str, suffix: &'a str) -> &'a str {
    use crate::core::{
        Dialect,
        syntax::{Op, TokenKind, lex_with_data},
    };

    let mut source = String::with_capacity(prefix.len() + suffix.len());
    source.push_str(prefix);
    source.push_str(suffix);
    if let Ok(tokens) = lex_with_data(source.as_bytes(), Dialect::Plan9Port, true) {
        let word_part = |kind: &TokenKind| {
            matches!(
                kind,
                TokenKind::Word(..)
                    | TokenKind::Op(Op::Concat | Op::Var | Op::Count | Op::Join | Op::Flatten)
            )
        };
        let mut tokens = tokens.iter().filter(|token| token.span.end > prefix.len());
        if let Some(first) = tokens.next() {
            let mut end = first.span.end;
            if word_part(&first.kind) {
                for token in tokens {
                    if token.span.start != end || !word_part(&token.kind) {
                        break;
                    }
                    end = token.span.end;
                }
            }
            return &suffix[..end - prefix.len()];
        }
    }
    // Imported or incomplete source can contain syntax the rc lexer cannot read.
    let text = suffix.trim_start_matches(char::is_whitespace);
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    &suffix[..suffix.len() - text.len() + end]
}

#[cfg(test)]
#[test]
fn partial_suggestions_accept_a_whole_quoted_or_concatenated_word() {
    assert_eq!(suggestion_word("echo ", "'snow 雪' next"), "'snow 雪'");
    assert_eq!(suggestion_word("echo 'sn", "ow 雪' next"), "ow 雪'");
    assert_eq!(
        suggestion_word("echo a", "lpha^$suffix|cat"),
        "lpha^$suffix"
    );
}

fn insert_mode(state: &mut State, event: input::Event) {
    use input::Event;
    match event {
        Event::Text(text) => state.insert(&text),
        Event::Escape if state.mode == Mode::ViInsert => {
            if state.cursor > state.line_start() {
                state.left();
            }
            state.mode = Mode::ViNormal;
        }
        Event::Left | Event::Ctrl(b'b') => state.left(),
        Event::Right | Event::Ctrl(b'f') => state.right(),
        Event::Home | Event::Ctrl(b'a') => state.cursor = state.line_start(),
        Event::LineEnd | Event::Ctrl(b'e') => state.cursor = state.line_end(),
        Event::Alt(b'b') => state.cursor = state.word_back(),
        Event::Alt(b'f') => state.cursor = state.word_forward(),
        Event::Backspace => {
            state.backspace();
        }
        Event::Delete | Event::Ctrl(b'd') => state.delete(),
        Event::Ctrl(b'k') => {
            let end = state.line_end();
            let end = if end == state.cursor {
                state.next()
            } else {
                end
            };
            state.kill(state.cursor..end);
        }
        Event::Ctrl(b'u') => state.kill(state.line_start()..state.cursor),
        Event::Ctrl(b'w') | Event::Alt(127) => state.kill(state.word_back()..state.cursor),
        Event::Alt(b'd') => state.kill(state.cursor..state.word_forward()),
        Event::Ctrl(b'y') => state.yank(),
        Event::Ctrl(b'_') => state.undo(),
        _ => {}
    }
}

fn vi(state: &mut State, pending: &mut bool, event: input::Event) {
    use input::Event;
    match event {
        Event::Text(text) => {
            if std::mem::take(pending) {
                match text.as_str() {
                    "d" => state.kill(state.line_start()..state.line_end()),
                    "w" => state.kill(state.cursor..state.vi_next_word()),
                    "b" => state.kill(state.word_back()..state.cursor),
                    "$" => state.kill(state.cursor..state.line_end()),
                    _ => {}
                }
                return;
            }
            match text.as_str() {
                "i" => state.mode = Mode::ViInsert,
                "a" => {
                    state.right();
                    state.mode = Mode::ViInsert;
                }
                "I" => {
                    state.cursor = state.line_start();
                    state.mode = Mode::ViInsert;
                }
                "A" => {
                    state.cursor = state.line_end();
                    state.mode = Mode::ViInsert;
                }
                "h" => state.left(),
                "l" => state.right(),
                "0" => state.cursor = state.line_start(),
                "$" => state.cursor = state.line_end(),
                "b" => state.cursor = state.word_back(),
                "w" => state.cursor = state.vi_next_word(),
                "d" => *pending = true,
                "D" => state.kill(state.cursor..state.line_end()),
                "x" => state.delete(),
                "u" => state.undo(),
                "p" => {
                    state.right();
                    state.yank();
                }
                _ => {}
            }
        }
        Event::Escape => *pending = false,
        other => insert_mode(state, other),
    }
}
