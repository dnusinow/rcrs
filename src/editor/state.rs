use super::{Completion, EditingHooks, Keymap, Mode};
use crate::data::Value;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone)]
struct Snapshot {
    text: String,
    cursor: usize,
    mark: Option<usize>,
}

pub(super) struct YankCycle {
    pub(super) range: Range<usize>,
    pub(super) index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspection {
    pub value: Value,
    pub source_revision: u64,
    pub command_prefix: String,
    pub stage_index: usize,
    pub cwd: Value,
    pub captured_at: String,
}

impl Inspection {
    pub fn to_value(&self) -> Value {
        Value::Dict(vec![
            ("value".into(), self.value.clone()),
            (
                "source_revision".into(),
                Value::Number(self.source_revision.to_string()),
            ),
            (
                "command_prefix".into(),
                Value::String(self.command_prefix.clone()),
            ),
            (
                "stage_index".into(),
                Value::Number(self.stage_index.to_string()),
            ),
            ("cwd".into(), self.cwd.clone()),
            (
                "captured_at".into(),
                Value::String(self.captured_at.clone()),
            ),
        ])
    }
}

pub struct State {
    pub(super) text: String,
    pub(super) cursor: usize,
    pub(super) mode: Mode,
    revision: u64,
    undo: Vec<Snapshot>,
    pub(super) mark: Option<usize>,
    pub(super) kill_ring: VecDeque<String>,
    pub(super) yank_cycle: Option<YankCycle>,
    pub(super) pending_syntax: Option<String>,
    meta: BTreeMap<String, Value>,
    inspection: Option<Inspection>,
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
            revision: 0,
            undo: Vec::new(),
            mark: None,
            kill_ring: VecDeque::new(),
            yank_cycle: None,
            pending_syntax: None,
            meta: BTreeMap::new(),
            inspection: None,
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

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn meta(&self, key: &str) -> Option<&Value> {
        self.meta.get(key)
    }

    pub fn set_meta(&mut self, key: String, value: Value) {
        self.meta.insert(key, value);
    }

    pub fn clear_meta(&mut self, key: &str) -> bool {
        self.meta.remove(key).is_some()
    }

    pub fn meta_entries(&self) -> &BTreeMap<String, Value> {
        &self.meta
    }

    pub fn inspection(&self) -> Option<&Inspection> {
        self.inspection.as_ref()
    }

    pub fn set_inspection(&mut self, inspection: Inspection) {
        self.inspection = Some(inspection);
    }

    pub fn clear_inspection(&mut self) {
        self.inspection = None;
    }

    /// Replace the entire draft as one undoable edit iff `self.revision == expected`.
    /// Never triggers submission. Returns `Err(current_revision)` on mismatch.
    pub fn replace_if_revision(&mut self, expected: u64, value: &str) -> Result<(), u64> {
        if self.revision != expected {
            return Err(self.revision);
        }
        if self.text != value {
            self.replace(0..self.text.len(), value);
        }
        Ok(())
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            mark: self.mark,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        if self.text != snapshot.text {
            self.revision = self.revision.wrapping_add(1);
        }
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

    pub(super) fn undo(&mut self) {
        self.yank_cycle = None;
        if let Some(snapshot) = self.undo.pop() {
            self.restore(snapshot);
        }
    }

    pub(super) fn format_draft(&mut self, hooks: &impl EditingHooks) {
        let Some(formatted) = hooks.format_draft(self.source()) else {
            return;
        };
        if formatted.edits.is_empty() {
            return;
        }
        let cursor = formatted.map_offset(self.cursor);
        let mark = self.mark.map(|mark| formatted.map_offset(mark));
        let Ok(text) = String::from_utf8(formatted.bytes) else {
            return;
        };
        self.record();
        if self.text != text {
            self.revision = self.revision.wrapping_add(1);
        }
        self.text = text;
        self.cursor = cursor;
        self.mark = mark;
    }

    fn previous(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .take_while(|&index| index < self.cursor)
            .last()
            .unwrap_or(0)
    }

    pub(super) fn next(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|&index| index > self.cursor)
            .unwrap_or(self.text.len())
    }

    pub(super) fn left(&mut self) {
        self.cursor = self.previous();
    }

    pub(super) fn right(&mut self) {
        self.cursor = self.next();
    }

    pub(super) fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    pub(super) fn line_end(&self) -> usize {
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

    pub(super) fn transpose_chars(&mut self) {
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

    pub(super) fn transpose(&mut self, left: Range<usize>, right: Range<usize>) {
        let value = format!(
            "{}{}{}",
            &self.text[right.clone()],
            &self.text[left.end..right.start],
            &self.text[left.clone()]
        );
        self.replace(left.start..right.end, &value);
    }

    pub(super) fn word_back(&self) -> usize {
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

    pub(super) fn word_forward(&self) -> usize {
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

    pub(super) fn vi_next_word(&self) -> usize {
        self.text[self.word_forward()..]
            .grapheme_indices(true)
            .find(|(_, grapheme)| is_word(grapheme))
            .map_or(self.text.len(), |(offset, _)| self.word_forward() + offset)
    }

    pub(super) fn replace(&mut self, range: Range<usize>, value: &str) {
        self.yank_cycle = None;
        self.record();
        self.mark = None;
        self.cursor = range.start + value.len();
        self.text.replace_range(range, value);
        self.revision = self.revision.wrapping_add(1);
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

    pub(super) fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.replace(self.cursor..self.next(), "");
        }
    }

    pub(super) fn kill(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            const MAX_KILLS: usize = 16;
            self.kill_ring
                .push_front(self.text[range.clone()].to_owned());
            self.kill_ring.truncate(MAX_KILLS);
            self.replace(range, "");
        }
    }

    pub(super) fn delete_path_component(&mut self, context: Option<crate::core::cursor::Context>) {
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

    pub fn selection(&self) -> Option<Range<usize>> {
        let mark = self.mark.filter(|&mark| mark != self.cursor)?;
        Some(mark.min(self.cursor)..mark.max(self.cursor))
    }

    pub(super) fn quote_region(&mut self) {
        if let Some(range) = self.selection() {
            let content = format!("'{}'", self.text[range.clone()].replace('\'', "''"));
            self.replace(range, &content);
        }
    }

    pub(super) fn yank(&mut self) {
        let cursor = self.cursor;
        self.yank_from_ring(cursor..cursor, 0);
    }

    pub(super) fn yank_pop(&mut self) {
        if self.kill_ring.len() > 1
            && let Some(cycle) = self.yank_cycle.take()
        {
            let index = (cycle.index + 1) % self.kill_ring.len();
            self.yank_from_ring(cycle.range, index);
        }
    }

    pub(super) fn yank_from_ring(&mut self, range: Range<usize>, index: usize) {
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

    pub(super) fn replace_completion(&mut self, range: Range<usize>, value: &str) {
        if range.end >= range.start
            && self.text.is_char_boundary(range.start)
            && self.text.is_char_boundary(range.end)
        {
            self.replace(range, value);
        }
    }

    pub(super) fn load(&mut self, text: String) {
        self.mark = None;
        self.cursor = text.len();
        if self.text != text {
            self.revision = self.revision.wrapping_add(1);
        }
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
pub(super) struct History {
    entries: Vec<String>,
    position: Option<usize>,
    draft: Option<Snapshot>,
    prefix_len: usize,
    pub(super) last_word: Option<HistoryWord>,
}

pub(super) struct HistoryWord {
    remaining: std::vec::IntoIter<String>,
    range: Range<usize>,
}

impl History {
    pub(super) fn insert_last_word(&mut self, state: &mut State, hooks: &mut impl EditingHooks) {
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

    pub(super) fn move_to(
        &mut self,
        state: &mut State,
        older: bool,
        hooks: &mut impl EditingHooks,
    ) {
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

    pub(super) fn accept_search(&mut self, search: &mut Option<Search>, state: &mut State) {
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

    pub(super) fn next_replay(&mut self) -> Option<String> {
        let next = self.position? + 1;
        let source = self.entries.get(next)?.clone();
        self.position = Some(next);
        self.prefix_len = 0;
        Some(source)
    }
}

pub(super) struct Search {
    pub(super) entries: Vec<String>,
    unique: Vec<usize>,
    pub(super) query: String,
    pub(super) matches: Vec<usize>,
    pub(super) selected: usize,
}

impl Search {
    pub(super) fn new(entries: Vec<String>) -> Self {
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

    pub(super) fn update_matches(&mut self) {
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

    pub(super) fn navigate(&mut self, older: bool) {
        let count = self.matches.len();
        if count != 0 {
            self.selected = if older {
                (self.selected + 1) % count
            } else {
                (self.selected + count - 1) % count
            };
        }
    }

    pub(super) fn selected_index(&self) -> Option<usize> {
        self.matches.get(self.selected).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DraftHooks;

    impl EditingHooks for DraftHooks {
        fn check(&mut self, _source: &str) -> super::super::Validation {
            panic!("formatting must not submit the draft");
        }
    }

    #[test]
    fn format_draft_maps_a_backwards_unicode_selection_and_undo_restores_it() {
        let source = "fn sample {\necho   雪x\n}";
        let expected = "fn sample {\n    echo 雪x\n}\n";
        let mut state = State::new(Keymap::Vi);
        state.mode = Mode::ViNormal;
        state.load(source.into());
        state.cursor = source.find("echo").unwrap();
        state.mark = Some(source.find("x").unwrap());

        state.format_draft(&DraftHooks);
        assert_eq!(state.source(), expected);
        assert_eq!(state.cursor(), expected.find("echo").unwrap());
        assert_eq!(state.mark, expected.find("x"));
        assert_eq!(state.mode(), Mode::ViNormal);
        assert_eq!(state.undo.len(), 1);

        state.undo();
        assert_eq!(state.source(), source);
        assert_eq!(state.cursor(), source.find("echo").unwrap());
        assert_eq!(state.mark, source.find("x"));
        assert_eq!(state.mode(), Mode::ViNormal);
        assert!(state.undo.is_empty());
    }

    #[test]
    fn format_draft_skips_undo_for_clean_and_incomplete_source() {
        let mut state = State::new(Keymap::Emacs);
        for source in ["echo 雪\n", "fn sample {\n  echo 雪"] {
            state.load(source.into());
            state.format_draft(&DraftHooks);
            assert_eq!(state.source(), source);
            assert_eq!(state.cursor(), source.len());
            assert!(state.undo.is_empty());
        }
    }

    #[test]
    fn transpose_uses_whole_graphemes() {
        let mut state = State::new(Keymap::Emacs);
        state.insert("a\u{301}b");
        state.transpose_chars();
        assert_eq!(state.source(), "ba\u{301}");
        state.undo();
        assert_eq!(state.source(), "a\u{301}b");
    }

    #[test]
    fn delete_path_component_preserves_the_directory_and_quotes() {
        let mut state = State::new(Keymap::Emacs);
        for (source, expected) in [
            ("cat src/editor/input.rs", "cat src/editor/"),
            ("cat '/a b/input.rs'", "cat '/a b/'"),
            ("cat /", "cat /"),
        ] {
            state.load(source.into());
            let context = crate::core::cursor::context(
                state.source(),
                state.cursor(),
                crate::core::Dialect::Plan9Port,
            );
            state.delete_path_component(context);
            assert_eq!(state.source(), expected);
        }
    }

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

    #[test]
    fn search_deduplicates_newest_first_and_filters_multi_word_queries() {
        let mut search = Search::new(vec![
            "echo a".into(),
            "git status".into(),
            "echo a".into(),
            "git log --oneline".into(),
        ]);
        // Newest-first deduplicated indices: 3 ("git log --oneline"), 2 ("echo a"), 1 ("git status").
        assert_eq!(search.matches, vec![3, 2, 1]);
        assert_eq!(search.selected_index(), Some(3));

        search.navigate(true);
        assert_eq!(search.selected_index(), Some(2));
        search.navigate(false);
        assert_eq!(search.selected_index(), Some(3));
        search.navigate(false);
        assert_eq!(search.selected_index(), Some(1));

        search.query = "git log".into();
        search.update_matches();
        assert_eq!(search.matches, vec![3]);
        assert_eq!(search.selected_index(), Some(3));
    }

    #[test]
    fn history_navigation_and_last_word_accept_minimal_editing_hooks_only() {
        struct OnlyEditingHooks(Vec<String>);

        impl EditingHooks for OnlyEditingHooks {
            fn check(&mut self, _source: &str) -> crate::editor::Validation {
                crate::editor::Validation::Complete
            }

            fn history(&mut self) -> Vec<String> {
                self.0.clone()
            }
        }

        let mut hooks = OnlyEditingHooks(vec!["echo first".into(), "printf second".into()]);
        let mut state = State::new(Keymap::Emacs);
        let mut history = History::default();

        history.move_to(&mut state, true, &mut hooks);
        assert_eq!(state.source(), "printf second");
        history.move_to(&mut state, true, &mut hooks);
        assert_eq!(state.source(), "echo first");
        history.move_to(&mut state, false, &mut hooks);
        assert_eq!(state.source(), "printf second");

        let mut word_state = State::new(Keymap::Emacs);
        let mut word_history = History::default();
        word_history.insert_last_word(&mut word_state, &mut hooks);
        assert_eq!(word_state.source(), "second");
        word_history.insert_last_word(&mut word_state, &mut hooks);
        assert_eq!(word_state.source(), "first");
    }

    #[test]
    fn replace_if_revision_is_guarded_undoable_and_preserves_meta() {
        let mut state = State::new(Keymap::Emacs);
        assert_eq!(state.revision(), 0);
        state.set_meta("session".into(), Value::String("sess-1".into()));
        state.insert("echo a");
        let rev = state.revision();
        assert_eq!(rev, 1);

        // Stale revision fails without changing text or revision.
        assert_eq!(state.replace_if_revision(0, "echo stale"), Err(1));
        assert_eq!(state.source(), "echo a");
        assert_eq!(state.revision(), 1);

        // Matching revision replaces in one undoable edit (even with trailing newline).
        assert_eq!(state.replace_if_revision(rev, "echo b\n"), Ok(()));
        assert_eq!(state.source(), "echo b\n");
        assert_eq!(state.revision(), 2);
        assert_eq!(state.meta("session"), Some(&Value::String("sess-1".into())));

        // One undo reverts cleanly and advances revision.
        state.undo();
        assert_eq!(state.source(), "echo a");
        assert_eq!(state.revision(), 3);
        assert!(state.clear_meta("session"));
        assert!(state.meta("session").is_none());
    }
}
