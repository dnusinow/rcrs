use super::ResolvedMenu;
use super::bindings::{key_sequence, parse_keys};
use super::input::{Event, Terminal};
use super::menu::{MenuSpan, menu_rows};
use super::render::{Display, Frame, RESET, visible};
use crate::data::Value;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

static NEXT_INTERACTIVE_SESSION: AtomicU64 = AtomicU64::new(10_000);

#[derive(Clone, Debug)]
pub struct RecordPickerConfig {
    pub title: Option<String>,
    pub context: String,
    pub single: bool,
    pub label_key: String,
    pub group_key: String,
    pub detail_key: String,
    pub expect_keys: Vec<String>,
    pub initial_query: String,
    pub initial_index: Option<usize>,
}

impl Default for RecordPickerConfig {
    fn default() -> Self {
        Self {
            title: None,
            context: "picker.records".into(),
            single: false,
            label_key: "label".into(),
            group_key: "group".into(),
            detail_key: "detail".into(),
            expect_keys: Vec::new(),
            initial_query: String::new(),
            initial_index: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordPickResult {
    pub key: String,
    pub indices: Vec<usize>,
    pub items: Vec<Value>,
    pub query: String,
    pub cursor: Option<usize>,
}

pub trait RecordPickerHooks {
    fn menu_frontend(&self, _context: &str) -> ResolvedMenu {
        ResolvedMenu::default()
    }
    fn open_menu(&mut self, _session_id: u64, _frontend: &ResolvedMenu) {}
    fn close_menu(&mut self) {}
    fn menu_cwd(&self) -> Value {
        Value::Null
    }
    fn menu_callback(
        &mut self,
        _session_id: u64,
        _name: &str,
        _snapshot: Value,
    ) -> Option<Result<Value, String>> {
        None
    }
    fn cancel_menu_callback(&mut self) {}
    fn has_preview_hook(&self) -> bool {
        false
    }
    fn preview_item(&mut self, _index: usize, _item: &Value) -> Option<String> {
        None
    }
    fn style(&self, _role: &str) -> Option<String> {
        None
    }
}

struct PickerRow {
    label: String,
    group: String,
    detail: Option<String>,
}

enum PickerStep {
    Stay,
    Done(RecordPickResult),
    Cancel,
    Suspend,
}

struct RecordPicker {
    session_id: u64,
    items: Vec<Value>,
    rows: Vec<PickerRow>,
    config: RecordPickerConfig,
    expect_map: Vec<(Event, String)>,
    matches: Vec<usize>,
    selected: usize,
    marked: Vec<usize>,
    query: String,
    show_preview: bool,
    preview_cache: HashMap<usize, String>,
    frontend: ResolvedMenu,
    matched_snapshot: Option<Value>,
    annotations: Option<(Value, HashMap<usize, String>)>,
}

impl RecordPicker {
    fn new(
        items: Vec<Value>,
        config: RecordPickerConfig,
        has_preview_hook: bool,
        frontend: ResolvedMenu,
    ) -> Result<Self, String> {
        let mut expect_map = Vec::with_capacity(config.expect_keys.len());
        for raw in &config.expect_keys {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let seq = parse_keys(OsStr::new(trimmed))
                .map_err(|err| format!("invalid key {trimmed:?}: {err}"))?;
            if seq.len() != 1 {
                return Err(format!("expected a single key binding, got {trimmed:?}"));
            }
            expect_map.push((seq.into_iter().next().unwrap(), trimmed.to_owned()));
        }

        let mut has_detail = false;
        let rows: Vec<PickerRow> = items
            .iter()
            .map(|item| {
                let label = extract_field_string(item, &config.label_key)
                    .unwrap_or_else(|| summarize_value(item));
                let group = extract_field_string(item, &config.group_key).unwrap_or_default();
                let detail = extract_field_string(item, &config.detail_key);
                if detail.as_deref().is_some_and(|d| !d.is_empty()) {
                    has_detail = true;
                }
                PickerRow {
                    label,
                    group,
                    detail,
                }
            })
            .collect();

        let initial_query = sanitize_single_line(&config.initial_query);
        let initial_index = config.initial_index;
        let mut picker = Self {
            session_id: NEXT_INTERACTIVE_SESSION.fetch_add(1, Ordering::Relaxed),
            items,
            rows,
            config,
            expect_map,
            matches: Vec::new(),
            selected: 0,
            marked: Vec::new(),
            query: initial_query,
            show_preview: has_detail || has_preview_hook,
            preview_cache: HashMap::new(),
            frontend,
            matched_snapshot: None,
            annotations: None,
        };
        picker.update_matches();
        if let Some(target) = initial_index
            && let Some(pos) = picker.matches.iter().position(|&idx| idx == target)
        {
            picker.selected = pos;
        }
        Ok(picker)
    }

    fn highlighted_index(&self) -> Option<usize> {
        self.matches.get(self.selected).copied()
    }

    fn navigate(&mut self, forward: bool) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % count
        } else {
            (self.selected + count - 1) % count
        };
    }

    fn toggle_mark(&mut self) {
        if self.config.single {
            return;
        }
        let Some(index) = self.highlighted_index() else {
            return;
        };
        if let Some(pos) = self.marked.iter().position(|&item| item == index) {
            self.marked.remove(pos);
        } else {
            self.marked.push(index);
        }
    }

    fn update_matches(&mut self) {
        let previous = self.highlighted_index();
        self.matched_snapshot = None;
        self.annotations = None;
        let query = self.query.to_lowercase();
        let terms: Vec<&str> = query.split_whitespace().collect();
        self.matches.clear();
        for (index, row) in self.rows.iter().enumerate() {
            if terms.is_empty() {
                self.matches.push(index);
                continue;
            }
            let haystack = format!(
                "{} {} {}",
                row.label.to_lowercase(),
                row.group.to_lowercase(),
                row.detail.as_deref().unwrap_or_default().to_lowercase()
            );
            if terms.iter().all(|term| haystack.contains(term)) {
                self.matches.push(index);
            }
        }
        self.selected = previous
            .and_then(|idx| self.matches.iter().position(|&item| item == idx))
            .unwrap_or(0);
    }

    fn result_for_key(&self, key: String) -> Option<RecordPickResult> {
        let indices = if !self.marked.is_empty() {
            self.marked.clone()
        } else {
            vec![self.highlighted_index()?]
        };
        let items = indices
            .iter()
            .map(|&index| self.items[index].clone())
            .collect();
        Some(RecordPickResult {
            key,
            indices,
            items,
            query: self.query.clone(),
            cursor: self.highlighted_index(),
        })
    }

    fn match_expected_key(&self, event: &Event) -> Option<&str> {
        for (expected, name) in &self.expect_map {
            if expected == event {
                return Some(name.as_str());
            }
        }
        None
    }

    fn handle_event(&mut self, event: Event) -> PickerStep {
        if let Some(name) = self.match_expected_key(&event).map(str::to_owned) {
            return match self.result_for_key(name) {
                Some(result) => PickerStep::Done(result),
                None => PickerStep::Stay,
            };
        }
        match event {
            Event::Escape | Event::Ctrl(b'g') | Event::Interrupt | Event::End => PickerStep::Cancel,
            Event::Ctrl(b'z') => PickerStep::Suspend,
            Event::Up | Event::Ctrl(b'p') => {
                self.navigate(false);
                PickerStep::Stay
            }
            Event::Down | Event::Ctrl(b'n') => {
                self.navigate(true);
                PickerStep::Stay
            }
            Event::Home => {
                self.selected = 0;
                PickerStep::Stay
            }
            Event::LineEnd => {
                self.selected = self.matches.len().saturating_sub(1);
                PickerStep::Stay
            }
            Event::Alt(b'p') => {
                self.show_preview = !self.show_preview;
                PickerStep::Stay
            }
            Event::Tab => {
                if !self.config.single {
                    self.toggle_mark();
                }
                self.navigate(true);
                PickerStep::Stay
            }
            Event::BackTab => {
                if !self.config.single {
                    self.toggle_mark();
                }
                self.navigate(false);
                PickerStep::Stay
            }
            Event::Enter => match self.result_for_key(String::new()) {
                Some(result) => PickerStep::Done(result),
                None => PickerStep::Stay,
            },
            Event::Ctrl(b'u') => {
                self.query.clear();
                self.update_matches();
                PickerStep::Stay
            }
            Event::Backspace => {
                if let Some((start, _)) = self.query.grapheme_indices(true).next_back() {
                    self.query.truncate(start);
                    self.update_matches();
                }
                PickerStep::Stay
            }
            Event::Text(text) | Event::Paste(text) => {
                self.query.push_str(&sanitize_single_line(&text));
                self.update_matches();
                PickerStep::Stay
            }
            _ => PickerStep::Stay,
        }
    }

    fn snapshot(&self, cwd: Value, viewport: (usize, usize)) -> Value {
        let string = |text: &str| Value::String(text.into());
        let id = |index: usize| format!("c{index}");
        let ids = |indices: &[usize]| {
            Value::Vector(indices.iter().map(|&idx| Value::String(id(idx))).collect())
        };
        let rows = viewport.1.saturating_sub(4).clamp(1, 12);
        let start = self.selected.saturating_sub(rows.saturating_sub(1));
        let visible_ids: Vec<usize> = self
            .matches
            .iter()
            .skip(start)
            .take(rows)
            .copied()
            .collect();
        let items = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let mut fields = vec![
                    ("label".into(), string(&visible(&row.label))),
                    (
                        "description".into(),
                        string(&visible(row.detail.as_deref().unwrap_or_default())),
                    ),
                    ("group".into(), string(&visible(&row.group))),
                ];
                if let Some(annotation) = self.annotation(index) {
                    fields.push(("annotation".into(), string(annotation)));
                }
                (id(index), Value::Dict(fields))
            })
            .collect();
        Value::Dict(vec![
            ("context".into(), string(&self.config.context)),
            ("cwd".into(), cwd),
            ("buffer".into(), string("")),
            ("cursor".into(), Value::Number("0".into())),
            ("query".into(), string(&self.query)),
            ("filtering".into(), Value::Bool(true)),
            ("loading".into(), Value::Bool(false)),
            ("multiple".into(), Value::Bool(!self.config.single)),
            ("preview".into(), Value::Bool(false)),
            ("items".into(), Value::Dict(items)),
            (
                "ids".into(),
                ids(&(0..self.items.len()).collect::<Vec<_>>()),
            ),
            ("matches".into(), ids(&self.matches)),
            (
                "selected".into(),
                string(&self.highlighted_index().map(id).unwrap_or_default()),
            ),
            ("marked".into(), ids(&self.marked)),
            ("visible".into(), ids(&visible_ids)),
            ("columns".into(), Value::Number(viewport.0.to_string())),
            ("rows".into(), Value::Number(rows.to_string())),
            ("state".into(), Value::Dict(Vec::new())),
            (
                "event".into(),
                Value::Dict(vec![("kind".into(), string("render"))]),
            ),
        ])
    }

    fn annotation(&self, index: usize) -> Option<&str> {
        self.annotations
            .as_ref()
            .and_then(|(_, map)| map.get(&index))
            .map(String::as_str)
    }

    fn apply_matches(&mut self, value: &Value) -> Result<(), String> {
        let Value::Vector(ids) = value else {
            return Err("matcher must return a list of candidate IDs".into());
        };
        let previous = self.highlighted_index();
        let mut seen = vec![false; self.items.len()];
        let mut next = Vec::with_capacity(ids.len());
        for entry in ids {
            let Value::String(id) = entry else {
                return Err("expected a candidate ID".into());
            };
            let idx = id
                .strip_prefix('c')
                .and_then(|num| num.parse::<usize>().ok())
                .filter(|&idx| idx < self.items.len())
                .ok_or_else(|| format!("unknown candidate ID {id}"))?;
            if seen[idx] {
                return Err(format!("repeated candidate ID {id}"));
            }
            seen[idx] = true;
            next.push(idx);
        }
        self.matches = next;
        self.selected = previous
            .and_then(|idx| self.matches.iter().position(|&item| item == idx))
            .unwrap_or(0);
        Ok(())
    }

    fn drive_menu_hooks(
        &mut self,
        hooks: &mut impl RecordPickerHooks,
        viewport: (usize, usize),
    ) -> Option<Vec<Vec<MenuSpan>>> {
        let def = self.frontend.definition.clone();
        if def.matcher.is_none() && def.annotate.is_none() && def.render.is_none() {
            return None;
        }
        let mut snapshot = self.snapshot(hooks.menu_cwd(), viewport);
        if let Some(matcher) = &def.matcher {
            let input = matcher_snapshot(&snapshot, false);
            if self.matched_snapshot.as_ref() != Some(&input) {
                let result = hooks.menu_callback(self.session_id, matcher, input.clone())?;
                if let Ok(value) = result
                    && self.apply_matches(&value).is_ok()
                {
                    self.matched_snapshot = Some(input);
                    snapshot = self.snapshot(hooks.menu_cwd(), viewport);
                } else {
                    self.frontend = ResolvedMenu::default();
                    return None;
                }
            }
        }
        if let Some(annotator) = &def.annotate {
            let input = matcher_snapshot(&snapshot, true);
            if self.annotations.as_ref().map(|(s, _)| s) != Some(&input) {
                let result = hooks.menu_callback(self.session_id, annotator, input.clone())?;
                if let Ok(Value::Dict(entries)) = result {
                    let mut map = HashMap::new();
                    for (id, value) in entries {
                        if let Some(idx) = id
                            .strip_prefix('c')
                            .and_then(|num| num.parse::<usize>().ok())
                            .filter(|&idx| idx < self.items.len())
                            && let Value::String(text) = value
                        {
                            map.insert(idx, visible(&text));
                        }
                    }
                    self.annotations = Some((input, map));
                    snapshot = self.snapshot(hooks.menu_cwd(), viewport);
                } else {
                    self.frontend = ResolvedMenu::default();
                    return None;
                }
            }
        }
        if let Some(renderer) = &def.render {
            let result = hooks.menu_callback(self.session_id, renderer, snapshot)?;
            return match result.and_then(|value| menu_rows(&value)) {
                Ok(rows) => Some(rows),
                Err(_) => {
                    self.frontend = ResolvedMenu::default();
                    None
                }
            };
        }
        None
    }

    fn preview_text(&mut self, hooks: &mut impl RecordPickerHooks) -> Option<String> {
        if !self.show_preview {
            return None;
        }
        let index = self.highlighted_index()?;
        if let Some(cached) = self.preview_cache.get(&index) {
            return Some(cached.clone());
        }
        if hooks.has_preview_hook()
            && let Some(text) = hooks.preview_item(index, &self.items[index])
        {
            self.preview_cache.insert(index, text.clone());
            return Some(text);
        }
        self.rows[index].detail.clone()
    }

    fn render_frame(
        &self,
        custom_rows: Option<&[Vec<MenuSpan>]>,
        preview_text: Option<&str>,
        viewport: (usize, usize),
        hooks: &impl RecordPickerHooks,
    ) -> Frame {
        let (cols, height) = (viewport.0.max(12), viewport.1.max(3));
        let mut lines = Vec::new();

        // Header line
        let title = self
            .config
            .title
            .as_deref()
            .unwrap_or(if self.config.single {
                "Select item"
            } else {
                "Select items"
            });
        let marked_note = if self.marked.is_empty() {
            String::new()
        } else {
            format!(" · {} marked", self.marked.len())
        };
        lines.push(format!(
            "{} ({}/{}{})",
            visible(title),
            self.matches.len(),
            self.items.len(),
            marked_note
        ));

        // Query prompt line
        let query_line = format!("> {}", visible(&self.query));
        let cursor_col = query_line.width().min(cols.saturating_sub(1));
        lines.push(query_line);

        // Footer hint line
        let mut hints = vec!["↑/↓ move".to_owned()];
        if !self.config.single {
            hints.push("Tab mark".to_owned());
        }
        hints.push("Enter accept".to_owned());
        for (_, raw_key) in &self.expect_map {
            hints.push(format!("{raw_key} action"));
        }
        if self.show_preview || preview_text.is_some() {
            hints.push("Alt-P preview".to_owned());
        }
        hints.push("Esc cancel".to_owned());
        let footer = hints.join("  ·  ");

        let body_budget = height.saturating_sub(3); // header + query + footer
        let preview_lines: Vec<String> = preview_text
            .filter(|text| !text.is_empty() && body_budget >= 4)
            .map(|text| {
                let max_preview = (body_budget / 2).clamp(2, 8);
                wrap_sanitized_lines(text, cols, max_preview)
            })
            .unwrap_or_default();
        let preview_reserve = if preview_lines.is_empty() {
            0
        } else {
            preview_lines.len() + 1
        };
        let list_rows = body_budget.saturating_sub(preview_reserve).max(1);

        let mut selected_frame_row = None;
        if let Some(custom) = custom_rows {
            for row in custom.iter().take(list_rows) {
                let mut rendered = String::new();
                for span in row {
                    if let Some(role) = &span.role
                        && let Some(style) = hooks.style(role)
                    {
                        rendered.push_str(&style);
                        rendered.push_str(&span.text);
                        rendered.push_str(RESET);
                    } else {
                        rendered.push_str(&span.text);
                    }
                }
                lines.push(rendered);
            }
        } else if self.matches.is_empty() {
            lines.push("  (no matches)".into());
        } else {
            let start = self.selected.saturating_sub(list_rows.saturating_sub(1));
            for (offset, &item_index) in self.matches.iter().skip(start).take(list_rows).enumerate()
            {
                let row_pos = start + offset;
                let is_selected = row_pos == self.selected;
                if is_selected {
                    selected_frame_row = Some(lines.len());
                }
                let pointer = if is_selected { ">" } else { " " };
                let mark = if self.config.single {
                    ""
                } else if self.marked.contains(&item_index) {
                    "[*] "
                } else {
                    "[ ] "
                };
                let row = &self.rows[item_index];
                let group = if row.group.is_empty() {
                    String::new()
                } else {
                    format!("[{}] ", visible(&row.group))
                };
                let note = self
                    .annotation(item_index)
                    .map(|text| format!("  {text}"))
                    .unwrap_or_default();
                lines.push(format!(
                    "{pointer} {mark}{group}{}{note}",
                    visible(&row.label)
                ));
            }
        }

        if !preview_lines.is_empty() {
            let sep_len = cols.min(48);
            lines.push("─".repeat(sep_len));
            lines.extend(preview_lines);
        }

        lines.push(footer);
        let mut frame = Frame::browser_rows(lines, (1, cursor_col), viewport);
        if custom_rows.is_none()
            && let Some(row_idx) = selected_frame_row
            && let Some(style) = hooks.style("completion_selected")
        {
            frame.style_browser_row(row_idx, &style);
        }
        frame
    }
}

pub fn pick_records(
    items: Vec<Value>,
    config: RecordPickerConfig,
    hooks: &mut impl RecordPickerHooks,
) -> io::Result<Option<RecordPickResult>> {
    if items.is_empty() {
        return Ok(None);
    }
    let frontend = hooks.menu_frontend(&config.context);
    let has_preview = hooks.has_preview_hook();
    let mut picker = RecordPicker::new(items, config, has_preview, frontend.clone())
        .map_err(io::Error::other)?;
    let terminal = Terminal::open_interactive()?;
    let mut output = terminal.output();
    let mut display = Display::default();
    hooks.open_menu(picker.session_id, &frontend);

    let outcome = (|| -> io::Result<Option<RecordPickResult>> {
        loop {
            let viewport = terminal.viewport();
            let custom_rows = picker.drive_menu_hooks(hooks, viewport);
            let preview_text = picker.preview_text(hooks);
            let frame = picker.render_frame(
                custom_rows.as_deref(),
                preview_text.as_deref(),
                viewport,
                hooks,
            );
            display.draw(&mut output, frame)?;
            let event = terminal.read_event()?;
            if matches!(event, Event::Tick) {
                continue;
            }
            match picker.handle_event(event) {
                PickerStep::Stay => {}
                PickerStep::Done(result) => return Ok(Some(result)),
                PickerStep::Cancel => return Ok(None),
                PickerStep::Suspend => {
                    display.erase(&mut output)?;
                    terminal.suspend(&mut output)?;
                }
            }
        }
    })();

    hooks.cancel_menu_callback();
    hooks.close_menu();
    let cleanup = display.erase(&mut output).and_then(|()| output.flush());
    let selected = outcome?;
    cleanup?;
    Ok(selected)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardField {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CardItem {
    pub header: Option<String>,
    pub title: Option<String>,
    pub body: String,
    pub fields: Vec<CardField>,
    pub detail: Option<String>,
    pub original: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StepKeyKind {
    Record,
    Note,
    ToggleDetail,
    Call(Value),
    Yield,
    Quit,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepKeySpec {
    pub key: String,
    pub label: String,
    pub kind: StepKeyKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepRecord {
    pub index: usize,
    pub key: String,
    pub note: String,
    pub card: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepOutcome {
    pub completed: bool,
    pub action: Option<String>,
    pub index: Option<usize>,
    pub results: Vec<StepRecord>,
}

pub trait CardStepperHooks {
    fn call_action(
        &mut self,
        _callable: &Value,
        _card: &Value,
        _index: usize,
    ) -> Result<(), String> {
        Err("action callbacks are unavailable".into())
    }
    fn style(&self, _role: &str) -> Option<String> {
        None
    }
}

enum StepTransition {
    Stay,
    Call {
        callable: Value,
        card: Value,
        index: usize,
    },
    Finish(StepOutcome),
    Cancel,
    Suspend,
}

struct CardStepper {
    cards: Vec<CardItem>,
    keys: Vec<(Event, StepKeySpec)>,
    title: Option<String>,
    current: usize,
    expanded: bool,
    note: String,
    editing_note: Option<String>,
    notice: Option<String>,
    results: Vec<StepRecord>,
}

impl CardStepper {
    fn new(
        cards: Vec<CardItem>,
        specs: Vec<StepKeySpec>,
        title: Option<String>,
        start_index: usize,
    ) -> Result<Self, String> {
        if cards.is_empty() {
            return Err("menu step requires at least one card".into());
        }
        if specs.is_empty() {
            return Err("menu step requires at least one key binding".into());
        }
        let mut keys = Vec::with_capacity(specs.len());
        for spec in specs {
            let trimmed = spec.key.trim();
            if trimmed.is_empty() {
                return Err("menu step key cannot be empty".into());
            }
            let event = parse_step_key(trimmed)?;
            keys.push((event, spec));
        }
        Ok(Self {
            current: start_index.min(cards.len().saturating_sub(1)),
            cards,
            keys,
            title,
            expanded: false,
            note: String::new(),
            editing_note: None,
            notice: None,
            results: Vec::new(),
        })
    }

    fn lookup_key(&self, event: &Event) -> Option<&StepKeySpec> {
        if let Some((_, spec)) = self.keys.iter().find(|(bound, _)| bound == event) {
            return Some(spec);
        }
        if let Event::Text(text) = event
            && text.len() == 1
        {
            let byte = text.as_bytes()[0];
            if byte.is_ascii_uppercase() {
                let lower = Event::Text((byte.to_ascii_lowercase() as char).to_string());
                if let Some((_, spec)) = self.keys.iter().find(|(bound, _)| *bound == lower) {
                    return Some(spec);
                }
            }
        }
        None
    }

    fn set_notice(&mut self, message: String) {
        self.notice = Some(message);
    }

    fn handle_event(&mut self, event: Event) -> StepTransition {
        if let Some(buffer) = &mut self.editing_note {
            match event {
                Event::Enter => {
                    self.note = std::mem::take(buffer);
                    self.editing_note = None;
                    return StepTransition::Stay;
                }
                Event::Escape | Event::Ctrl(b'g') | Event::Interrupt => {
                    self.editing_note = None;
                    return StepTransition::Stay;
                }
                Event::Ctrl(b'u') => {
                    buffer.clear();
                    return StepTransition::Stay;
                }
                Event::Backspace => {
                    if let Some((start, _)) = buffer.grapheme_indices(true).next_back() {
                        buffer.truncate(start);
                    }
                    return StepTransition::Stay;
                }
                Event::Text(text) | Event::Paste(text) => {
                    buffer.push_str(&sanitize_single_line(&text));
                    return StepTransition::Stay;
                }
                Event::Ctrl(b'z') => return StepTransition::Suspend,
                _ => return StepTransition::Stay,
            }
        }

        if matches!(event, Event::Tick) {
            return StepTransition::Stay;
        }
        self.notice = None;
        if matches!(event, Event::Interrupt) {
            return StepTransition::Cancel;
        }
        if matches!(event, Event::Ctrl(b'z')) {
            return StepTransition::Suspend;
        }

        if let Some(spec) = self.lookup_key(&event).cloned() {
            match spec.kind {
                StepKeyKind::Record => {
                    let card = self.cards[self.current].original.clone();
                    self.results.push(StepRecord {
                        index: self.current,
                        key: spec.key,
                        note: std::mem::take(&mut self.note),
                        card,
                    });
                    self.expanded = false;
                    self.current += 1;
                    if self.current >= self.cards.len() {
                        return StepTransition::Finish(StepOutcome {
                            completed: true,
                            action: None,
                            index: None,
                            results: std::mem::take(&mut self.results),
                        });
                    }
                    return StepTransition::Stay;
                }
                StepKeyKind::Note => {
                    self.editing_note = Some(self.note.clone());
                    return StepTransition::Stay;
                }
                StepKeyKind::ToggleDetail => {
                    self.expanded = !self.expanded;
                    return StepTransition::Stay;
                }
                StepKeyKind::Call(callable) => {
                    let card = self.cards[self.current].original.clone();
                    return StepTransition::Call {
                        callable,
                        card,
                        index: self.current,
                    };
                }
                StepKeyKind::Yield => {
                    return StepTransition::Finish(StepOutcome {
                        completed: false,
                        action: Some(spec.key),
                        index: Some(self.current),
                        results: std::mem::take(&mut self.results),
                    });
                }
                StepKeyKind::Quit => {
                    return StepTransition::Finish(StepOutcome {
                        completed: false,
                        action: None,
                        index: None,
                        results: std::mem::take(&mut self.results),
                    });
                }
            }
        }

        if matches!(event, Event::Escape | Event::End) {
            return StepTransition::Finish(StepOutcome {
                completed: false,
                action: None,
                index: None,
                results: std::mem::take(&mut self.results),
            });
        }

        let valid: Vec<&str> = self
            .keys
            .iter()
            .map(|(_, spec)| spec.key.as_str())
            .collect();
        self.notice = Some(format!("Unrecognized key — use {}", valid.join(", ")));
        StepTransition::Stay
    }

    fn render_frame(&self, viewport: (usize, usize), hooks: &impl CardStepperHooks) -> Frame {
        let (cols, height) = (viewport.0.max(20), viewport.1.max(5));
        let card_index = self.current.min(self.cards.len().saturating_sub(1));
        let card = &self.cards[card_index];
        let mut lines = Vec::new();

        let prefix = self.title.as_deref().unwrap_or("Card");
        let mut heading = format!(
            "{} {} of {}",
            visible(prefix),
            card_index + 1,
            self.cards.len()
        );
        if let Some(header) = &card.header
            && !header.is_empty()
        {
            heading.push_str("  ");
            heading.push_str(&visible(header));
        }
        lines.push(heading);
        lines.push(String::new());

        if let Some(title) = &card.title
            && !title.is_empty()
        {
            lines.push(format!("  {}", visible(title)));
        }

        let body_width = cols.saturating_sub(2).max(10);
        for line in wrap_sanitized_lines(&card.body, body_width, height.saturating_sub(4).max(1)) {
            lines.push(format!("  {line}"));
        }

        if !card.fields.is_empty() {
            lines.push(String::new());
            let max_label = card
                .fields
                .iter()
                .map(|field| visible(&field.label).width())
                .max()
                .unwrap_or(0)
                .min(24);
            for field in &card.fields {
                let label = visible(&field.label);
                let pad = max_label.saturating_sub(label.width());
                lines.push(format!(
                    "  {label}:{} {}",
                    " ".repeat(pad + 1),
                    visible(&field.value)
                ));
            }
        }

        if !self.note.is_empty() && self.editing_note.is_none() {
            lines.push(format!("  Note: {}", visible(&self.note)));
        }

        if self.expanded
            && let Some(detail) = &card.detail
            && !detail.is_empty()
        {
            lines.push(String::new());
            lines.push("  Detail:".into());
            let remaining = height.saturating_sub(lines.len() + 3).max(1);
            for line in wrap_sanitized_lines(detail, body_width, remaining) {
                lines.push(format!("  {line}"));
            }
        }

        lines.push(String::new());
        let cursor = if let Some(buffer) = &self.editing_note {
            let prompt = format!("  Note: {}", visible(buffer));
            let row = lines.len();
            let col = prompt.width().min(cols.saturating_sub(1));
            lines.push(prompt);
            lines.push("  Enter save note  ·  Esc cancel".into());
            (row, col)
        } else {
            let legend: Vec<String> = self
                .keys
                .iter()
                .map(|(_, spec)| format!("[{}] {}", visible(&spec.key), visible(&spec.label)))
                .collect();
            let row = lines.len();
            lines.push(format!("  {}", legend.join("   ")));
            if let Some(notice) = &self.notice {
                lines.push(format!("  {}", visible(notice)));
            }
            (row, 0)
        };

        // Keep the footer visible when a card exceeds viewport height.
        if lines.len() > height {
            let footer_count = if self.editing_note.is_some() || self.notice.is_some() {
                2
            } else {
                1
            };
            let keep_top = height.saturating_sub(footer_count + 1);
            let tail = lines.split_off(lines.len().saturating_sub(footer_count));
            lines.truncate(keep_top);
            lines.push("  …".into());
            lines.extend(tail);
            let adj_row = if self.editing_note.is_some() {
                lines.len().saturating_sub(2)
            } else {
                lines.len().saturating_sub(1)
            };
            let mut frame = Frame::browser_rows(lines, (adj_row, cursor.1), viewport);
            if let Some(style) = hooks.style("completion_selected") {
                frame.style_browser_row(0, &style);
            }
            return frame;
        }

        let mut frame = Frame::browser_rows(lines, cursor, viewport);
        if let Some(style) = hooks.style("completion_selected") {
            frame.style_browser_row(0, &style);
        }
        frame
    }
}

pub fn step_cards(
    cards: Vec<CardItem>,
    specs: Vec<StepKeySpec>,
    title: Option<String>,
    start_index: usize,
    hooks: &mut impl CardStepperHooks,
) -> io::Result<Option<StepOutcome>> {
    let mut stepper =
        CardStepper::new(cards, specs, title, start_index).map_err(io::Error::other)?;
    let terminal = Terminal::open_interactive()?;
    let mut output = terminal.output();
    let mut display = Display::default();

    let outcome = (|| -> io::Result<Option<StepOutcome>> {
        loop {
            let viewport = terminal.viewport();
            let frame = stepper.render_frame(viewport, hooks);
            display.draw(&mut output, frame)?;
            let event = terminal.read_event()?;
            match stepper.handle_event(event) {
                StepTransition::Stay => {}
                StepTransition::Call {
                    callable,
                    card,
                    index,
                } => {
                    display.erase(&mut output)?;
                    terminal.leave(&mut output)?;
                    if let Err(err) = hooks.call_action(&callable, &card, index) {
                        stepper.set_notice(err);
                    }
                    terminal.resume(&mut output)?;
                }
                StepTransition::Finish(result) => return Ok(Some(result)),
                StepTransition::Cancel => return Ok(None),
                StepTransition::Suspend => {
                    display.erase(&mut output)?;
                    terminal.suspend(&mut output)?;
                }
            }
        }
    })();

    let cleanup = display.erase(&mut output).and_then(|()| output.flush());
    let result = outcome?;
    cleanup?;
    Ok(result)
}

fn parse_step_key(raw: &str) -> Result<Event, String> {
    if raw.chars().count() == 1 {
        let ch = raw.chars().next().unwrap();
        if !ch.is_control() && ch != ' ' {
            return Ok(Event::Text(raw.to_owned()));
        }
    }
    let seq =
        parse_keys(OsStr::new(raw)).map_err(|err| format!("invalid step key {raw:?}: {err}"))?;
    if seq.len() != 1 {
        return Err(format!(
            "expected a single key for step binding, got {raw:?}"
        ));
    }
    let event = seq.into_iter().next().unwrap();
    if matches!(event, Event::Interrupt | Event::Ctrl(b'z')) {
        return Err(format!("terminal recovery key {raw:?} is reserved"));
    }
    let _ = key_sequence(std::slice::from_ref(&event));
    Ok(event)
}

fn extract_field_string(value: &Value, key: &str) -> Option<String> {
    let Value::Dict(fields) = value else {
        return None;
    };
    let (_, entry) = fields.iter().find(|(k, _)| k == key)?;
    match entry {
        Value::String(text) => Some(text.clone()),
        Value::Null => None,
        other => Some(summarize_value(other)),
    }
}

fn summarize_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(num) => num.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => "null".into(),
        Value::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        other => crate::data::encode("json", other).unwrap_or_else(|_| format!("{other:?}")),
    }
}

fn sanitize_single_line(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if matches!(ch, '\r' | '\n' | '\t') {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

fn wrap_sanitized_lines(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        let clean = visible(raw_line.trim_end_matches('\r'));
        if clean.is_empty() {
            out.push(String::new());
            if out.len() >= max_lines {
                break;
            }
            continue;
        }
        let mut current = String::new();
        let mut current_width = 0usize;
        for grapheme in clean.graphemes(true) {
            let gw = grapheme.width();
            if current_width > 0 && current_width + gw > width {
                out.push(std::mem::take(&mut current));
                current_width = 0;
                if out.len() >= max_lines {
                    break;
                }
            }
            current.push_str(grapheme);
            current_width += gw;
        }
        if out.len() >= max_lines {
            break;
        }
        out.push(current);
        if out.len() >= max_lines {
            break;
        }
    }
    out
}

fn matcher_snapshot(snapshot: &Value, visible_only: bool) -> Value {
    let Value::Dict(fields) = snapshot else {
        unreachable!()
    };
    let Some(Value::Vector(page)) = fields
        .iter()
        .find_map(|(key, value)| (key == "visible").then_some(value))
    else {
        unreachable!()
    };
    Value::Dict(
        fields
            .iter()
            .filter_map(|(key, value)| {
                let value = match key.as_str() {
                    "context" | "cwd" | "buffer" | "cursor" | "query" => value.clone(),
                    "visible" if visible_only => value.clone(),
                    "ids" if visible_only => Value::Vector(page.clone()),
                    "items" if visible_only => {
                        let Value::Dict(items) = value else {
                            unreachable!()
                        };
                        Value::Dict(
                            items
                                .iter()
                                .filter(|(id, _)| page.contains(&Value::String(id.clone())))
                                .cloned()
                                .collect(),
                        )
                    }
                    "ids" | "items" => value.clone(),
                    _ => return None,
                };
                Some((key.clone(), value))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyPickerHooks;
    impl RecordPickerHooks for DummyPickerHooks {}

    struct DummyStepperHooks;
    impl CardStepperHooks for DummyStepperHooks {}

    fn sample_items() -> Vec<Value> {
        vec![
            Value::Dict(vec![
                ("id".into(), Value::String("a".into())),
                ("label".into(), Value::String("Alpha".into())),
                ("group".into(), Value::String("g1".into())),
                ("raw".into(), Value::Bytes(vec![0xff, 0x00, b'x'])),
            ]),
            Value::Dict(vec![
                ("id".into(), Value::String("b".into())),
                ("label".into(), Value::String("Beta -odd's file".into())),
                ("group".into(), Value::String("g2".into())),
                ("detail".into(), Value::String("Second item detail".into())),
            ]),
            Value::Dict(vec![
                ("id".into(), Value::String("c".into())),
                ("label".into(), Value::String("Gamma".into())),
                ("group".into(), Value::String("g1".into())),
            ]),
        ]
    }

    #[test]
    fn picker_multi_select_preserves_lossless_values_and_order() {
        let items = sample_items();
        let mut picker = RecordPicker::new(
            items.clone(),
            RecordPickerConfig::default(),
            false,
            ResolvedMenu::default(),
        )
        .unwrap();

        // Tab marks index 0 and moves to index 1; Down moves to index 2; Tab marks index 2.
        assert!(matches!(picker.handle_event(Event::Tab), PickerStep::Stay));
        assert!(matches!(picker.handle_event(Event::Down), PickerStep::Stay));
        assert!(matches!(picker.handle_event(Event::Tab), PickerStep::Stay));

        let PickerStep::Done(res) = picker.handle_event(Event::Enter) else {
            panic!("expected selection");
        };
        assert_eq!(res.key, "");
        assert_eq!(res.indices, vec![0, 2]);
        assert_eq!(res.items, vec![items[0].clone(), items[2].clone()]);
    }

    #[test]
    fn picker_filters_and_dispatches_expected_action_key() {
        let items = sample_items();
        let config = RecordPickerConfig {
            single: true,
            expect_keys: vec!["ctrl-o".into()],
            ..RecordPickerConfig::default()
        };
        let mut picker =
            RecordPicker::new(items.clone(), config, false, ResolvedMenu::default()).unwrap();

        assert!(matches!(
            picker.handle_event(Event::Text("beta".into())),
            PickerStep::Stay
        ));
        assert_eq!(picker.matches, vec![1]);

        let PickerStep::Done(res) = picker.handle_event(Event::Ctrl(b'o')) else {
            panic!("expected ctrl-o action");
        };
        assert_eq!(res.key, "ctrl-o");
        assert_eq!(res.indices, vec![1]);
        assert_eq!(res.items, vec![items[1].clone()]);
        assert_eq!(res.query, "beta");
    }

    #[test]
    fn picker_escape_cancels_without_selection() {
        let mut picker = RecordPicker::new(
            sample_items(),
            RecordPickerConfig::default(),
            false,
            ResolvedMenu::default(),
        )
        .unwrap();
        assert!(matches!(
            picker.handle_event(Event::Escape),
            PickerStep::Cancel
        ));
    }

    #[test]
    fn card_stepper_handles_single_keys_inline_note_detail_and_call() {
        let cards = vec![
            CardItem {
                header: Some("[high]".into()),
                title: None,
                body: "First card?".into(),
                fields: vec![CardField {
                    label: "Source".into(),
                    value: "src/a.rs:10".into(),
                }],
                detail: Some("Full detail 1".into()),
                original: Value::String("card-1".into()),
            },
            CardItem {
                header: None,
                title: None,
                body: "Second card?".into(),
                fields: Vec::new(),
                detail: None,
                original: Value::String("card-2".into()),
            },
        ];
        let specs = vec![
            StepKeySpec {
                key: "y".into(),
                label: "Yes".into(),
                kind: StepKeyKind::Record,
            },
            StepKeySpec {
                key: "n".into(),
                label: "No".into(),
                kind: StepKeyKind::Record,
            },
            StepKeySpec {
                key: "c".into(),
                label: "Comment".into(),
                kind: StepKeyKind::Note,
            },
            StepKeySpec {
                key: "?".into(),
                label: "Detail".into(),
                kind: StepKeyKind::ToggleDetail,
            },
            StepKeySpec {
                key: "o".into(),
                label: "Open".into(),
                kind: StepKeyKind::Call(Value::String("open_fn".into())),
            },
            StepKeySpec {
                key: "q".into(),
                label: "Quit".into(),
                kind: StepKeyKind::Quit,
            },
        ];

        let mut stepper = CardStepper::new(cards, specs, Some("Decision".into()), 0).unwrap();

        // Toggle detail inline
        assert!(matches!(
            stepper.handle_event(Event::Text("?".into())),
            StepTransition::Stay
        ));
        assert!(stepper.expanded);

        // Enter note mode, type note, save with Enter
        assert!(matches!(
            stepper.handle_event(Event::Text("c".into())),
            StepTransition::Stay
        ));
        assert!(matches!(
            stepper.handle_event(Event::Text("needs tests".into())),
            StepTransition::Stay
        ));
        assert!(matches!(
            stepper.handle_event(Event::Enter),
            StepTransition::Stay
        ));
        assert_eq!(stepper.note, "needs tests");

        // Trigger external callback on card 0 without losing note or expanded state
        match stepper.handle_event(Event::Text("o".into())) {
            StepTransition::Call {
                callable,
                card,
                index,
            } => {
                assert_eq!(callable, Value::String("open_fn".into()));
                assert_eq!(card, Value::String("card-1".into()));
                assert_eq!(index, 0);
            }
            _ => panic!("expected Call transition"),
        }
        assert_eq!(stepper.note, "needs tests");
        assert!(stepper.expanded);

        // Uppercase 'N' falls back to lowercase 'n' binding, records note, advances to card 1
        assert!(matches!(
            stepper.handle_event(Event::Text("N".into())),
            StepTransition::Stay
        ));
        assert_eq!(stepper.current, 1);
        assert!(stepper.note.is_empty());
        assert!(!stepper.expanded);

        // 'y' completes final card
        let StepTransition::Finish(outcome) = stepper.handle_event(Event::Text("y".into())) else {
            panic!("expected Finish");
        };
        assert!(outcome.completed);
        assert_eq!(outcome.results.len(), 2);
        assert_eq!(outcome.results[0].key, "n");
        assert_eq!(outcome.results[0].note, "needs tests");
        assert_eq!(outcome.results[0].card, Value::String("card-1".into()));
        assert_eq!(outcome.results[1].key, "y");
        assert_eq!(outcome.results[1].note, "");
        assert_eq!(outcome.results[1].card, Value::String("card-2".into()));

        // Smoke-check frame rendering with control chars sanitized
        let picker = RecordPicker::new(
            sample_items(),
            RecordPickerConfig::default(),
            false,
            ResolvedMenu::default(),
        )
        .unwrap();
        let _ = picker.render_frame(None, Some("\x1b[31mhi"), (80, 20), &DummyPickerHooks);
        let _ = stepper.render_frame((80, 20), &DummyStepperHooks);
    }
}
