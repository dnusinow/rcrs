//! Stateful line editing and terminal rendering for an interactive session.
mod bindings;
mod help_browser;
mod input;
mod picker;
mod prompt;
mod render;
mod theme_browser;

pub use bindings::{BindingMap, Bindings, DEFAULT_CHORD_TIMEOUT};
pub use help_browser::{
    BrowserHooks, HelpLink, HelpStart, HelpTopic, browse_help, browse_help_from, show_help_topic,
};
pub use picker::PickerKind;
pub use prompt::{PromptLayout, PromptNode, render_prompt_nodes};
pub use render::render_prompt;
pub use theme_browser::{ThemePreview, browse_themes, browse_themes_with_bindings};

use bindings::{ChordState, Dispatch, PREFIX_HINT_DELAY};
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::ops::Range;
use std::time::{Duration, Instant};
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
    Pending(String),
    Error(String),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Submitted(String),
    Interrupted,
    Rejected,
    Eof,
}

#[derive(Default)]
pub struct BindingRun {
    pub actions: Vec<EditorAction>,
    pub exited: bool,
    pub refresh: bool,
    pub reset_overlays: bool,
}

macro_rules! editor_actions {
    ($( $action:ident, $name:literal, $description:literal; )+) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum EditorAction { $( $action, )+ }

        pub const ACTIONS: &[(&str, &str)] = &[ $( ($name, $description), )+ ];

        impl EditorAction {
            pub fn parse(name: &OsStr) -> Option<Self> {
                match name.to_str()? {
                    $( $name => Some(Self::$action), )+
                    _ => None,
                }
            }
        }
    }
}

editor_actions! {
    Submit, "submit", "Submit the current command or continue incomplete input.";
    BackwardChar, "backward-char", "Move back one character.";
    ForwardChar, "forward-char", "Move forward one character.";
    BackwardWord, "backward-word", "Move back one word.";
    ForwardWord, "forward-word", "Move forward one word.";
    BeginningOfLine, "beginning-of-line", "Move to the beginning of the line.";
    EndOfLine, "end-of-line", "Move to the end of the line.";
    BackwardDelete, "backward-delete", "Delete the previous character.";
    ForwardDelete, "forward-delete", "Delete the next character.";
    KillLine, "kill-line", "Save and delete the rest of the line.";
    BackwardKillLine, "backward-kill-line", "Save and delete to the beginning of the line.";
    KillWord, "kill-word", "Save and delete the following word.";
    BackwardKillWord, "backward-kill-word", "Save and delete the previous word.";
    SetMark, "set-mark", "Toggle a mark at the cursor for a selection.";
    QuoteRegion, "quote-region", "Quote the selected text as one rc word.";
    DeletePathComponent, "delete-path-component", "Cut the previous path component.";
    Yank, "yank", "Insert the last killed text.";
    YankPop, "yank-pop", "Replace the last yank with an older cut.";
    BrowseKillRing, "browse-kill-ring", "Search the kill ring and paste a selected cut.";
    BrowseEditorActions, "browse-editor-actions", "Search for an editor action and run it on the current draft.";
    InsertLiteralSpace, "insert-literal-space", "Insert a space without expanding an abbreviation.";
    TransposeChars, "transpose-chars", "Swap neighboring characters.";
    TransposeArguments, "transpose-arguments", "Swap neighboring shell arguments.";
    Undo, "undo", "Undo the last buffer edit.";
    HistoryPrevious, "history-previous", "Move to an older command.";
    HistoryNext, "history-next", "Move to a newer command.";
    HistorySearch, "history-search", "Open incremental history search.";
    HistoryAccept, "history-accept", "Insert the selected command from history.";
    ReplayNextHistory, "replay-next-history", "Submit the draft and load the next command from the recall snapshot.";
    InsertLastWord, "insert-last-word", "Insert the last history argument. Repeat to use an older entry.";
    PushLine, "push-line", "Stash the current draft and restore it after the next prompt turn.";
    PickFile, "pick-file", "Search for files or directories to insert as arguments.";
    PickDirectory, "pick-directory", "Search for a directory and change to it.";
    PickProvider, "pick-provider", "Open a picker backed by an rcrs function.";
    DirectoryBack, "directory-back", "Visit the previous directory on an empty draft or move back a word.";
    DirectoryForward, "directory-forward", "Visit the next directory on an empty draft or move forward a word.";
    EditBuffer, "edit-buffer", "Open the draft in an external editor and read it back.";
    HelpAtCursor, "help-at-cursor", "Show documentation for the command at the cursor.";
    BrowseHelp, "browse-help", "Open the help browser.";
    DescribeKey, "describe-key", "Read a key sequence and explain what it does.";
    PrefixHints, "prefix-hints", "List key sequences with ordinary prefixes in the current keymap.";
    Complete, "complete", "Complete the word at the cursor.";
    CompletionNext, "completion-next", "Select the next completion.";
    CompletionPrevious, "completion-previous", "Select the previous completion.";
    CompletionAccept, "completion-accept", "Apply the selected completion.";
    CompletionFilter, "completion-filter", "Filter the completion menu.";
    SearchBackwardDelete, "search-backward-delete", "Delete the last character of the current search.";
    AcceptSuggestion, "accept-suggestion", "Accept the full history suggestion.";
    AcceptSuggestionWord, "accept-suggestion-word", "Accept the next word of the history suggestion.";
    ForwardCharOrSuggestion, "forward-char-or-suggestion", "Accept the current suggestion or move forward one character.";
    ForwardWordOrSuggestion, "forward-word-or-suggestion", "Accept the next word of a suggestion or move forward one word.";
    ViNormal, "vi-normal", "Switch to vi normal mode.";
    ViInsert, "vi-insert", "Switch to vi insert mode.";
    ViAppend, "vi-append", "Insert after the current character.";
    ViInsertAtBeginning, "vi-insert-at-beginning", "Insert at the beginning of the line.";
    ViAppendAtEnd, "vi-append-at-end", "Insert at the end of the line.";
    ViNextWord, "vi-next-word", "Move to the beginning of the next word.";
    ViDeletePrefix, "vi-delete-prefix", "Wait for a vi deletion motion.";
    ViCancelMotion, "vi-cancel-motion", "Clear a pending vi deletion motion.";
    ViDeleteLine, "vi-delete-line", "Save and delete to the end of the current line.";
    ViDeleteEntireLine, "vi-delete-entire-line", "Save and delete the current line.";
    ViKillWord, "vi-kill-word", "Save and delete to the beginning of the next word.";
    ViYankAfter, "vi-yank-after", "Insert the last killed text after the cursor.";
    Cancel, "cancel", "Cancel the current overlay or clear the draft.";
    EofOrDelete, "eof-or-delete", "Exit on an empty buffer or delete the next character.";
    BrowserNext, "browser-next", "Select the next item in a browser.";
    BrowserPrevious, "browser-previous", "Select the previous item in a browser.";
    BrowserFirst, "browser-first", "Select the first item in a browser.";
    BrowserLast, "browser-last", "Select the last item in a browser.";
    BrowserAccept, "browser-accept", "Open or apply the selected item.";
    BrowserSearch, "browser-search", "Search or filter the browser.";
    Ignore, "ignore", "Consume the key without changing the editor.";
}

impl EditorAction {
    pub fn maps(self) -> &'static [BindingMap] {
        use BindingMap::*;
        const EDITOR: &[BindingMap] = &[Emacs, ViInsert, ViNormal, Completion, HistorySearch];
        match self {
            Self::BrowserNext
            | Self::BrowserPrevious
            | Self::BrowserFirst
            | Self::BrowserLast
            | Self::BrowserAccept
            | Self::BrowserSearch => &[ThemeBrowser, HelpBrowser],
            Self::CompletionNext
            | Self::CompletionPrevious
            | Self::CompletionAccept
            | Self::CompletionFilter => &[Completion],
            Self::HistoryAccept => &[HistorySearch],
            Self::SearchBackwardDelete => &[Completion, HistorySearch, ThemeBrowser, HelpBrowser],
            Self::Cancel | Self::Ignore => &BindingMap::ALL,
            _ => EDITOR,
        }
    }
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

    fn bindings(&self) -> Option<&RefCell<Bindings>> {
        None
    }

    fn editing_map(&mut self, _map: BindingMap) {}

    fn chord_timeout(&self) -> Duration {
        DEFAULT_CHORD_TIMEOUT
    }

    fn prefix_hints(&self) -> bool {
        true
    }

    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
        match words {
            [editor, action] if editor == "editor" => EditorAction::parse(action),
            _ => None,
        }
    }

    fn run_binding(&mut self, _words: &[OsString], _map: BindingMap) -> io::Result<BindingRun> {
        Ok(BindingRun::default())
    }

    fn edit_buffer(&mut self, _source: &str, _cursor: usize) -> io::Result<Option<String>> {
        Ok(None)
    }

    fn help_at_cursor(&mut self, _source: &str, _cursor: usize) -> io::Result<()> {
        Ok(())
    }

    fn browse_help(&mut self) -> io::Result<()> {
        Ok(())
    }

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

    /// Start a picker request. Its result arrives through `poll_completion`.
    fn start_picker(
        &mut self,
        _kind: &PickerKind,
        _source: &str,
        _cursor: usize,
        _query: &str,
    ) -> bool {
        false
    }

    fn pick_directory(&mut self, _path: &str) -> io::Result<()> {
        Ok(())
    }

    fn picker_binding(&self, _words: &[OsString]) -> Option<OsString> {
        None
    }

    /// A completed request may have no candidates. An outer `None` means no reply is ready.
    fn poll_completion(&mut self) -> Option<Option<Completion>> {
        None
    }

    /// Invalidate any pending request before acting on another key.
    fn cancel_completion(&mut self) {}

    fn navigate_directory(&mut self, _older: bool) -> io::Result<bool> {
        Ok(false)
    }

    fn history(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn history_argument<'a>(&self, source: &'a str) -> Option<&'a str> {
        crate::core::syntax::last_argument(source, crate::core::Dialect::Plan9Port, true)
    }

    fn argument_pair(&self, source: &str, cursor: usize) -> Option<(Range<usize>, Range<usize>)> {
        crate::core::syntax::adjacent_arguments(
            source,
            cursor,
            crate::core::Dialect::Plan9Port,
            true,
        )
    }

    fn word_context(&self, source: &str, cursor: usize) -> Option<crate::completion::Context> {
        crate::completion::context(source, cursor, crate::core::Dialect::Plan9Port)
    }

    fn abbreviation(&self, _source: &str, _cursor: usize) -> Option<(Range<usize>, String)> {
        None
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
    mark: Option<usize>,
}

struct YankCycle {
    range: Range<usize>,
    index: usize,
}

pub struct State {
    text: String,
    cursor: usize,
    mode: Mode,
    undo: Vec<Snapshot>,
    mark: Option<usize>,
    kill_ring: VecDeque<String>,
    yank_cycle: Option<YankCycle>,
    pending_syntax: Option<String>,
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
            mark: None,
            kill_ring: VecDeque::new(),
            yank_cycle: None,
            pending_syntax: None,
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
            mark: self.mark,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor;
        self.mark = snapshot.mark;
    }

    fn record(&mut self) {
        const MAX_UNDO: usize = 128;
        if self.undo.len() == MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(self.snapshot());
    }

    fn undo(&mut self) {
        self.yank_cycle = None;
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

    fn move_line(&mut self, older: bool) -> bool {
        let start = self.line_start();
        let end = self.line_end();
        let destination = if older && start > 0 {
            let previous_end = start - 1;
            let previous_start = self.text[..previous_end]
                .rfind('\n')
                .map_or(0, |index| index + 1);
            previous_start..previous_end
        } else if !older && end < self.text.len() {
            let next_start = end + 1;
            let next_end = self.text[next_start..]
                .find('\n')
                .map_or(self.text.len(), |index| next_start + index);
            next_start..next_end
        } else {
            return false;
        };
        let column = self.text[start..self.cursor].graphemes(true).count();
        self.cursor = self.text[destination.clone()]
            .grapheme_indices(true)
            .nth(column)
            .map_or(destination.end, |(offset, _)| destination.start + offset);
        true
    }

    fn transpose_chars(&mut self) {
        let start = self.line_start();
        let end = self.line_end();
        let middle = if self.cursor == end {
            self.previous()
        } else {
            self.cursor
        };
        if middle <= start {
            return;
        }
        let mut boundaries = self.text[start..end]
            .grapheme_indices(true)
            .map(|(index, _)| start + index)
            .chain([end]);
        let left = boundaries
            .by_ref()
            .take_while(|&index| index < middle)
            .last()
            .unwrap();
        let right = boundaries.next().unwrap_or(end);
        self.transpose(left..middle, middle..right);
    }

    fn transpose(&mut self, left: Range<usize>, right: Range<usize>) {
        let value = format!(
            "{}{}{}",
            &self.text[right.clone()],
            &self.text[left.end..right.start],
            &self.text[left.clone()]
        );
        self.replace(left.start..right.end, &value);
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
        self.yank_cycle = None;
        self.record();
        self.mark = None;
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
            const MAX_KILLS: usize = 16;
            self.kill_ring
                .push_front(self.text[range.clone()].to_owned());
            self.kill_ring.truncate(MAX_KILLS);
            self.replace(range, "");
        }
    }

    fn delete_path_component(&mut self, context: Option<crate::completion::Context>) {
        let Some(context) = context else { return };
        let word = &self.text[context.replace.start..self.cursor];
        let closes_quote = context.quoted
            && self.cursor == context.replace.end
            && word.bytes().rev().take_while(|&byte| byte == b'\'').count() % 2 == 1;
        let end = self.cursor - usize::from(closes_quote);
        let prefix = &self.text[context.replace.start..end];
        if let Some(slash) = prefix.trim_end_matches('/').rfind('/') {
            let mut start = context.replace.start + slash + 1;
            if closes_quote && self.text[start..end].starts_with('\'') {
                start += 1;
            }
            self.kill(start..end);
        }
    }

    fn selection(&self) -> Option<Range<usize>> {
        let mark = self.mark.filter(|&mark| mark != self.cursor)?;
        Some(mark.min(self.cursor)..mark.max(self.cursor))
    }

    fn quote_region(&mut self) {
        if let Some(range) = self.selection() {
            let content = format!("'{}'", self.text[range.clone()].replace('\'', "''"));
            self.replace(range, &content);
        }
    }

    fn yank(&mut self) {
        let cursor = self.cursor;
        self.yank_from_ring(cursor..cursor, 0);
    }

    fn yank_pop(&mut self) {
        if self.kill_ring.len() > 1
            && let Some(cycle) = self.yank_cycle.take()
        {
            let index = (cycle.index + 1) % self.kill_ring.len();
            self.yank_from_ring(cycle.range, index);
        }
    }

    fn yank_from_ring(&mut self, range: Range<usize>, index: usize) {
        if let Some(text) = self.kill_ring.get(index).cloned() {
            let start = range.start;
            self.replace(range, &text);
            self.yank_cycle = Some(YankCycle {
                range: start..start + text.len(),
                index,
            });
        }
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
        self.mark = None;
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
    prefix_len: usize,
    last_word: Option<HistoryWord>,
}

struct HistoryWord {
    remaining: std::vec::IntoIter<String>,
    range: Range<usize>,
}

impl History {
    fn insert_last_word(&mut self, state: &mut State, hooks: &mut impl Hooks) {
        let cycle = self.last_word.get_or_insert_with(|| HistoryWord {
            remaining: hooks.history().into_iter(),
            range: state.cursor..state.cursor,
        });
        while let Some(entry) = cycle.remaining.next_back() {
            if let Some(word) = hooks.history_argument(&entry) {
                state.replace(cycle.range.clone(), word);
                cycle.range.end = cycle.range.start + word.len();
                break;
            }
        }
    }

    fn move_to(&mut self, state: &mut State, older: bool, hooks: &mut impl Hooks) {
        if self.position.is_none() {
            if state.move_line(older) || !older {
                return;
            }
            self.entries = hooks.history();
            self.draft = Some(state.snapshot());
            self.prefix_len = state.cursor();
        }

        let Some(draft) = &self.draft else {
            return;
        };
        let prefix = &draft.text[..self.prefix_len];
        let matches = |entry: &String| entry.starts_with(prefix);
        if older {
            let before = self.position.unwrap_or(self.entries.len());
            let Some(position) = self.entries[..before].iter().rposition(matches) else {
                if self.position.is_none() {
                    self.draft = None;
                }
                return;
            };
            self.position = Some(position);
        } else if let Some(position) = self.position {
            self.position = self.entries[position + 1..]
                .iter()
                .position(matches)
                .map(|offset| position + 1 + offset);
        }

        if let Some(position) = self.position {
            state.load(self.entries[position].clone());
        } else if let Some(draft) = self.draft.take() {
            state.restore(draft);
        }
    }
    fn accept_search(&mut self, search: &mut Option<Search>, state: &mut State) {
        let Some(position) = search.as_ref().and_then(|search| search.selected_index()) else {
            return;
        };
        let Some(search) = search.take() else {
            return;
        };
        self.entries = search.entries;
        self.position = Some(position);
        self.draft = Some(state.snapshot());
        self.prefix_len = 0;
        state.record();
        state.load(self.entries[position].clone());
    }

    fn next_replay(&mut self) -> Option<String> {
        let next = self.position? + 1;
        let source = self.entries.get(next)?.clone();
        self.position = Some(next);
        self.prefix_len = 0;
        Some(source)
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

    fn selected_index(&self) -> Option<usize> {
        self.matches.get(self.selected).copied()
    }
}

struct CompletionMenu {
    completion: Completion,
    matches: Vec<usize>,
    selected: usize,
    query: Option<String>,
    picker: Option<picker::Selection>,
}

impl CompletionMenu {
    fn new(completion: Completion) -> Self {
        Self {
            matches: (0..completion.choices.len()).collect(),
            completion,
            selected: 0,
            query: None,
            picker: None,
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
    kill_ring: VecDeque<String>,
    bindings: bindings::Bindings,
    stashed: Vec<(State, History)>,
}

impl Editor {
    pub fn new(keymap: Keymap) -> Self {
        Self {
            keymap,
            kill_ring: VecDeque::new(),
            bindings: bindings::Bindings::default(),
            stashed: Vec::new(),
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
        let (mut state, mut history) = self
            .stashed
            .pop()
            .unwrap_or_else(|| (State::new(self.keymap), History::default()));
        state.kill_ring = std::mem::take(&mut self.kill_ring);
        let mut search = None::<Search>;
        let mut menu = None::<CompletionMenu>;
        let mut delete_pending = false;
        let mut delete_started = None;
        let mut prompt_count = 0;
        let mut prompts = Vec::new();
        let mut right = String::new();
        let mut display = render::Display::default();
        let mut output = io::stderr().lock();
        let mut chord = ChordState::default();
        let mut dispatches = VecDeque::new();
        'editing: loop {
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
            let mut highlights = hooks.highlight(state.source());
            if let Some(range) = state.selection() {
                let style = hooks.style("selection").unwrap_or_else(|| "\x1b[7m".into());
                highlights.insert(0, Highlight { range, style });
            }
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
            let map = if search.is_some() {
                BindingMap::HistorySearch
            } else if menu.is_some() {
                BindingMap::Completion
            } else {
                BindingMap::from(state.mode())
            };
            let mut frame = render::Frame::build(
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
            if let Some(message) = state.pending_syntax.take() {
                frame.add_hints(vec![message], viewport);
            }
            if hooks.prefix_hints() {
                let configured = hooks.bindings().map(RefCell::borrow);
                let bindings = configured.as_deref().unwrap_or(&self.bindings);
                if let Some(hint) = chord.prefix_hint(bindings, map, Instant::now()) {
                    frame.add_hints(hint, viewport);
                } else if map == BindingMap::ViNormal
                    && delete_pending
                    && delete_started
                        .is_some_and(|time: Instant| time.elapsed() >= PREFIX_HINT_DELAY)
                {
                    frame.add_hints(
                        bindings.prefix_hint(map, &[input::Event::Text("d".into())]),
                        viewport,
                    );
                }
            }
            display.draw(&mut output, frame)?;
            use input::Event;
            hooks.editing_map(map);
            let event = 'dispatch: loop {
                if dispatches.is_empty() {
                    let expired = {
                        let configured = hooks.bindings().map(RefCell::borrow);
                        let bindings = configured.as_deref().unwrap_or(&self.bindings);
                        chord.expire(bindings, Instant::now())
                    };
                    if let Some(expired) = expired {
                        dispatches.push_back(expired);
                    } else {
                        let event = terminal.read_event_until(chord.deadline())?;
                        if event == Event::Tick {
                            if chord.deadline().is_none()
                                && let Some(result) = hooks.poll_completion()
                            {
                                if let Some(active) =
                                    menu.as_mut().filter(|menu| menu.picker.is_some())
                                {
                                    active.receive_choices(result);
                                } else if let Some(completion) = result {
                                    menu = offer_completion(&mut state, completion);
                                }
                            }
                            continue 'editing;
                        }
                        if menu.as_ref().is_none_or(|menu| menu.picker.is_none()) {
                            hooks.cancel_completion();
                        }
                        dispatches.push_back(Dispatch::Retry(event));
                    }
                }

                match dispatches.pop_front().expect("editor dispatch queued") {
                    Dispatch::Retry(Event::Interrupt) => {
                        chord.discard();
                        break Event::Interrupt;
                    }
                    Dispatch::Retry(event) => {
                        let configured = hooks.bindings().map(RefCell::borrow);
                        let bindings = configured.as_deref().unwrap_or(&self.bindings);
                        dispatches.extend(chord.feed(
                            bindings,
                            map,
                            event,
                            Instant::now(),
                            hooks.chord_timeout(),
                        ));
                        continue;
                    }
                    Dispatch::Key(event) => break event,
                    dispatch @ (Dispatch::Action(_) | Dispatch::Command(_)) => {
                        let (preset, words) = match dispatch {
                            Dispatch::Action(action) => (Some(action), Vec::new()),
                            Dispatch::Command(words) => (None, words),
                            _ => unreachable!(),
                        };
                        delete_pending = false;
                        if let Some(name) = hooks.picker_binding(&words) {
                            let kind = PickerKind::Provider(Some(name));
                            if hooks.start_picker(&kind, state.source(), state.cursor(), "") {
                                search = None;
                                menu = Some(CompletionMenu::picker(kind));
                            }
                            history.last_word = None;
                            continue 'editing;
                        }
                        let run =
                            if let Some(action) = preset.or_else(|| hooks.binding_action(&words)) {
                                BindingRun {
                                    actions: vec![action],
                                    ..BindingRun::default()
                                }
                            } else {
                                state.yank_cycle = None;
                                display.erase(&mut output)?;
                                terminal.leave(&mut output)?;
                                drop(output);
                                let result = hooks.run_binding(&words, map);
                                output = io::stderr().lock();
                                if !result.as_ref().is_ok_and(|run| run.exited) {
                                    terminal.resume(&mut output)?;
                                }
                                result?
                            };
                        if run.exited {
                            self.kill_ring = state.kill_ring;
                            return Ok(Outcome::Eof);
                        }
                        if run.refresh {
                            hooks.cancel_completion();
                            if run.reset_overlays {
                                menu = None;
                                search = None;
                            }
                            let prompt = hooks.prompt(false, state.mode());
                            prompts[0] = prompt.left;
                            right = prompt.right;
                        }
                        for action in run.actions {
                            if menu.as_ref().is_some_and(|menu| menu.picker.is_some())
                                && let Some(event) = picker::bound_event(action)
                            {
                                if let Some(event) = event {
                                    break 'dispatch event;
                                }
                                continue;
                            }
                            let outcome = match apply_editor_action(
                                action,
                                &mut state,
                                &mut history,
                                &mut search,
                                &mut menu,
                                &mut delete_pending,
                                hooks,
                            ) {
                                ActionEffect::None => None,
                                ActionEffect::Submit => {
                                    submit(&mut state, &mut display, &mut output, hooks)?
                                }
                                ActionEffect::ReplayNext => {
                                    let outcome =
                                        submit(&mut state, &mut display, &mut output, hooks)?;
                                    if matches!(outcome, Some(Outcome::Submitted(_)))
                                        && let Some(source) = history.next_replay()
                                    {
                                        let mut next = State::new(self.keymap);
                                        next.load(source);
                                        self.stashed.push((next, std::mem::take(&mut history)));
                                    }
                                    outcome
                                }
                                ActionEffect::Interrupted => {
                                    display.erase(&mut output)?;
                                    write!(output, "^C\r\n")?;
                                    output.flush()?;
                                    Some(Outcome::Interrupted)
                                }
                                ActionEffect::Eof => {
                                    display.erase(&mut output)?;
                                    Some(Outcome::Eof)
                                }
                                ActionEffect::BrowseEditorActions => {
                                    let map = state.mode().into();
                                    let shortcuts = {
                                        let configured = hooks.bindings().map(RefCell::borrow);
                                        configured
                                            .as_deref()
                                            .unwrap_or(&self.bindings)
                                            .action_keys(map, |words| hooks.binding_action(words))
                                    };
                                    hooks.cancel_completion();
                                    search = None;
                                    menu = Some(CompletionMenu::editor_actions(map, &shortcuts));
                                    None
                                }
                                ActionEffect::NavigateDirectory(older) => {
                                    if hooks.navigate_directory(older)? {
                                        hooks.cancel_completion();
                                        search = None;
                                        menu = None;
                                    }
                                    None
                                }
                                ActionEffect::EditBuffer
                                | ActionEffect::HelpAtCursor
                                | ActionEffect::BrowseHelp => {
                                    display.erase(&mut output)?;
                                    terminal.leave(&mut output)?;
                                    drop(output);
                                    let result = match action {
                                        EditorAction::EditBuffer => {
                                            hooks.edit_buffer(state.source(), state.cursor())
                                        }
                                        EditorAction::HelpAtCursor => hooks
                                            .help_at_cursor(state.source(), state.cursor())
                                            .map(|()| None),
                                        _ => hooks.browse_help().map(|()| None),
                                    };
                                    output = io::stderr().lock();
                                    terminal.resume(&mut output)?;
                                    match result {
                                        Ok(Some(revised)) if revised != state.text => {
                                            state.replace(0..state.text.len(), &revised);
                                            search = None;
                                            menu = None;
                                        }
                                        Ok(_) => {}
                                        Err(error) => writeln!(
                                            output,
                                            "editor: {}\r",
                                            render::visible(&error.to_string())
                                        )?,
                                    }
                                    None
                                }
                                ActionEffect::DescribeKey | ActionEffect::PrefixHints => {
                                    let mut bindings = hooks.bindings().map_or_else(
                                        || self.bindings.clone(),
                                        |b| b.borrow().clone(),
                                    );
                                    bindings.set_base_map(state.mode().into());
                                    display.erase(&mut output)?;
                                    if action == EditorAction::DescribeKey {
                                        if let Some(report) = probe_key(
                                            &terminal,
                                            &mut output,
                                            &bindings,
                                            map,
                                            hooks.chord_timeout(),
                                            menu.as_ref().is_some_and(|menu| menu.query.is_some()),
                                        )? {
                                            writeln!(output, "{}\r", render::visible(&report))?;
                                        }
                                    } else {
                                        let continuations = bindings.continuations(map, &[]);
                                        if continuations.is_empty() {
                                            writeln!(
                                                output,
                                                "No ordinary prefixes in {}\r",
                                                map.name()
                                            )?;
                                        }
                                        for continuation in continuations {
                                            writeln!(
                                                output,
                                                "{}\r",
                                                render::visible(&continuation)
                                            )?;
                                        }
                                    }
                                    output.flush()?;
                                    None
                                }
                                ActionEffect::Stash => {
                                    if !state.text.is_empty() {
                                        let kill = std::mem::take(&mut state.kill_ring);
                                        let draft =
                                            std::mem::replace(&mut state, State::new(self.keymap));
                                        self.stashed.push((draft, History::default()));
                                        state.kill_ring = kill;
                                        history = History::default();
                                        delete_pending = false;
                                        search = None;
                                        menu = None;
                                        chord.discard();
                                        hooks.prompt_open(false);
                                    }
                                    None
                                }
                            };
                            delete_started = delete_pending.then(Instant::now);
                            if let Some(outcome) = outcome {
                                self.kill_ring = state.kill_ring;
                                return Ok(outcome);
                            }
                        }
                        continue 'editing;
                    }
                }
            };
            if let Some(active) = menu.as_mut().filter(|menu| menu.picker.is_some())
                && !matches!(event, Event::End | Event::Ctrl(b'z'))
            {
                let change = match active.picker_event(event, &mut state) {
                    picker::Effect::Stay => continue 'editing,
                    picker::Effect::QueryChanged => {
                        hooks.cancel_completion();
                        let query = active.query.as_deref().unwrap_or_default();
                        let selection = active.picker.as_ref().unwrap();
                        let started = hooks.start_picker(
                            &selection.kind,
                            state.source(),
                            state.cursor(),
                            query,
                        );
                        active.reset_choices(started);
                        continue 'editing;
                    }
                    picker::Effect::Close => None,
                    picker::Effect::ChangeDirectory(path) => Some(path),
                    picker::Effect::RunAction(action) => {
                        dispatches.push_front(Dispatch::Action(action));
                        None
                    }
                };
                menu = None;
                hooks.cancel_completion();
                if let Some(path) = change {
                    display.erase(&mut output)?;
                    match hooks.pick_directory(&path) {
                        Ok(()) => {
                            let prompt = hooks.prompt(false, state.mode());
                            prompts[0] = prompt.left;
                            right = prompt.right;
                        }
                        Err(error) => {
                            writeln!(output, "picker: {}\r", render::visible(&error.to_string()))?
                        }
                    }
                }
                continue 'editing;
            }
            history.last_word = None;
            state.yank_cycle = None;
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
                    self.kill_ring = state.kill_ring;
                    return Ok(Outcome::Interrupted);
                }
                Event::End => {
                    display.finish(&mut output)?;
                    self.kill_ring = state.kill_ring;
                    return Ok(Outcome::Eof);
                }
                _ => {}
            }
            if let Some(search_state) = &mut search {
                match event {
                    Event::Escape | Event::Ctrl(b'g') => search = None,
                    Event::Enter | Event::Left | Event::Right => {
                        history.accept_search(&mut search, &mut state);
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
                    other => {
                        menu = None;
                        dispatches.push_front(Dispatch::Retry(other));
                        continue;
                    }
                }
            }
            match event {
                Event::Enter => {
                    if let Some(outcome) = submit(&mut state, &mut display, &mut output, hooks)? {
                        self.kill_ring = state.kill_ring;
                        return Ok(outcome);
                    }
                }
                Event::Ctrl(b'd') if state.text.is_empty() => {
                    display.erase(&mut output)?;
                    self.kill_ring = state.kill_ring;
                    return Ok(Outcome::Eof);
                }
                Event::Tab if state.mode != Mode::ViNormal => {
                    if let Some(completion) = hooks.complete(&state.text, state.cursor) {
                        menu = offer_completion(&mut state, completion);
                    }
                }
                Event::Up | Event::Ctrl(b'p') => history.move_to(&mut state, true, hooks),
                Event::Down | Event::Ctrl(b'n') => history.move_to(&mut state, false, hooks),
                Event::Ctrl(b'r') => {
                    search = Some(Search::new(hooks.history()));
                }
                Event::Text(text) if text == " " && state.mode != Mode::ViNormal => {
                    if let Some((range, mut expansion)) =
                        hooks.abbreviation(state.source(), state.cursor())
                    {
                        expansion.push(' ');
                        state.replace(range, &expansion);
                    } else {
                        state.insert(" ");
                    }
                }
                Event::Paste(text) => state.insert(&text),
                Event::Ctrl(b'g') if state.mark.is_some() => state.mark = None,
                other if state.mode == Mode::ViNormal => {
                    vi(&mut state, &mut delete_pending, other);
                    delete_started = delete_pending.then(Instant::now);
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

fn submit(
    state: &mut State,
    display: &mut render::Display,
    output: &mut impl Write,
    hooks: &mut impl Hooks,
) -> io::Result<Option<Outcome>> {
    Ok(match hooks.check(state.source()) {
        validation @ (Validation::Incomplete | Validation::Pending(_)) => {
            if let Validation::Pending(reason) = validation {
                state.pending_syntax = Some(reason);
            }
            state.cursor = state.text.len();
            state.insert("\n");
            None
        }
        Validation::Complete => {
            display.finish(output)?;
            Some(Outcome::Submitted(std::mem::take(&mut state.text)))
        }
        Validation::Error(message) => {
            display.finish(output)?;
            let style = hooks.style("diagnostic").unwrap_or_default();
            writeln!(output, "{style}{}\x1b[0m\r", render::visible(&message))?;
            Some(Outcome::Rejected)
        }
    })
}

fn probe_key(
    terminal: &input::Terminal,
    output: &mut impl Write,
    bindings: &Bindings,
    map: BindingMap,
    timeout: Duration,
    completion_filter: bool,
) -> io::Result<Option<String>> {
    use bindings::BindingMatch;
    use input::Event;

    writeln!(output, "Describe key ({})  Ctrl-G cancels\r", map.name())?;
    output.flush()?;
    let mut chord = ChordState::default();
    let mut keys = Vec::new();
    let mut dispatch_map = map;
    loop {
        let event = terminal.read_event_until(chord.deadline())?;
        let now = Instant::now();
        let ordinary = match event {
            Event::Ctrl(b'g') | Event::End => return Ok(None),
            Event::Paste(_) => return Ok(Some("paste: insert pasted text".into())),
            Event::Tick if chord.expire(bindings, now).is_some() => true,
            Event::Tick => continue,
            Event::Escape if !keys.is_empty() && chord.deadline().is_none() => return Ok(None),
            event => {
                if map == BindingMap::Completion
                    && keys.is_empty()
                    && bindings.lookup(map, std::slice::from_ref(&event)) == BindingMatch::Unbound
                {
                    match event {
                        Event::Text(_) if completion_filter => {
                            let canonical = bindings::key_sequence(&[event]);
                            return Ok(Some(format!(
                                "{canonical}: filter completions (completion, preset)"
                            )));
                        }
                        Event::Tab
                        | Event::Down
                        | Event::BackTab
                        | Event::Up
                        | Event::Enter
                        | Event::Escape
                        | Event::Ctrl(b'f' | b'z')
                        | Event::Interrupt => {}
                        Event::Backspace if completion_filter => {}
                        _ => dispatch_map = bindings.base_map(),
                    }
                }
                keys.push(event.clone());
                let timed = chord.deadline().is_some();
                let dispatches = chord.feed(bindings, dispatch_map, event, now, timeout);
                if dispatches.is_empty() {
                    continue;
                }
                if timed && matches!(dispatches.last(), Some(Dispatch::Retry(_))) {
                    true
                } else if keys.len() == 1
                    && !bindings.continuations(dispatch_map, &keys).is_empty()
                    && matches!(dispatches.as_slice(), [Dispatch::Key(_)])
                {
                    // Vi's preset motion prefix is handled by the editor's
                    // fallback event path.
                    continue;
                } else {
                    false
                }
            }
        };
        if ordinary {
            keys.truncate(1);
        }
        let canonical = bindings::key_sequence(&keys);
        let result = if map != dispatch_map {
            bindings.show_fallback(&keys, !ordinary)
        } else if ordinary {
            bindings.show_ordinary(dispatch_map, &keys[0])
        } else {
            bindings.show(map, &keys)
        };
        let Ok(crate::data::Value::Dict(fields)) = result else {
            return Ok(Some(format!("{canonical}: unbound in {}", map.name())));
        };
        let get = |field: &str| {
            fields
                .iter()
                .find(|(key, _)| key == field)
                .map(|(_, value)| value)
        };
        let get_string = |field| match get(field) {
            Some(crate::data::Value::String(value)) => value.as_str(),
            _ => "",
        };
        let command = match get("command") {
            Some(crate::data::Value::Vector(words)) => words
                .iter()
                .map(|word| match word {
                    crate::data::Value::String(word)
                        if !word.is_empty()
                            && word.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || b"-_/.?".contains(&byte)
                            }) =>
                    {
                        word.clone()
                    }
                    crate::data::Value::String(word) => format!("'{}'", word.replace('\'', "''")),
                    other => format!("{other:?}"),
                })
                .collect::<Vec<_>>()
                .join(" "),
            _ => get_string("kind").into(),
        };
        let from = get_string("map");
        let source = get_string("source");
        let fallback = get_string("fallback_for");
        return Ok(Some(if fallback.is_empty() {
            format!("{canonical}: {command} ({from}, {source})")
        } else {
            format!("{canonical}: {command} ({fallback} fallback to {from}, {source})")
        }));
    }
}

enum ActionEffect {
    None,
    BrowseEditorActions,
    Submit,
    ReplayNext,
    EditBuffer,
    HelpAtCursor,
    BrowseHelp,
    DescribeKey,
    PrefixHints,
    Interrupted,
    Eof,
    Stash,
    NavigateDirectory(bool),
}

fn apply_editor_action(
    action: EditorAction,
    state: &mut State,
    history: &mut History,
    search: &mut Option<Search>,
    menu: &mut Option<CompletionMenu>,
    delete_pending: &mut bool,
    hooks: &mut impl Hooks,
) -> ActionEffect {
    use EditorAction::*;
    if !matches!(
        action,
        YankPop | BrowseKillRing | BrowseEditorActions | DescribeKey | PrefixHints
    ) {
        state.yank_cycle = None;
    }
    if !matches!(
        action,
        InsertLastWord | BrowseEditorActions | DescribeKey | PrefixHints
    ) {
        history.last_word = None;
    }
    let completion_input = (menu.is_some() && action != Complete)
        .then(|| (state.text.clone(), state.cursor, state.mode));
    match action {
        Submit => return ActionEffect::Submit,
        ReplayNextHistory => return ActionEffect::ReplayNext,
        PushLine => return ActionEffect::Stash,
        PickFile | PickDirectory | PickProvider => {
            let kind = match action {
                PickFile => PickerKind::File,
                PickDirectory => PickerKind::Directory,
                _ => PickerKind::Provider(None),
            };
            if hooks.start_picker(&kind, state.source(), state.cursor(), "") {
                *search = None;
                *menu = Some(CompletionMenu::picker(kind));
            }
            return ActionEffect::None;
        }
        DirectoryBack | DirectoryForward if state.text.is_empty() => {
            return ActionEffect::NavigateDirectory(action == DirectoryBack);
        }
        DirectoryBack | DirectoryForward if state.mode == Mode::ViNormal => {}
        DirectoryBack => state.cursor = state.word_back(),
        EditBuffer => return ActionEffect::EditBuffer,
        HelpAtCursor => return ActionEffect::HelpAtCursor,
        BrowseHelp => return ActionEffect::BrowseHelp,
        DescribeKey => return ActionEffect::DescribeKey,
        PrefixHints => return ActionEffect::PrefixHints,
        InsertLastWord => history.insert_last_word(state, hooks),
        BackwardChar => state.left(),
        ForwardChar => state.right(),
        BackwardWord => state.cursor = state.word_back(),
        ForwardWord => state.cursor = state.word_forward(),
        BeginningOfLine => state.cursor = state.line_start(),
        EndOfLine => state.cursor = state.line_end(),
        BackwardDelete => {
            state.backspace();
        }
        ForwardDelete => state.delete(),
        KillLine => {
            let end = state.line_end();
            state.kill(
                state.cursor..if end == state.cursor {
                    state.next()
                } else {
                    end
                },
            );
        }
        BackwardKillLine => state.kill(state.line_start()..state.cursor),
        KillWord => state.kill(state.cursor..state.word_forward()),
        BackwardKillWord => state.kill(state.word_back()..state.cursor),
        Yank => state.yank(),
        YankPop => state.yank_pop(),
        BrowseKillRing => {
            hooks.cancel_completion();
            *search = None;
            *menu = Some(CompletionMenu::kill_ring(state));
        }
        BrowseEditorActions => return ActionEffect::BrowseEditorActions,
        SetMark => state.mark = state.mark.is_none().then_some(state.cursor),
        QuoteRegion => state.quote_region(),
        DeletePathComponent => {
            let context = hooks.word_context(state.source(), state.cursor());
            state.delete_path_component(context);
        }
        InsertLiteralSpace => state.insert(" "),
        Undo => state.undo(),
        TransposeChars => state.transpose_chars(),
        TransposeArguments => {
            if let Some((left, right)) = hooks.argument_pair(state.source(), state.cursor()) {
                state.transpose(left, right);
            }
        }
        HistoryPrevious | HistoryNext => {
            if let Some(search) = search {
                search.navigate(action == HistoryNext);
            } else {
                history.move_to(state, action == HistoryPrevious, hooks);
            }
        }
        HistorySearch => {
            *menu = None;
            *search = Some(Search::new(hooks.history()));
        }
        HistoryAccept => history.accept_search(search, state),
        Complete => {
            *search = None;
            *menu = None;
            if let Some(completion) = hooks.complete(state.source(), state.cursor()) {
                *menu = offer_completion(state, completion);
            }
        }
        CompletionNext | CompletionPrevious => {
            if let Some(menu) = menu {
                menu.navigate(action == CompletionNext);
            }
        }
        CompletionAccept => {
            if let Some(active) = menu
                && let Some(&index) = active.matches.get(active.selected)
            {
                state.apply_completion(&active.completion, index);
                *menu = None;
            }
        }
        CompletionFilter => {
            if let Some(menu) = menu {
                menu.query.get_or_insert_with(String::new);
            }
        }
        SearchBackwardDelete => {
            if let Some(search) = search
                && let Some((last, _)) = search.query.grapheme_indices(true).next_back()
            {
                search.query.truncate(last);
                search.update_matches();
            }
            if let Some(menu) = menu
                && let Some(query) = &mut menu.query
                && let Some((last, _)) = query.grapheme_indices(true).next_back()
            {
                query.truncate(last);
                menu.update_matches();
            }
        }
        AcceptSuggestion | AcceptSuggestionWord => {
            if state.cursor() == state.source().len()
                && let Some(suffix) = hooks.suggestion(state.source())
            {
                let text = if action == AcceptSuggestionWord {
                    suggestion_word(state.source(), suffix)
                } else {
                    suffix
                };
                state.insert(text);
            }
        }
        ForwardCharOrSuggestion | ForwardWordOrSuggestion | DirectoryForward => {
            let suffix = (state.mode != Mode::ViNormal
                && state.cursor() == state.source().len()
                && !state.source().trim().is_empty()
                && search.is_none()
                && menu.is_none())
            .then(|| hooks.suggestion(state.source()))
            .flatten();
            if action == ForwardCharOrSuggestion {
                if !accept_suggestion(state, &input::Event::Right, suffix) {
                    state.right();
                }
            } else if !accept_suggestion(state, &input::Event::Alt(b'f'), suffix) {
                state.cursor = state.word_forward();
            }
        }
        ViNormal => enter_vi_normal(state),
        ViInsert => state.mode = Mode::ViInsert,
        ViAppend => {
            state.right();
            state.mode = Mode::ViInsert;
        }
        ViInsertAtBeginning => {
            state.cursor = state.line_start();
            state.mode = Mode::ViInsert;
        }
        ViAppendAtEnd => {
            state.cursor = state.line_end();
            state.mode = Mode::ViInsert;
        }
        ViNextWord => state.cursor = state.vi_next_word(),
        ViDeletePrefix => *delete_pending = true,
        ViCancelMotion => *delete_pending = false,
        ViDeleteLine => state.kill(state.cursor..state.line_end()),
        ViDeleteEntireLine => state.kill(state.line_start()..state.line_end()),
        ViKillWord => state.kill(state.cursor..state.vi_next_word()),
        ViYankAfter => {
            state.right();
            state.yank();
        }
        Cancel => {
            if search.take().is_none() && menu.take().is_none() {
                return ActionEffect::Interrupted;
            }
        }
        EofOrDelete if state.text.is_empty() => return ActionEffect::Eof,
        EofOrDelete => state.delete(),
        BrowserNext | BrowserPrevious | BrowserFirst | BrowserLast | BrowserAccept
        | BrowserSearch | Ignore => {}
    }
    if let Some((text, cursor, mode)) = completion_input
        && (state.text != text || state.cursor != cursor || state.mode != mode)
    {
        *menu = None;
    }
    ActionEffect::None
}

fn enter_vi_normal(state: &mut State) {
    if state.mode != Mode::ViNormal && state.cursor > state.line_start() {
        state.left();
    }
    state.mode = Mode::ViNormal;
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
        Event::Escape if state.mode == Mode::ViInsert => enter_vi_normal(state),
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

#[cfg(test)]
#[test]
fn transpose_uses_whole_graphemes() {
    let mut state = State::new(Keymap::Emacs);
    state.insert("a\u{301}b");
    state.transpose_chars();
    assert_eq!(state.source(), "ba\u{301}");
    state.undo();
    assert_eq!(state.source(), "a\u{301}b");
}

#[cfg(test)]
#[test]
fn delete_path_component_preserves_the_directory_and_quotes() {
    let mut state = State::new(Keymap::Emacs);
    for (source, expected) in [
        ("cat src/editor/input.rs", "cat src/editor/"),
        ("cat '/a b/input.rs'", "cat '/a b/'"),
        ("cat /", "cat /"),
    ] {
        state.load(source.into());
        let context = crate::completion::context(
            state.source(),
            state.cursor(),
            crate::core::Dialect::Plan9Port,
        );
        state.delete_path_component(context);
        assert_eq!(state.source(), expected);
    }
}

#[cfg(test)]
#[test]
fn yank_pop_cycles_and_each_replacement_can_be_undone() {
    let mut state = State::new(Keymap::Emacs);
    state.load("older newer".into());
    state.kill(0..6);
    state.kill(0..5);
    state.yank();
    assert_eq!(state.source(), "newer");
    state.yank_pop();
    assert_eq!(state.source(), "older ");
    state.undo();
    assert_eq!(state.source(), "newer");
    state.yank_pop();
    assert_eq!(state.source(), "newer");
}

#[cfg(test)]
#[test]
fn quote_region_doubles_apostrophes_and_is_undoable() {
    let mut state = State::new(Keymap::Emacs);
    state.load("echo Sam's notes".into());
    state.mark = Some(state.cursor());
    state.cursor = 5;
    state.quote_region();
    assert_eq!(state.source(), "echo 'Sam''s notes'");
    assert!(state.selection().is_none());
    state.undo();
    assert_eq!(state.source(), "echo Sam's notes");
    assert_eq!(state.selection(), Some(5..16));
}
