//! Search and edit preferences without evaluating shell source from the UI.
use super::bindings::capture_key_name;
use super::help_browser::{BrowserEvent, BrowserInput};
use super::input::{Event, Terminal};
use super::render::{Display, Frame};
use super::{ACTIONS, BindingMap, Bindings, BrowserHooks, Choice, EditorAction, ThemePreview};
use crate::data::{self, Value};
use crate::help_catalog::rank;
use std::ffi::OsStr;
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Settings,
    Search,
    Categories,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Saved,
    Local,
}

impl Scope {
    fn default_for(persistent: bool) -> Self {
        if persistent { Self::Saved } else { Self::Local }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Saved => "Save for following terminals",
            Self::Local => "This terminal only",
        }
    }
}

#[derive(Clone)]
struct Field {
    text: String,
    cursor: usize,
}

impl Field {
    fn new(text: String) -> Self {
        Self {
            cursor: text.len(),
            text,
        }
    }

    fn handle(&mut self, key: &Event) -> bool {
        match key {
            Event::Text(text) | Event::Paste(text) => {
                self.text.insert_str(self.cursor, text);
                self.cursor += text.len();
            }
            Event::Backspace => {
                if let Some((index, _)) =
                    self.text[..self.cursor].grapheme_indices(true).next_back()
                {
                    self.text.replace_range(index..self.cursor, "");
                    self.cursor = index;
                }
            }
            Event::Delete => {
                if let Some(first) = self.text[self.cursor..].graphemes(true).next() {
                    self.text
                        .replace_range(self.cursor..self.cursor + first.len(), "");
                }
            }
            Event::Left => {
                self.cursor = self.text[..self.cursor]
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(index, _)| index)
            }
            Event::Right => {
                self.cursor += self.text[self.cursor..]
                    .graphemes(true)
                    .next()
                    .map_or(0, str::len)
            }
            Event::Home | Event::Ctrl(b'a') => self.cursor = 0,
            Event::LineEnd | Event::Ctrl(b'e') => self.cursor = self.text.len(),
            Event::Ctrl(b'u') => *self = Self::new(String::new()),
            _ => return false,
        }
        true
    }

    fn render(&self, prefix: &str, columns: usize) -> (String, usize) {
        let room = columns.saturating_sub(prefix.width() + 1);
        let before = &self.text[..self.cursor];
        let mut start = before.len();
        let mut width = 0;
        for (index, grapheme) in before.grapheme_indices(true).rev() {
            let next = width + grapheme.width();
            if next > room {
                break;
            }
            width = next;
            start = index;
        }
        (
            format!("{prefix}{}", &self.text[start..]),
            prefix.width() + width,
        )
    }
}

struct Pending {
    id: String,
    control: PreferenceControl,
    scope: Scope,
    shared_only: bool,
    expected: Option<Value>,
    input: Input,
    error: Option<String>,
    preview_result: Option<String>,
}

enum Input {
    Choices {
        values: Vec<Value>,
        selected: usize,
        query: Option<Field>,
    },
    Text(Field),
    Words {
        list: WordListInput,
        inherit: bool,
    },
    Binding(BindingInput),
    Abbreviation {
        expansion: Field,
        remove: bool,
    },
}

fn record_field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    let Value::Dict(fields) = value else {
        return None;
    };
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn flag(name: &str) -> Value {
    Value::Dict(vec![(name.into(), Value::Bool(true))])
}

struct CommandWord {
    field: Field,
    // Existing non-UTF-8 arguments remain byte-exact unless the user edits them.
    bytes: Option<(Vec<u8>, String)>,
}

impl CommandWord {
    fn text(word: String) -> Self {
        Self {
            field: Field::new(word),
            bytes: None,
        }
    }

    fn from_value(value: &Value, escaped: bool) -> Self {
        match value {
            Value::String(word) if escaped => {
                let quoted = serde_json::to_string(word).expect("string serialization");
                Self::text(quoted[1..quoted.len() - 1].replace(' ', "\\u0020"))
            }
            Value::String(word) => Self::text(word.clone()),
            Value::Bytes(bytes) => {
                let text = value_label(value);
                Self {
                    field: Field::new(text.clone()),
                    bytes: Some((bytes.clone(), text)),
                }
            }
            _ => Self::text(String::new()),
        }
    }

    fn value(&self, escaped: bool) -> Result<Value, String> {
        if let Some((bytes, display)) = &self.bytes
            && self.field.text == *display
        {
            Ok(Value::Bytes(bytes.clone()))
        } else if escaped {
            serde_json::from_str::<String>(&format!("\"{}\"", self.field.text))
                .map(Value::String)
                .map_err(|_| "Use literal characters or JSON escapes such as \\t and \\n".into())
        } else {
            Ok(Value::String(self.field.text.clone()))
        }
    }
}

struct WordListInput {
    words: Vec<CommandWord>,
    selected: usize,
    escaped: bool,
}

impl WordListInput {
    fn new(value: Option<&Value>, escaped: bool) -> Self {
        let words = match value {
            Some(Value::Vector(words)) => words
                .iter()
                .map(|word| CommandWord::from_value(word, escaped))
                .collect(),
            _ => Vec::new(),
        };
        Self {
            words,
            selected: 0,
            escaped,
        }
    }

    fn values(&self) -> Result<Vec<Value>, String> {
        self.words
            .iter()
            .map(|word| word.value(self.escaped))
            .collect()
    }

    fn handle(&mut self, key: &Event) -> bool {
        match key {
            Event::Ctrl(b'o') => {
                if !self.words.is_empty() {
                    self.selected += 1;
                }
                self.words
                    .insert(self.selected, CommandWord::text(String::new()));
            }
            Event::Ctrl(b'k') if !self.words.is_empty() => {
                self.words.remove(self.selected);
                self.selected = self.selected.min(self.words.len().saturating_sub(1));
            }
            Event::Ctrl(b'b') if self.selected > 0 => {
                self.words.swap(self.selected, self.selected - 1);
                self.selected -= 1;
            }
            Event::Ctrl(b'f') if self.selected + 1 < self.words.len() => {
                self.words.swap(self.selected, self.selected + 1);
                self.selected += 1;
            }
            Event::Tab | Event::Down | Event::Ctrl(b'n') => {
                self.selected = move_index(self.selected, 1, self.words.len());
            }
            Event::BackTab | Event::Up | Event::Ctrl(b'p') => {
                self.selected = move_index(self.selected, -1, self.words.len());
            }
            _ => {
                if let Some(word) = self.words.get_mut(self.selected) {
                    return word.field.handle(key);
                }
                return false;
            }
        }
        true
    }

    fn render(
        &self,
        lines: &mut Vec<String>,
        columns: usize,
        room: usize,
        label: impl Fn(usize) -> String,
    ) -> (usize, usize) {
        let mut cursor = (lines.len(), 0);
        if self.words.is_empty() {
            lines.push("(empty list — Ctrl-O adds a word)".into());
        }
        for index in window(self.selected, self.words.len(), room.max(1)) {
            let marked = if self.selected == index { ">" } else { " " };
            let prefix = format!("{marked} {}: ", label(index));
            let (text, column) = self.words[index].field.render(&prefix, columns);
            if self.selected == index {
                cursor = (lines.len(), column);
            }
            lines.push(text);
        }
        cursor
    }
}

struct BindingInput {
    list: WordListInput,
    chord: bool,
    inherit: bool,
}

impl BindingInput {
    fn new(value: &Value) -> Self {
        let mut list = WordListInput::new(record_field(value, "command"), false);
        if list.words.is_empty() {
            list.words.push(CommandWord::text(String::new()));
        }
        Self {
            list,
            chord: record_field(value, "chord") == Some(&Value::Bool(true)),
            inherit: false,
        }
    }

    fn value(&self) -> Result<Value, String> {
        if self.inherit {
            return Ok(flag("inherit"));
        }
        let words = self.list.values()?;
        if words
            .first()
            .is_none_or(|word| *word == Value::String(String::new()))
        {
            return Err("Enter a command or choose an editor action".into());
        }
        Ok(Value::Dict(vec![
            ("command".into(), Value::Vector(words)),
            ("chord".into(), Value::Bool(self.chord)),
        ]))
    }

    fn handle(&mut self, key: &Event) -> bool {
        if *key == Event::Ctrl(b'r') {
            self.inherit = !self.inherit;
        } else if self.inherit {
            return false;
        } else if *key == Event::Ctrl(b't') {
            self.chord = !self.chord;
        } else {
            return self.list.handle(key);
        }
        true
    }
}

impl Pending {
    fn picker_context(&self) -> &'static str {
        match self.control {
            PreferenceControl::Choice { picker_context, .. } => picker_context,
            PreferenceControl::Binding { .. } => "picker.preferences.binding-action",
            _ => "picker.preferences.enum",
        }
    }

    fn preview(&self) -> PreferencePreview {
        match self.control {
            PreferenceControl::Choice { preview, .. } => preview,
            _ => PreferencePreview::None,
        }
    }

    fn hint(&self) -> Option<&'static str> {
        match self.control {
            PreferenceControl::Bool { hint }
            | PreferenceControl::Choice { hint, .. }
            | PreferenceControl::Text { hint, .. } => hint,
            _ => None,
        }
    }

    fn new(row: &PreferenceRow, scope: Scope) -> Self {
        let input = match row.control {
            PreferenceControl::Binding { .. } => {
                let mut binding = BindingInput::new(&row.effective);
                binding.inherit =
                    row.local.as_ref().or(row.saved.as_ref()) == Some(&flag("inherit"));
                Input::Binding(binding)
            }
            PreferenceControl::Abbreviation => {
                let expansion = match &row.effective {
                    Value::String(expansion) => expansion.clone(),
                    _ => String::new(),
                };
                Input::Abbreviation {
                    expansion: Field::new(expansion),
                    remove: row.local.as_ref().or(row.saved.as_ref()) == Some(&flag("remove")),
                }
            }
            PreferenceControl::Words { escaped, .. } => {
                let configured = row.local.as_ref().or(row.saved.as_ref());
                let inherit = configured.unwrap_or(&row.effective) == &flag("inherit");
                let value = configured
                    .filter(|value| matches!(value, Value::Vector(_)))
                    .unwrap_or(&row.effective);
                Input::Words {
                    list: WordListInput::new(Some(value), escaped),
                    inherit,
                }
            }
            PreferenceControl::Bool { .. } => Input::Choices {
                values: vec![Value::Bool(false), Value::Bool(true)],
                selected: usize::from(row.effective == Value::Bool(true)),
                query: None,
            },
            PreferenceControl::Choice { .. } => {
                let mut values = row.choices.clone();
                if !values.contains(&row.effective) {
                    values.insert(0, row.effective.clone());
                }
                let selected = values
                    .iter()
                    .position(|value| value == &row.effective)
                    .unwrap_or_default();
                Input::Choices {
                    values,
                    selected,
                    query: None,
                }
            }
            PreferenceControl::Text { .. } | PreferenceControl::ReadOnly => {
                let text = match &row.effective {
                    Value::String(text) => text.clone(),
                    _ => value_label(&row.effective),
                };
                Input::Text(Field::new(text))
            }
        };
        Self {
            id: row.id.clone(),
            control: row.control,
            scope,
            shared_only: row.shared_only,
            expected: row.saved.clone(),
            input,
            error: None,
            preview_result: None,
        }
    }

    fn choices(control: PreferenceControl, values: &[Value], query: &Option<Field>) -> Vec<usize> {
        values
            .iter()
            .enumerate()
            .filter_map(|(index, value)| {
                let label = choice_label(control, value).to_lowercase();
                query
                    .as_ref()
                    .is_none_or(|query| {
                        query
                            .text
                            .to_lowercase()
                            .split_whitespace()
                            .all(|part| label.contains(part))
                    })
                    .then_some(index)
            })
            .collect()
    }

    fn refresh_choices(&mut self, row: &PreferenceRow) {
        if matches!(self.control, PreferenceControl::Bool { .. }) {
            return;
        }
        if let Input::Choices {
            values, selected, ..
        } = &mut self.input
        {
            let selected_value = values[*selected].clone();
            values.clone_from(&row.choices);
            if !values.contains(&selected_value) {
                values.insert(0, selected_value.clone());
            }
            *selected = values
                .iter()
                .position(|value| *value == selected_value)
                .unwrap();
        }
    }

    fn value(&self) -> Result<Value, String> {
        match &self.input {
            Input::Choices {
                values,
                selected,
                query,
            } => {
                if Self::choices(self.control, values, query).contains(selected) {
                    Ok(values[*selected].clone())
                } else {
                    Err("Choose an available value".into())
                }
            }
            Input::Text(field) => match self.control {
                PreferenceControl::Text {
                    value_kind: PreferenceTextKind::String,
                    ..
                } => Ok(Value::String(field.text.clone())),
                PreferenceControl::Text {
                    value_kind: PreferenceTextKind::Number,
                    ..
                } => {
                    let value = data::parse("json", field.text.trim().as_bytes())
                        .map_err(|_| "Enter a valid number".to_owned())?;
                    if matches!(value, Value::Number(_)) {
                        Ok(value)
                    } else {
                        Err("Enter a valid number".into())
                    }
                }
                _ => data::parse("rcrs", field.text.as_bytes()),
            },
            Input::Binding(binding) => binding.value(),
            Input::Words { list, inherit } => Ok(if *inherit {
                flag("inherit")
            } else {
                Value::Vector(list.values()?)
            }),
            Input::Abbreviation { expansion, remove } => Ok(if *remove {
                flag("remove")
            } else {
                Value::String(expansion.text.clone())
            }),
        }
    }

    fn literal(&self) -> bool {
        matches!(
            self.input,
            Input::Text(_)
                | Input::Choices { query: Some(_), .. }
                | Input::Binding(_)
                | Input::Words { .. }
                | Input::Abbreviation { .. }
        )
    }

    fn navigate(&mut self, step: isize) {
        self.preview_result = None;
        if let Input::Choices {
            values,
            selected,
            query,
        } = &mut self.input
        {
            let matching = Self::choices(self.control, values, query);
            let current = matching
                .iter()
                .position(|index| index == selected)
                .unwrap_or_default();
            if let Some(index) = matching.get(move_index(current, step, matching.len())) {
                if *selected != *index {
                    self.error = None;
                }
                *selected = *index;
            }
        }
    }

    fn field_key(&mut self, key: &Event) -> bool {
        let control = self.control;
        match &mut self.input {
            Input::Text(field) => field.handle(key),
            Input::Binding(binding) => binding.handle(key),
            Input::Words { list, inherit } => {
                if *key == Event::Ctrl(b'r') {
                    *inherit = !*inherit;
                    true
                } else {
                    !*inherit && list.handle(key)
                }
            }
            Input::Abbreviation { expansion, remove } => {
                if *key == Event::Ctrl(b'r') {
                    *remove = !*remove;
                    true
                } else {
                    !*remove && expansion.handle(key)
                }
            }
            Input::Choices {
                values,
                selected,
                query: Some(query),
            } => {
                if !query.handle(key) {
                    return false;
                }
                let matching = Self::choices(control, values, &Some(query.clone()));
                if !matching.contains(selected)
                    && let Some(index) = matching.first()
                {
                    *selected = *index;
                }
                true
            }
            _ => false,
        }
    }

    fn search_choices(&mut self, hooks: &mut dyn PreferencesHooks) {
        self.preview_result = None;
        let control = self.control;
        if let Input::Binding(binding) = &mut self.input {
            let map = match control {
                PreferenceControl::Binding { map } => Some(map),
                _ => None,
            };
            let choices = ACTIONS
                .iter()
                .filter_map(|(name, description)| {
                    let action = EditorAction::parse(OsStr::new(name))?;
                    action.maps().contains(&map?).then(|| Choice {
                        value: (*name).into(),
                        display: (*name).into(),
                        description: Some((*description).into()),
                        group: None,
                    })
                })
                .collect::<Vec<_>>();
            let valid = choices
                .iter()
                .map(|choice| choice.value.clone())
                .collect::<Vec<_>>();
            match hooks.choose_preference_value("picker.preferences.binding-action", choices, "") {
                Ok(Some(name)) if valid.contains(&name) => {
                    binding.list.words =
                        vec![CommandWord::text("editor".into()), CommandWord::text(name)];
                    binding.list.selected = 0;
                    binding.inherit = false;
                    self.error = None;
                }
                Ok(Some(_)) => self.error = Some("Unknown editor action".into()),
                Ok(None) => (),
                Err(error) => self.error = Some(error.to_string()),
            }
            return;
        }
        let context = self.picker_context();
        let Input::Choices {
            values,
            selected,
            query,
        } = &mut self.input
        else {
            return;
        };
        let choices = values
            .iter()
            .enumerate()
            .map(|(index, value)| Choice {
                value: index.to_string(),
                display: choice_label(control, value),
                description: (index == *selected).then(|| "Current choice".into()),
                group: None,
            })
            .collect();
        let result = hooks.choose_preference_value(
            context,
            choices,
            query.as_ref().map_or("", |field| field.text.as_str()),
        );
        match result {
            Ok(None) => return,
            Ok(Some(id)) => {
                if let Ok(index) = id.parse::<usize>()
                    && index < values.len()
                {
                    *selected = index;
                    *query = None;
                    self.error = None;
                    return;
                }
                self.error = Some("Unknown preference value".into());
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        query.get_or_insert_with(|| Field::new(String::new()));
    }

    fn preview_menu(&mut self, hooks: &mut dyn PreferencesHooks) {
        self.preview_result = None;
        self.error = None;
        match self.value().and_then(|value| {
            hooks
                .preview_menu(&self.id, &value)
                .map_err(|error| error.to_string())
        }) {
            Ok(Some(sample)) => {
                self.preview_result = Some(format!("Sample selected · {sample} · Preview only"))
            }
            Ok(None) => (),
            Err(error) => self.error = Some(format!("Preview failed · {error}")),
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Save,
    Try,
    SaveLocal,
    Follow,
    Reset,
    Undo,
    Docs,
    EditRc,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Save => "Edit and save",
            Self::Try => "Change this terminal only",
            Self::SaveLocal => "Save current local value",
            Self::Follow => "Follow saved preference",
            Self::Reset => "Reset saved preference",
            Self::Undo => "Undo last saved change",
            Self::Docs => "View documentation",
            Self::EditRc => "Edit rc in external editor",
        }
    }
}

struct Undo {
    before: PreferenceRow,
    after: Option<Value>,
    local_changed: bool,
}

enum AddEntry {
    Map {
        selected: usize,
    },
    Capture {
        map: BindingMap,
        keys: Vec<String>,
        error: Option<String>,
    },
    KeySpelling {
        map: BindingMap,
        field: Field,
        error: Option<String>,
    },
    Abbreviation {
        field: Field,
        error: Option<String>,
    },
    Environment {
        field: Field,
        error: Option<String>,
    },
}

impl AddEntry {
    fn new(group: &str) -> Option<Self> {
        match group {
            "bindings" => Some(Self::Map { selected: 0 }),
            "abbreviations" => Some(Self::Abbreviation {
                field: Field::new(String::new()),
                error: None,
            }),
            "environment" => Some(Self::Environment {
                field: Field::new(String::new()),
                error: None,
            }),
            _ => None,
        }
    }

    fn binding_id(map: BindingMap, keys: &str) -> Result<String, String> {
        Ok(format!(
            "binding.{}.{}",
            map.name(),
            Bindings::canonical_keys(keys)?
        ))
    }
}

enum Overlay {
    Main,
    Actions {
        setting: Option<String>,
        actions: Vec<Action>,
        selected: usize,
        expected: Option<Value>,
    },
    Edit(Pending),
    Add(AddEntry),
    Conflict {
        pending: Pending,
        latest: Option<Value>,
        selected: usize,
    },
    Help,
    Details,
}

#[derive(Default)]
enum Command {
    #[default]
    None,
    Search,
    SearchValue,
    PreviewMenu,
    Docs(String),
    EditRc,
    Close,
}

struct Browser {
    pane: Pane,
    category: String,
    selected: Option<String>,
    query: Field,
    overlay: Overlay,
    status: Option<String>,
    undo: Option<Undo>,
}

impl Browser {
    fn new(rows: &[PreferenceRow], start: Option<&str>) -> Self {
        let mut browser = Self {
            pane: Pane::Settings,
            category: "All".into(),
            selected: None,
            query: Field::new(String::new()),
            overlay: Overlay::Main,
            status: None,
            undo: None,
        };
        if let Some(start) = start {
            if let Some(row) = start_row(rows, start) {
                browser.category.clone_from(&row.group);
                browser.selected = Some(row.id.clone());
            } else if let Some(group) = Self::categories(rows)
                .iter()
                .find(|group| group.eq_ignore_ascii_case(start))
            {
                browser.category = (*group).into();
            } else {
                browser.query = Field::new(start.into());
            }
        }
        browser.reconcile(rows);
        browser
    }

    fn categories(rows: &[PreferenceRow]) -> Vec<&str> {
        let mut groups = vec!["All"];
        for row in rows {
            if !groups.contains(&row.group.as_str()) {
                groups.push(&row.group);
            }
        }
        for group in ["bindings", "abbreviations"] {
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
        groups
    }

    fn matches<'a>(&self, rows: &'a [PreferenceRow]) -> Vec<&'a PreferenceRow> {
        let mut matched: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                if self.query.text.is_empty()
                    && self.category != "All"
                    && self.category != row.group
                {
                    return None;
                }
                let keywords = format!(
                    "{} {} {} {}",
                    row.id,
                    row.legacy,
                    row.group,
                    value_label(&row.effective)
                );
                let score = rank(&self.query.text, &row.label, &row.description, &keywords)?;
                let score = if self.query.text == row.id
                    || self.query.text == row.label
                    || exact_environment_name(row, &self.query.text)
                {
                    0
                } else if self.query.text.eq_ignore_ascii_case(&row.id) {
                    1
                } else {
                    score + 2
                };
                Some((score, row))
            })
            .collect();
        matched.sort_by_key(|(score, _)| *score);
        matched.into_iter().map(|(_, row)| row).collect()
    }

    fn selected<'a>(&self, rows: &'a [PreferenceRow]) -> Option<&'a PreferenceRow> {
        rows.iter()
            .find(|row| self.selected.as_deref() == Some(row.id.as_str()))
    }

    fn reconcile(&mut self, rows: &[PreferenceRow]) {
        if !Self::categories(rows).contains(&self.category.as_str()) {
            self.category = "All".into();
        }
        let matches = self.matches(rows);
        if !matches
            .iter()
            .any(|row| self.selected.as_deref() == Some(row.id.as_str()))
        {
            self.selected = matches.first().map(|row| row.id.clone());
        }
        if let Overlay::Edit(pending) = &mut self.overlay
            && let Some(row) = rows.iter().find(|row| row.id == pending.id)
        {
            pending.refresh_choices(row);
        }
    }

    fn literal(&self) -> bool {
        match &self.overlay {
            Overlay::Main => self.pane == Pane::Search,
            Overlay::Edit(pending) => pending.literal(),
            Overlay::Add(
                AddEntry::KeySpelling { .. }
                | AddEntry::Abbreviation { .. }
                | AddEntry::Environment { .. },
            ) => true,
            _ => false,
        }
    }

    fn raw_input(&self) -> bool {
        matches!(
            &self.overlay,
            Overlay::Add(_)
                | Overlay::Edit(Pending {
                    input: Input::Binding(_) | Input::Abbreviation { .. } | Input::Words { .. },
                    ..
                })
        )
    }

    fn capturing(&self) -> bool {
        matches!(self.overlay, Overlay::Add(AddEntry::Capture { .. }))
    }

    fn select_category(&mut self, category: &str, rows: &[PreferenceRow]) {
        self.category = category.into();
        self.query = Field::new(String::new());
        self.reconcile(rows);
    }

    fn reveal(&mut self, id: &str, rows: &[PreferenceRow], persistent: bool) {
        if let Some(row) = rows.iter().find(|row| row.id == id) {
            self.category.clone_from(&row.group);
            self.query = Field::new(String::new());
            self.selected = Some(row.id.clone());
            self.pane = Pane::Settings;
            self.overlay = if row.writable {
                self.open_edit(row, Scope::default_for(persistent))
            } else {
                Overlay::Details
            };
        }
    }

    fn navigate(&mut self, rows: &[PreferenceRow], step: isize) {
        if self.pane == Pane::Categories {
            let categories = Self::categories(rows);
            let current = categories
                .iter()
                .position(|group| *group == self.category)
                .unwrap_or(0);
            self.select_category(
                categories[move_index(current, step, categories.len())],
                rows,
            );
        } else {
            let matches = self.matches(rows);
            let current = matches
                .iter()
                .position(|row| self.selected.as_deref() == Some(row.id.as_str()))
                .unwrap_or(0);
            if let Some(row) = matches.get(move_index(current, step, matches.len())) {
                self.selected = Some(row.id.clone());
            }
        }
    }

    fn actions(&self, row: Option<&PreferenceRow>, persistent: bool) -> Overlay {
        let mut actions = Vec::new();
        if let Some(row) = row {
            if row.writable {
                if persistent {
                    actions.push(Action::Save);
                }
                if !row.shared_only {
                    actions.push(Action::Try);
                }
                if row.local.is_some() {
                    if persistent {
                        actions.push(Action::SaveLocal);
                    }
                    actions.push(Action::Follow);
                }
                if persistent && (row.saved.is_some() || row.local.is_some()) {
                    actions.push(Action::Reset);
                }
            }
            actions.push(Action::Docs);
        }
        if self.undo.is_some() && persistent {
            actions.push(Action::Undo);
        }
        if persistent {
            actions.push(Action::EditRc);
        }
        if actions.is_empty() {
            return Overlay::Help;
        }
        Overlay::Actions {
            setting: row.map(|row| row.id.clone()),
            actions,
            selected: 0,
            expected: row.and_then(|row| row.saved.clone()),
        }
    }

    fn commit(
        &mut self,
        hooks: &mut dyn PreferencesHooks,
        row: &PreferenceRow,
        edit: PreferenceEdit,
    ) -> Result<(), String> {
        let persistent = matches!(edit, PreferenceEdit::Set(..) | PreferenceEdit::Reset(..));
        let after = match &edit {
            PreferenceEdit::Set(_, value, _) => Some(value.clone()),
            _ => None,
        };
        hooks.edit(edit)?;
        self.status = Some(
            if persistent {
                "Saved · Applied live"
            } else {
                "Applied · This terminal"
            }
            .into(),
        );
        if persistent {
            self.undo = Some(Undo {
                before: row.clone(),
                after,
                local_changed: false,
            });
        } else if let Some(undo) = &mut self.undo
            && row.id == undo.before.id
        {
            undo.local_changed = true;
        }
        Ok(())
    }

    fn submit(&mut self, mut pending: Pending, hooks: &mut dyn PreferencesHooks) -> Overlay {
        let mut rows = hooks.rows();
        if !rows.iter().any(|row| row.id == pending.id)
            && matches!(
                pending.input,
                Input::Binding(_) | Input::Abbreviation { .. }
            )
            && let Ok(row) = hooks.ensure_entry(&pending.id)
        {
            rows.push(row);
        }
        let Some(row) = rows.iter().find(|row| row.id == pending.id) else {
            pending.error = Some("This preference is unavailable".into());
            return Overlay::Edit(pending);
        };
        match pending.value() {
            Ok(value) => {
                if pending.scope == Scope::Saved && pending.expected != row.saved {
                    return Overlay::Conflict {
                        pending,
                        latest: row.saved.clone(),
                        selected: 0,
                    };
                }
                let edit = match pending.scope {
                    Scope::Saved => {
                        PreferenceEdit::Set(row.id.clone(), value, pending.expected.clone())
                    }
                    Scope::Local => PreferenceEdit::Try(row.id.clone(), value),
                };
                match self.commit(hooks, row, edit) {
                    Ok(()) => return Overlay::Main,
                    Err(error) => {
                        if pending.scope == Scope::Saved
                            && let Some(latest) = hooks
                                .rows()
                                .into_iter()
                                .find(|latest| latest.id == pending.id)
                            && latest.saved != pending.expected
                        {
                            return Overlay::Conflict {
                                pending,
                                latest: latest.saved,
                                selected: 0,
                            };
                        }
                        pending.error = Some(error);
                    }
                }
            }
            Err(error) => pending.error = Some(error),
        }
        Overlay::Edit(pending)
    }

    fn open_edit(&self, row: &PreferenceRow, scope: Scope) -> Overlay {
        if row.writable {
            Overlay::Edit(Pending::new(row, scope))
        } else {
            Overlay::Help
        }
    }

    fn add_entry(
        &mut self,
        mut add: AddEntry,
        key: &Event,
        step: Option<isize>,
        hooks: &mut dyn PreferencesHooks,
    ) -> Overlay {
        if *key == Event::Escape {
            return Overlay::Main;
        }
        let (id, error) = match &mut add {
            AddEntry::Map { selected } => {
                if let Some(step) = step {
                    *selected = move_index(*selected, step, BindingMap::ALL.len());
                } else if *key == Event::Enter {
                    return Overlay::Add(AddEntry::Capture {
                        map: BindingMap::ALL[*selected],
                        keys: Vec::new(),
                        error: None,
                    });
                } else if *key == Event::Ctrl(b't') {
                    return Overlay::Add(AddEntry::KeySpelling {
                        map: BindingMap::ALL[*selected],
                        field: Field::new(String::new()),
                        error: None,
                    });
                }
                return Overlay::Add(add);
            }
            AddEntry::Capture { map, keys, error } => {
                if *key != Event::Ctrl(b'g') {
                    if let Some(name) = capture_key_name(key) {
                        keys.push(name);
                        *error = None;
                    } else {
                        *error = Some(
                            "Unsupported key. Enter key names using the spelling option.".into(),
                        );
                    }
                    return Overlay::Add(add);
                }
                (AddEntry::binding_id(*map, &keys.join(" ")), error)
            }
            AddEntry::KeySpelling { map, field, error } => {
                if *key != Event::Enter {
                    if field.handle(key) {
                        *error = None;
                    }
                    return Overlay::Add(add);
                }
                (AddEntry::binding_id(*map, &field.text), error)
            }
            AddEntry::Abbreviation { field, error } => {
                if *key != Event::Enter {
                    if field.handle(key) {
                        *error = None;
                    }
                    return Overlay::Add(add);
                }
                let id = if field.text.is_empty() {
                    Err("Enter an abbreviation trigger".into())
                } else {
                    Ok(format!("abbreviation.{}", field.text))
                };
                (id, error)
            }
            AddEntry::Environment { field, error } => {
                if *key != Event::Enter {
                    if field.handle(key) {
                        *error = None;
                    }
                    return Overlay::Add(add);
                }
                let id = if field.text.is_empty() {
                    Err("Enter a variable name".into())
                } else {
                    Ok(format!("environment.{}", field.text))
                };
                (id, error)
            }
        };
        match id.and_then(|id| hooks.ensure_entry(&id)) {
            Ok(row) if row.writable => {
                self.category.clone_from(&row.group);
                self.selected = Some(row.id.clone());
                self.query = Field::new(String::new());
                self.pane = Pane::Settings;
                let mut overlay = self.open_edit(&row, Scope::default_for(hooks.persistent()));
                if matches!(
                    row.control,
                    PreferenceControl::Words {
                        kind: PreferenceWordKind::Environment,
                        ..
                    }
                ) && let Overlay::Edit(pending) = &mut overlay
                    && let Input::Words { list, inherit } = &mut pending.input
                    && *inherit
                {
                    *inherit = false;
                    list.words.push(CommandWord::text(String::new()));
                }
                overlay
            }
            Ok(_) => {
                *error = Some("This entry cannot be edited".into());
                Overlay::Add(add)
            }
            Err(message) => {
                *error = Some(message);
                Overlay::Add(add)
            }
        }
    }

    fn toggle(&mut self, row: &PreferenceRow, hooks: &mut dyn PreferencesHooks) -> Overlay {
        let scope = Scope::default_for(hooks.persistent());
        if matches!(row.control, PreferenceControl::Bool { .. })
            && let Value::Bool(value) = row.effective
        {
            let mut pending = Pending::new(row, scope);
            if let Input::Choices { selected, .. } = &mut pending.input {
                *selected = usize::from(!value);
            }
            self.submit(pending, hooks)
        } else {
            self.open_edit(row, scope)
        }
    }

    fn undo(&mut self, hooks: &mut dyn PreferencesHooks) -> Result<(), String> {
        let Some(undo) = &self.undo else {
            return Ok(());
        };
        let current = hooks
            .rows()
            .into_iter()
            .find(|row| row.id == undo.before.id)
            .ok_or("Preference no longer available")?;
        let id = current.id;
        if current.saved != undo.after {
            return Err("Saved preference changed since your edit".into());
        }
        let retained_override = undo.local_changed;
        let previous_local = if retained_override {
            current.local
        } else {
            undo.before.local.clone()
        };
        let edit = if let Some(value) = &undo.before.saved {
            PreferenceEdit::Set(id.clone(), value.clone(), undo.after.clone())
        } else {
            PreferenceEdit::Reset(id.clone(), undo.after.clone())
        };
        let mut changes = vec![edit];
        if let Some(local) = previous_local {
            changes.push(PreferenceEdit::Try(id, local));
        }
        hooks.edit(PreferenceEdit::Batch(changes))?;
        self.undo = None;
        self.status = Some(
            if retained_override {
                "Undid saved change; retained this terminal's local scope"
            } else {
                "Undid last saved change"
            }
            .into(),
        );
        Ok(())
    }

    fn handle(
        &mut self,
        key: Event,
        rows: &[PreferenceRow],
        hooks: &mut dyn PreferencesHooks,
        action: bool,
    ) -> Command {
        let step = match &key {
            Event::Up | Event::Ctrl(b'p') => Some(-1),
            Event::Down | Event::Ctrl(b'n') => Some(1),
            Event::Home => Some(isize::MIN),
            Event::LineEnd => Some(isize::MAX),
            _ => None,
        };
        let mut command = Command::None;
        let old = std::mem::replace(&mut self.overlay, Overlay::Main);
        self.overlay = match old {
            Overlay::Main => {
                if key == Event::Escape {
                    if self.pane == Pane::Search || !self.query.text.is_empty() {
                        self.query = Field::new(String::new());
                        self.pane = Pane::Settings;
                        self.reconcile(rows);
                    } else {
                        command = Command::Close;
                    }
                } else if key == Event::Tab || key == Event::BackTab {
                    self.pane = match (self.pane, key == Event::Tab) {
                        (Pane::Settings, true) | (Pane::Categories, false) => Pane::Search,
                        (Pane::Search, true) | (Pane::Settings, false) => Pane::Categories,
                        _ => Pane::Settings,
                    };
                } else if self.pane == Pane::Search
                    && !(action && matches!(key, Event::Text(_)))
                    && self.query.handle(&key)
                {
                    self.reconcile(rows);
                    if let Some(exact) =
                        rows.iter()
                            .find(|row| row.id == self.query.text)
                            .or_else(|| {
                                rows.iter()
                                    .find(|row| exact_environment_name(row, &self.query.text))
                            })
                    {
                        self.selected = Some(exact.id.clone());
                    }
                } else if let Some(step) = step {
                    self.navigate(rows, step);
                } else if key == Event::Enter {
                    if self.pane == Pane::Categories {
                        self.pane = Pane::Settings;
                    } else {
                        self.pane = Pane::Settings;
                        if let Some(row) = self.selected(rows) {
                            return self.set_overlay(if row.writable {
                                self.open_edit(row, Scope::default_for(hooks.persistent()))
                            } else {
                                Overlay::Details
                            });
                        } else if let Some(add) = AddEntry::new(&self.category) {
                            return self.set_overlay(Overlay::Add(add));
                        }
                    }
                } else if key == Event::Text("n".into())
                    && self.pane != Pane::Search
                    && let Some(add) = AddEntry::new(&self.category)
                {
                    return self.set_overlay(Overlay::Add(add));
                } else if key == Event::Text("/".into()) {
                    command = Command::Search;
                } else if key == Event::Text("q".into()) {
                    command = Command::Close;
                } else if key == Event::Text("a".into()) {
                    return self.set_overlay(self.actions(
                        if self.pane == Pane::Settings {
                            self.selected(rows)
                        } else {
                            None
                        },
                        hooks.persistent(),
                    ));
                } else if key == Event::Text(" ".into()) && self.pane == Pane::Settings {
                    if let Some(row) = self.selected(rows)
                        && row.writable
                        && matches!(row.effective, Value::Bool(_))
                    {
                        let overlay = self.toggle(row, hooks);
                        return self.set_overlay(overlay);
                    }
                } else if key == Event::Text("?".into()) {
                    return self.set_overlay(Overlay::Help);
                }
                Overlay::Main
            }
            Overlay::Help => {
                if matches!(key, Event::Escape | Event::Enter) {
                    Overlay::Main
                } else {
                    Overlay::Help
                }
            }
            Overlay::Details => {
                if matches!(key, Event::Escape | Event::Enter) {
                    Overlay::Main
                } else if key == Event::Text("a".into()) {
                    self.actions(self.selected(rows), hooks.persistent())
                } else {
                    Overlay::Details
                }
            }
            Overlay::Actions {
                setting,
                actions,
                mut selected,
                expected,
            } => {
                if key == Event::Escape {
                    Overlay::Main
                } else if key == Event::Enter {
                    let action = actions[selected];
                    let row = setting
                        .as_ref()
                        .and_then(|id| rows.iter().find(|row| row.id == *id));
                    match (action, row) {
                        (Action::Save, Some(row)) => self.open_edit(row, Scope::Saved),
                        (Action::Try, Some(row)) => self.open_edit(row, Scope::Local),
                        (Action::SaveLocal, Some(row)) => {
                            if let Some(value) = row.local.clone()
                                && let Err(error) = self.commit(
                                    hooks,
                                    row,
                                    PreferenceEdit::Set(row.id.clone(), value, expected),
                                )
                            {
                                self.status = Some(error);
                            }
                            Overlay::Main
                        }
                        (Action::Reset, Some(row)) => {
                            if let Err(error) = self.commit(
                                hooks,
                                row,
                                PreferenceEdit::Reset(row.id.clone(), expected),
                            ) {
                                self.status = Some(error);
                            }
                            Overlay::Main
                        }
                        (Action::Follow, Some(row)) => {
                            if let Err(error) =
                                self.commit(hooks, row, PreferenceEdit::Follow(row.id.clone()))
                            {
                                self.status = Some(error);
                            }
                            Overlay::Main
                        }
                        (Action::Undo, _) => {
                            if let Err(error) = self.undo(hooks) {
                                self.status = Some(error);
                            }
                            Overlay::Main
                        }
                        (Action::Docs, Some(row)) => {
                            command = Command::Docs(row.id.clone());
                            Overlay::Main
                        }
                        (Action::EditRc, _) => {
                            command = Command::EditRc;
                            Overlay::Main
                        }
                        _ => Overlay::Main,
                    }
                } else {
                    if let Some(step) = step {
                        selected = move_index(selected, step, actions.len());
                    }
                    Overlay::Actions {
                        setting,
                        actions,
                        selected,
                        expected,
                    }
                }
            }
            Overlay::Edit(mut pending) => {
                if key == Event::Escape {
                    if let Input::Choices { query, .. } = &mut pending.input
                        && query.take().is_some()
                    {
                        Overlay::Edit(pending)
                    } else {
                        Overlay::Main
                    }
                } else if key == Event::Enter
                    || (key == Event::Text(" ".into()) && !pending.literal())
                {
                    self.submit(pending, hooks)
                } else {
                    if key == Event::Ctrl(b'l') {
                        if !pending.shared_only {
                            pending.scope = Scope::Local;
                            pending.error = None;
                        }
                    } else if key == Event::Ctrl(b'y') && matches!(pending.input, Input::Binding(_))
                    {
                        command = Command::SearchValue;
                    } else if key == Event::Ctrl(b't')
                        && pending.preview() == PreferencePreview::MenuRoute
                    {
                        command = Command::PreviewMenu;
                    } else if !(action && matches!(key, Event::Text(_))) && pending.field_key(&key)
                    {
                        pending.error = None;
                        pending.preview_result = None;
                    } else if let Some(step) = step.or(match key {
                        Event::Left => Some(-1),
                        Event::Right => Some(1),
                        _ => None,
                    }) {
                        pending.navigate(step);
                    } else if key == Event::Text("/".into())
                        && matches!(pending.input, Input::Choices { .. })
                    {
                        if hooks.has_preference_value_picker(pending.picker_context()) {
                            command = Command::SearchValue;
                        } else if let Input::Choices { query, .. } = &mut pending.input {
                            *query = Some(Field::new(String::new()));
                        }
                    }
                    Overlay::Edit(pending)
                }
            }
            Overlay::Add(add) => self.add_entry(add, &key, step, hooks),
            Overlay::Conflict {
                mut pending,
                latest,
                mut selected,
            } => {
                if key == Event::Escape {
                    Overlay::Edit(pending)
                } else if key == Event::Enter {
                    match selected {
                        0 => Overlay::Main,
                        1 => {
                            pending.expected = latest;
                            self.submit(pending, hooks)
                        }
                        2 if !pending.shared_only => {
                            pending.scope = Scope::Local;
                            self.submit(pending, hooks)
                        }
                        _ => Overlay::Edit(pending),
                    }
                } else {
                    if let Some(step) = step {
                        selected =
                            move_index(selected, step, if pending.shared_only { 3 } else { 4 });
                    }
                    Overlay::Conflict {
                        pending,
                        latest,
                        selected,
                    }
                }
            }
        };
        command
    }

    fn set_overlay(&mut self, overlay: Overlay) -> Command {
        self.overlay = overlay;
        Command::None
    }
}

fn start_row<'a>(rows: &'a [PreferenceRow], id: &str) -> Option<&'a PreferenceRow> {
    rows.iter()
        .find(|row| row.id == id)
        .or_else(|| rows.iter().find(|row| row.id.eq_ignore_ascii_case(id)))
}

fn exact_environment_name(row: &PreferenceRow, name: &str) -> bool {
    row.group == "environment" && row.legacy.split(" / ").any(|variable| variable == name)
}

fn move_index(current: usize, step: isize, count: usize) -> usize {
    current
        .saturating_add_signed(step)
        .min(count.saturating_sub(1))
}

fn value_label(value: &Value) -> String {
    match value {
        Value::Bool(true) => "[x] On".into(),
        Value::Bool(false) => "[ ] Off".into(),
        Value::String(text) if text.is_empty() => "\"\"".into(),
        Value::String(text) | Value::Number(text) => text.clone(),
        Value::Dict(fields) if matches!(fields.as_slice(), [(key, Value::Bool(true))] if key == "inherit") => {
            "Inherited".into()
        }
        Value::Dict(fields) if matches!(fields.as_slice(), [(key, Value::Bool(true))] if key == "remove") => {
            "Removed".into()
        }
        Value::Dict(_) if matches!(record_field(value, "command"), Some(Value::Vector(_))) => {
            let Some(Value::Vector(words)) = record_field(value, "command") else {
                unreachable!()
            };
            let command = words
                .iter()
                .map(|word| match word {
                    Value::String(text)
                        if !text.is_empty() && !text.chars().any(char::is_whitespace) =>
                    {
                        text.clone()
                    }
                    _ => data::encode("rcrs", word).unwrap_or_else(|_| format!("{word:?}")),
                })
                .collect::<Vec<_>>()
                .join(" ");
            if record_field(value, "chord") == Some(&Value::Bool(true)) {
                format!("{command} [chord]")
            } else {
                command
            }
        }
        _ => data::encode("rcrs", value).unwrap_or_else(|_| format!("{value:?}")),
    }
}

fn choice_label(control: PreferenceControl, value: &Value) -> String {
    if let PreferenceControl::Choice {
        empty_label: Some(label),
        ..
    } = control
        && matches!(value, Value::String(name) if name.is_empty())
    {
        label.into()
    } else {
        value_label(value)
    }
}

fn category_label(group: &str) -> &str {
    match group {
        "bindings" => "Key bindings",
        "abbreviations" => "Abbreviations",
        _ => group,
    }
}

fn optional(value: &Option<Value>) -> String {
    value.as_ref().map_or_else(|| "(none)".into(), value_label)
}

fn source(row: &PreferenceRow) -> &'static str {
    if row.pending.is_some() {
        "Pending"
    } else if !row.writable && row.shared_only {
        "Shared only"
    } else if !row.writable {
        "Launch only"
    } else if row.local.is_some() {
        "Local"
    } else if row.saved.is_some() {
        "Saved"
    } else {
        "Startup"
    }
}

fn fit(text: &str, width: usize) -> String {
    let mut output = String::new();
    let mut room = width;
    for grapheme in text.graphemes(true) {
        let size = grapheme.width();
        if size > room {
            break;
        }
        output.push_str(grapheme);
        room -= size;
    }
    output
}

fn marked(label: &str, exists: bool) -> String {
    format!("{} {label}", if exists { ">" } else { " " })
}

fn window(selected: usize, count: usize, room: usize) -> std::ops::Range<usize> {
    let size = room.min(count);
    let start = selected.saturating_sub(size / 2).min(count - size);
    start..start + size
}

fn command_word_label(index: usize) -> String {
    if index == 0 {
        "Command".into()
    } else {
        format!("Arg {index}")
    }
}

fn prompt_word_label(index: usize) -> String {
    match index {
        0 => "Primary".into(),
        1 => "Continuation".into(),
        _ => format!("Word {}", index + 1),
    }
}

fn directory_word_label(index: usize) -> String {
    format!("Directory {}", index + 1)
}

fn environment_word_label(index: usize) -> String {
    format!("Word {}", index + 1)
}

fn selected_list(
    rows: &mut Vec<String>,
    options: &[String],
    selected: usize,
    room: usize,
) -> usize {
    let start = rows.len();
    for index in window(selected, options.len(), room) {
        rows.push(marked(&options[index], index == selected));
    }
    start + selected.saturating_sub(window(selected, options.len(), room).start)
}

fn append_wrapped(rows: &mut Vec<String>, text: &str, columns: usize, limit: usize) {
    for line in text.lines() {
        let mut current = String::new();
        for word in line.split_whitespace() {
            if !current.is_empty() && current.width() + word.width() + 1 > columns {
                rows.push(std::mem::take(&mut current));
                if rows.len() >= limit {
                    return;
                }
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
        if rows.len() < limit {
            rows.push(current);
        }
        if rows.len() >= limit {
            return;
        }
    }
}

struct Shortcuts {
    keys: std::collections::HashMap<EditorAction, Vec<String>>,
}

impl Shortcuts {
    fn new(hooks: &dyn PreferencesHooks) -> Self {
        Self {
            keys: hooks
                .bindings()
                .borrow()
                .action_keys(BindingMap::PreferencesBrowser, |words| {
                    hooks.binding_action(words)
                }),
        }
    }

    fn hint(&self, action: EditorAction, preferred: &str, label: &str) -> String {
        let Some(keys) = self.keys.get(&action) else {
            return String::new();
        };
        let key = keys
            .iter()
            .find(|key| *key == preferred)
            .or_else(|| keys.first())
            .map_or("", String::as_str);
        format!("{key} {label}")
    }
}

fn frame(
    browser: &Browser,
    preferences: &[PreferenceRow],
    hooks: &mut dyn PreferencesHooks,
    viewport: (usize, usize),
) -> Frame {
    use EditorAction::*;
    let (columns, height) = viewport;
    let shortcuts = Shortcuts::new(hooks);
    let enter = shortcuts.hint(BrowserAccept, "enter", "Accept");
    let back = shortcuts.hint(Cancel, "escape", "Back");
    let search = shortcuts.hint(BrowserSearch, "/", "Search");
    let actions = shortcuts.hint(PreferencesActions, "a", "Actions");
    let add = shortcuts.hint(PreferencesAdd, "n", "Add");
    let pane = shortcuts.hint(PreferencesNextPane, "tab", "Pane");
    let help = shortcuts.hint(PreferencesHelp, "?", "Help");
    let scope = if hooks.persistent() {
        "Shared"
    } else {
        "This terminal only"
    };
    let mut lines = Vec::new();
    let cursor;
    let mut theme_preview = None;
    let mut color_samples = Vec::new();
    match &browser.overlay {
        Overlay::Main => {
            let enter = shortcuts.hint(
                BrowserAccept,
                "enter",
                if browser.pane == Pane::Categories {
                    "Open category"
                } else if browser
                    .selected(preferences)
                    .is_some_and(|row| !row.writable)
                {
                    "Details"
                } else {
                    "Edit"
                },
            );
            lines.push(format!("Preferences · {scope}"));
            let search_prefix = if browser.pane == Pane::Search {
                "> Search: "
            } else {
                "  Search: "
            };
            let (heading, column) = browser.query.render(search_prefix, columns);
            lines.push(heading);
            let sidebar = columns >= 72;
            let categories = Browser::categories(preferences);
            let category = browser.category.as_str();
            let category_index = categories
                .iter()
                .position(|group| *group == category)
                .unwrap_or_default();
            let category_focus = browser.pane == Pane::Categories;
            if !sidebar {
                lines.push(format!(
                    "{} Category: {}",
                    if category_focus { ">" } else { " " },
                    if browser.query.text.is_empty() {
                        category_label(category)
                    } else {
                        "All (search)"
                    }
                ));
            }
            let header_size = lines.len();
            let add_hint = if matches!(category, "bindings" | "abbreviations" | "environment") {
                format!("  {add}")
            } else {
                String::new()
            };
            let footer = format!("{search}  {pane}  {enter}{add_hint}  {actions}  {help}  {back}");
            let footer_size = if columns < 66 { 2 } else { 1 };
            let detail_size = if height >= 16 {
                6
            } else if height >= 10 {
                2
            } else {
                0
            };
            let status = browser.status.clone().or_else(|| hooks.diagnostic());
            let available = height
                .saturating_sub(
                    header_size + footer_size + detail_size + usize::from(status.is_some()),
                )
                .max(1);
            let matched = browser.matches(preferences);
            let selected = matched
                .iter()
                .position(|row| browser.selected.as_deref() == Some(&row.id))
                .unwrap_or_default();
            let visible = window(selected, matched.len(), available);
            let category_window = window(category_index, categories.len(), available);
            let sidebar_width = if sidebar { 16 } else { 0 };
            let row_width = columns.saturating_sub(sidebar_width);
            let slots = if sidebar {
                visible.len().max(category_window.len())
            } else {
                visible.len().max(1)
            };
            for line in 0..slots {
                let left = if sidebar {
                    let category =
                        category_window
                            .clone()
                            .nth(line)
                            .map_or(String::new(), |index| {
                                let prefix = if index == category_index {
                                    if category_focus { "> " } else { "* " }
                                } else {
                                    "  "
                                };
                                format!("{prefix}{}", category_label(categories[index]))
                            });
                    let mut label = fit(&category, sidebar_width - 1);
                    label.push_str(&" ".repeat(sidebar_width.saturating_sub(label.width())));
                    label
                } else {
                    String::new()
                };
                let right = if let Some(index) = visible.clone().nth(line) {
                    let row = matched[index];
                    let value = value_label(&row.effective);
                    let label = if browser.query.text.is_empty() && category != "All" {
                        row.label.clone()
                    } else if row_width < 56 {
                        format!("{} ({})", row.label, row.group)
                    } else {
                        format!("{} / {}", row.group, row.label)
                    };
                    let suffix = if columns >= 90 {
                        format!("{value}  [{}]", source(row))
                    } else if row.pending.is_some() {
                        format!("! {value}")
                    } else if row.local.is_some() {
                        format!("* {value}")
                    } else {
                        value
                    };
                    let suffix_size = suffix.width().min(row_width.saturating_sub(4) / 2);
                    let label_room = row_width.saturating_sub(suffix_size + 3);
                    let label = fit(&label, label_room);
                    let pad = label_room.saturating_sub(label.width());
                    format!(
                        "{} {label}{} {}",
                        if index == selected { ">" } else { " " },
                        " ".repeat(pad),
                        fit(&suffix, suffix_size)
                    )
                } else if matched.is_empty() && line == 0 {
                    if matches!(category, "bindings" | "abbreviations" | "environment")
                        && browser.query.text.is_empty()
                    {
                        format!("No entries · {add}")
                    } else {
                        "No matches · Edit search".into()
                    }
                } else {
                    String::new()
                };
                lines.push(format!("{left}{right}"));
            }
            if browser.pane == Pane::Search {
                cursor = (1, column);
            } else if category_focus {
                cursor = if sidebar {
                    (
                        header_size + category_index.saturating_sub(category_window.start),
                        0,
                    )
                } else {
                    (2, 0)
                };
            } else {
                cursor = (
                    header_size + selected.saturating_sub(visible.start),
                    sidebar_width,
                );
            }
            if let Some(row) = browser.selected(preferences)
                && detail_size > 0
            {
                let limit = lines.len() + detail_size;
                lines.push(format!("{} · {} · {}", source(row), row.label, row.id));
                lines.push(format!(
                    "Saved: {}   Startup: {}",
                    optional(&row.saved),
                    value_label(&row.startup)
                ));
                if detail_size > 2 {
                    if let Some(local) = &row.local {
                        lines.push(format!("Local: {}", value_label(local)));
                    }
                    if let Some(pending) = &row.pending {
                        lines.push(format!("Pending: {pending}"));
                    }
                    if lines.len() < limit {
                        append_wrapped(&mut lines, &row.description, columns, limit);
                    }
                    if lines.len() < limit && !row.legacy.is_empty() {
                        lines.push(format!("{} · {}", row.legacy, row.timing));
                    }
                }
                lines.truncate(limit);
            }
            if let Some(status) = status {
                lines.push(status);
            }
            if columns < 66 {
                lines.push(format!("{search}  {pane}  {enter}{add_hint}"));
                lines.push(format!("{actions}  {help}  {back}"));
            } else {
                lines.push(footer);
            }
        }
        Overlay::Actions {
            setting,
            actions,
            selected,
            ..
        } => {
            let row = setting
                .as_ref()
                .and_then(|id| preferences.iter().find(|row| row.id == *id));
            lines.push(format!(
                "Preferences / {}",
                row.map_or("Actions", |row| &row.label)
            ));
            let options = actions
                .iter()
                .map(|action| {
                    if matches!(action, Action::Reset) {
                        row.map_or_else(
                            || action.label().into(),
                            |row| format!("{} → {}", action.label(), value_label(&row.startup)),
                        )
                    } else {
                        action.label().into()
                    }
                })
                .collect::<Vec<_>>();
            let position = selected_list(&mut lines, &options, *selected, height.saturating_sub(2));
            lines.push(format!("{enter}  {back}"));
            cursor = (position, 0);
        }
        Overlay::Edit(pending) => {
            let enter = shortcuts.hint(
                BrowserAccept,
                "enter",
                if pending.scope == Scope::Saved {
                    "Save"
                } else {
                    "Apply"
                },
            );
            let row = preferences.iter().find(|row| row.id == pending.id);
            lines.push(format!(
                "Preferences / {}",
                row.map_or(pending.id.as_str(), |row| &row.label)
            ));
            lines.push(pending.scope.label().into());
            if let Some(row) = row {
                lines.push(format!(
                    "Current ({}): {}   Saved: {}",
                    source(row),
                    value_label(&row.effective),
                    optional(&row.saved)
                ));
                if matches!(
                    pending.input,
                    Input::Binding(_) | Input::Abbreviation { .. } | Input::Words { .. }
                ) {
                    lines.push(format!("Startup: {}", value_label(&row.startup)));
                }
            }
            let error_rows =
                usize::from(pending.error.is_some() || pending.preview_result.is_some());
            let choice_editor = matches!(pending.input, Input::Choices { .. });
            let preview = if pending.preview() == PreferencePreview::MenuRoute {
                shortcuts.hint(PreferencesPreview, "ctrl-t", "Preview")
            } else {
                String::new()
            };
            let preview_hint = if preview.is_empty() {
                String::new()
            } else {
                format!("  {preview}")
            };
            let narrow_choices =
                choice_editor && columns < if preview.is_empty() { 90 } else { 110 };
            let footer_rows = 1 + usize::from(narrow_choices);
            match &pending.input {
                Input::Binding(binding) => {
                    lines.push(if binding.inherit {
                        "Revert to inherited binding (preset or legacy)".into()
                    } else {
                        format!("Chord: {}", if binding.chord { "On" } else { "Off" })
                    });
                    if binding.inherit {
                        cursor = (lines.len() - 1, 0);
                    } else {
                        let room = height.saturating_sub(lines.len() + error_rows + 4);
                        cursor = binding
                            .list
                            .render(&mut lines, columns, room, command_word_label);
                    }
                    lines.push("Ctrl-Y Editor action   Ctrl-T Chord   Ctrl-R Inherit".into());
                    lines.push("Tab/↑/↓ Word   Ctrl-O Add   Ctrl-K Remove".into());
                    lines.push("Ctrl-B/F Move word".into());
                }
                Input::Words { list, inherit } => {
                    let word_kind = match pending.control {
                        PreferenceControl::Words { kind, .. } => kind,
                        _ => PreferenceWordKind::Environment,
                    };
                    if *inherit {
                        cursor = (lines.len(), 0);
                        lines.push(match word_kind {
                            PreferenceWordKind::Command => "Use EDITOR or vi".into(),
                            PreferenceWordKind::Environment => "Unset this variable".into(),
                            PreferenceWordKind::Directories => {
                                "Use passive completion only (no trusted directories)".into()
                            }
                            PreferenceWordKind::Prompt => {
                                "Use dialect default prompt strings".into()
                            }
                        });
                    } else {
                        let room = height.saturating_sub(
                            lines.len() + error_rows + 3 + usize::from(list.escaped),
                        );
                        let label: fn(usize) -> String = match word_kind {
                            PreferenceWordKind::Command => command_word_label,
                            PreferenceWordKind::Environment => environment_word_label,
                            PreferenceWordKind::Directories => directory_word_label,
                            PreferenceWordKind::Prompt => prompt_word_label,
                        };
                        cursor = list.render(&mut lines, columns, room, label);
                    }
                    if list.escaped && !*inherit {
                        lines.push("Use \\t, \\n, \\r, \\u0000, or literal characters.".into());
                    }
                    lines.push("Tab/↑/↓ Word   Ctrl-O Add   Ctrl-K Remove".into());
                    lines.push(format!(
                        "Ctrl-B/F Move word   Ctrl-R {}   Ctrl-U Clear field",
                        if word_kind == PreferenceWordKind::Environment {
                            "Unset"
                        } else {
                            "Inherit"
                        }
                    ));
                }
                Input::Abbreviation { expansion, remove } => {
                    if *remove {
                        cursor = (lines.len(), 0);
                        lines.push("Remove this abbreviation".into());
                    } else {
                        let (text, column) = expansion.render("Expansion: ", columns);
                        cursor = (lines.len(), column);
                        lines.push(text);
                    }
                    lines.push("Ctrl-U Clear   Ctrl-R Remove / Edit".into());
                }
                Input::Text(field) => {
                    let (text, column) = field.render("Value: ", columns);
                    cursor = (lines.len(), column);
                    lines.push(text);
                    if let Some(hint) = pending.hint() {
                        lines.push(hint.into());
                    }
                    if height > 8 {
                        lines.push("Ctrl-U Clear   Left/Right Move".into());
                    }
                }
                Input::Choices {
                    values,
                    selected,
                    query,
                } => {
                    if let Some(hint) = pending.hint()
                        && height >= 10
                    {
                        lines.push(hint.into());
                    }
                    let query_cursor = query.as_ref().map(|field| {
                        let (heading, column) = field.render("Search: ", columns);
                        let line = lines.len();
                        lines.push(heading);
                        (line, column)
                    });
                    if matches!(
                        pending.preview(),
                        PreferencePreview::Theme | PreferencePreview::Color
                    ) && let Ok(value) = pending.value()
                    {
                        theme_preview = hooks.theme_preview(&pending.id, &value, viewport);
                        if pending.preview() == PreferencePreview::Color {
                            color_samples = hooks.color_preview_samples(&value);
                        }
                    }
                    let preview_budget =
                        height.saturating_sub(lines.len() + error_rows + footer_rows + 1);
                    if preview_budget < 2 {
                        theme_preview = None;
                    }
                    let prompt_room = if theme_preview.is_some() { 2 } else { 0 };
                    color_samples.truncate(preview_budget.saturating_sub(prompt_room));
                    let preview_room = prompt_room + color_samples.len();
                    let matches = Pending::choices(pending.control, values, query);
                    let selected_index = matches
                        .iter()
                        .position(|index| index == selected)
                        .unwrap_or_default();
                    let options = matches
                        .iter()
                        .map(|index| choice_label(pending.control, &values[*index]))
                        .collect::<Vec<_>>();
                    let room = height
                        .saturating_sub(lines.len() + error_rows + preview_room + footer_rows)
                        .max(1);
                    if options.is_empty() {
                        lines.push("No matches".into());
                        cursor = query_cursor.unwrap_or((lines.len() - 1, 0));
                    } else {
                        let position = selected_list(&mut lines, &options, selected_index, room);
                        cursor = query_cursor.unwrap_or((position, 0));
                    }
                }
            }
            if let Some(error) = &pending.error {
                lines.push(error.clone());
            } else if let Some(result) = &pending.preview_result {
                lines.push(result.clone());
            }
            let local = if pending.scope == Scope::Saved && !pending.shared_only {
                "  Ctrl-L Local"
            } else {
                ""
            };
            if narrow_choices {
                lines.push(format!("↑/↓ Choose  {search}{preview_hint}"));
                lines.push(format!("{enter}  {back}{local}"));
            } else if choice_editor {
                lines.push(format!(
                    "↑/↓ Choose  {search}{preview_hint}  {enter}  {back}{local}"
                ));
            } else if matches!(
                pending.input,
                Input::Binding(_) | Input::Abbreviation { .. } | Input::Words { .. }
            ) {
                lines.push(format!(
                    "Enter {}  Escape Back{local}",
                    if pending.scope == Scope::Saved {
                        "Save"
                    } else {
                        "Apply"
                    }
                ));
            } else {
                lines.push(format!("{enter}  {back}{local}"));
            }
        }
        Overlay::Add(add) => match add {
            AddEntry::Map { selected } => {
                lines.push("Add a key binding · Choose keymap".into());
                let options = BindingMap::ALL.map(|map| map.name().to_owned());
                let position =
                    selected_list(&mut lines, &options, *selected, height.saturating_sub(2));
                cursor = (position, 0);
                lines.push("Enter Capture keys   Ctrl-T Type keys   Escape Back".into());
            }
            AddEntry::Capture { map, keys, error } => {
                lines.push(format!("Add a key binding · {}", map.name()));
                lines.push("Press the key or sequence to bind.".into());
                cursor = (lines.len(), 0);
                lines.push(format!("Keys: {}", keys.join(" ")));
                if let Some(error) = error {
                    lines.push(error.clone());
                }
                lines.push("Ctrl-G Finish   Escape Back   Ctrl-C Close   Ctrl-Z Suspend".into());
            }
            AddEntry::KeySpelling { map, field, error } => {
                lines.push(format!("Add a key binding · {}", map.name()));
                let (text, column) = field.render("Keys: ", columns);
                cursor = (lines.len(), column);
                lines.push(text);
                lines.push("Key names separated by spaces, e.g. ctrl-x ctrl-e".into());
                if let Some(error) = error {
                    lines.push(error.clone());
                }
                lines.push("Enter Continue   Escape Back".into());
            }
            AddEntry::Abbreviation { field, error } => {
                lines.push("Add an abbreviation".into());
                let (text, column) = field.render("Trigger: ", columns);
                cursor = (lines.len(), column);
                lines.push(text);
                if let Some(error) = error {
                    lines.push(error.clone());
                }
                lines.push("Enter Continue   Escape Back".into());
            }
            AddEntry::Environment { field, error } => {
                lines.push("Add an environment variable".into());
                let (text, column) = field.render("Name: ", columns);
                cursor = (lines.len(), column);
                lines.push(text);
                if let Some(error) = error {
                    lines.push(error.clone());
                }
                lines.push("Enter Continue   Escape Back".into());
            }
        },
        Overlay::Conflict {
            pending,
            latest,
            selected,
        } => {
            lines.push(format!("{} changed in another terminal", pending.id));
            lines.push(format!(
                "When editing began: {}",
                optional(&pending.expected)
            ));
            lines.push(format!("Saved now: {}", optional(latest)));
            lines.push(format!(
                "Your edit: {}",
                pending
                    .value()
                    .as_ref()
                    .map_or_else(|_| "(invalid)".into(), value_label)
            ));
            let mut options = vec!["Keep latest".into(), "Save my choice".into()];
            if !pending.shared_only {
                options.push("Use my choice in this terminal".into());
            }
            options.push("Back to editing".into());
            let position = selected_list(&mut lines, &options, *selected, height.saturating_sub(5));
            lines.push(format!("{enter}  {back}"));
            cursor = (position, 0);
        }
        Overlay::Help => {
            lines.push("Preferences navigation".into());
            lines.push(format!("{search} across all categories"));
            lines.push(format!("{pane} Switch between rows, search, categories"));
            lines.push("Up/Down or Ctrl-P/N Move".into());
            lines.push(format!("{enter} Edit or toggle a preference"));
            lines.push(format!("{actions} Scope, reset, undo and documentation"));
            lines.push(format!(
                "{add} Add a binding, abbreviation, or environment variable in its category"
            ));
            lines.push("Ctrl-C Close   Ctrl-Z Suspend".into());
            lines.push(format!("{back}   {help}"));
            cursor = (0, 0);
        }
        Overlay::Details => {
            if let Some(row) = browser.selected(preferences) {
                lines.push(format!("{} / {}", row.group, row.label));
                lines.push(row.id.clone());
                lines.push(format!("{} · {}", source(row), row.timing));
                lines.push(format!("Effective: {}", value_label(&row.effective)));
                lines.push(format!("Saved: {}", optional(&row.saved)));
                lines.push(format!("Startup: {}", value_label(&row.startup)));
                if !row.legacy.is_empty() {
                    lines.push(row.legacy.clone());
                }
                append_wrapped(
                    &mut lines,
                    &row.description,
                    columns,
                    height.saturating_sub(1),
                );
            }
            lines.push(format!("{actions}  {back}"));
            cursor = (0, 0);
        }
    }
    let mut frame = Frame::preferences_rows(
        lines,
        cursor,
        theme_preview.as_ref(),
        &color_samples,
        viewport,
    );
    if !matches!(browser.overlay, Overlay::Help)
        && let Some(style) = hooks.preference_style("completion_selected")
    {
        frame.style_browser_row(cursor.0, &style);
    }
    frame
}

fn action_key(action: EditorAction) -> Option<Event> {
    use EditorAction::*;
    Some(match action {
        BrowserNext => Event::Down,
        BrowserPrevious => Event::Up,
        BrowserFirst => Event::Home,
        BrowserLast => Event::LineEnd,
        BrowserAccept => Event::Enter,
        BrowserSearch => Event::Text("/".into()),
        SearchBackwardDelete => Event::Backspace,
        Cancel => Event::Escape,
        PreferencesActions => Event::Text("a".into()),
        PreferencesAdd => Event::Text("n".into()),
        PreferencesPreview => Event::Ctrl(b't'),
        PreferencesNextPane => Event::Tab,
        PreferencesPreviousPane => Event::BackTab,
        PreferencesToggle => Event::Text(" ".into()),
        PreferencesHelp => Event::Text("?".into()),
        PreferencesClose => Event::Text("q".into()),
        _ => return None,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{BindingRun, Bindings, DEFAULT_CHORD_TIMEOUT};
    use std::{cell::RefCell, ffi::OsString, time::Duration};

    fn row(id: &str, label: &str, value: Value) -> PreferenceRow {
        PreferenceRow {
            id: id.into(),
            group: "Editor".into(),
            label: label.into(),
            description: String::new(),
            effective: value.clone(),
            saved: None,
            local: None,
            startup: value,
            choices: Vec::new(),
            writable: true,
            shared_only: false,
            pending: None,
            legacy: String::new(),
            timing: "Live".into(),
            control: PreferenceControl::Text {
                value_kind: PreferenceTextKind::String,
                hint: None,
            },
        }
    }

    fn render_text(
        browser: &Browser,
        rows: &[PreferenceRow],
        hooks: &mut dyn PreferencesHooks,
        viewport: (usize, usize),
    ) -> String {
        let mut output = Vec::new();
        Display::default()
            .draw(&mut output, frame(browser, rows, hooks, viewport))
            .unwrap();
        String::from_utf8(output).unwrap()
    }

    #[derive(Default)]
    struct TestHooks {
        rows: Vec<PreferenceRow>,
        edits: Vec<PreferenceEdit>,
        bindings: RefCell<Bindings>,
        picker_result: Option<io::Result<Option<String>>>,
        picker_context: Option<String>,
        preview_reply: Option<io::Result<Option<String>>>,
        preview_request: Option<(String, Value)>,
    }

    impl BrowserHooks for TestHooks {
        fn bindings(&self) -> &RefCell<Bindings> {
            &self.bindings
        }
        fn chord_timeout(&self) -> Duration {
            DEFAULT_CHORD_TIMEOUT
        }
        fn binding_action(&self, _: &[OsString]) -> Option<EditorAction> {
            None
        }
        fn run_binding(&mut self, _: &[OsString], _: BindingMap) -> io::Result<BindingRun> {
            Ok(BindingRun::default())
        }
    }

    impl PreferencesHooks for TestHooks {
        fn rows(&mut self) -> Vec<PreferenceRow> {
            self.rows.clone()
        }
        fn edit(&mut self, edit: PreferenceEdit) -> Result<(), String> {
            self.edits.push(edit);
            Ok(())
        }
        fn persistent(&self) -> bool {
            true
        }
        fn has_preference_value_picker(&self, _: &str) -> bool {
            self.picker_result.is_some()
        }
        fn choose_preference_value(
            &mut self,
            context: &str,
            _: Vec<Choice>,
            _: &str,
        ) -> io::Result<Option<String>> {
            self.picker_context = Some(context.into());
            self.picker_result.take().unwrap()
        }
        fn preview_menu(&mut self, id: &str, value: &Value) -> io::Result<Option<String>> {
            self.preview_request = Some((id.into(), value.clone()));
            self.preview_reply.take().unwrap()
        }
    }

    #[test]
    fn selection_is_stable_when_rows_reorder_and_search_uses_metadata() {
        let first = row("editor.keymap", "Editing style", Value::String("vi".into()));
        let second = row(
            "editor.prefix-hints",
            "Automatic prefix hints",
            Value::Bool(false),
        );
        let mut browser = Browser::new(&[first.clone(), second.clone()], Some("editor.keymap"));
        browser.reconcile(&[second.clone(), first.clone()]);
        assert_eq!(browser.selected.as_deref(), Some("editor.keymap"));
        browser.query = Field::new("vi editor.keymap".into());
        browser.reconcile(&[second, first]);
        assert_eq!(browser.selected.as_deref(), Some("editor.keymap"));
    }

    #[test]
    fn route_preview_uses_highlighted_frontend_and_keeps_pending_edit_private() {
        let id = "menu.route.completion.git.branch";
        let stock = Value::String("stock".into());
        let finder = Value::String("finder".into());
        let mut setting = row(id, "Git branches", stock.clone());
        setting.saved = Some(stock.clone());
        setting.choices = vec![stock.clone(), finder.clone()];
        setting.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.menu",
            empty_label: None,
            preview: PreferencePreview::MenuRoute,
            hint: None,
        };
        let rows = vec![setting];
        let mut hooks = TestHooks {
            rows: rows.clone(),
            preview_reply: Some(Ok(Some("main".into()))),
            ..TestHooks::default()
        };
        let mut browser = Browser::new(&rows, None);
        browser.reveal(id, &rows, true);
        browser.handle(Event::Down, &rows, &mut hooks, false);
        assert!(matches!(
            browser.handle(Event::Ctrl(b't'), &rows, &mut hooks, true),
            Command::PreviewMenu
        ));
        let Overlay::Edit(pending) = &mut browser.overlay else {
            panic!("expected menu route editor")
        };
        pending.preview_menu(&mut hooks);
        assert_eq!(hooks.preview_request, Some((id.into(), finder.clone())));
        assert_eq!(pending.value().unwrap(), finder);
        assert_eq!(pending.expected, Some(stock.clone()));
        assert!(pending.preview_result.as_deref().unwrap().contains("main"));
        assert!(hooks.edits.is_empty());
        hooks.preview_reply = Some(Err(io::Error::other("renderer failed")));
        pending.preview_menu(&mut hooks);
        assert!(
            pending
                .error
                .as_deref()
                .unwrap()
                .contains("renderer failed")
        );
        assert_eq!(pending.value().unwrap(), finder);
        hooks.preview_reply = Some(Ok(None));
        pending.preview_menu(&mut hooks);
        assert!(pending.preview_result.is_none());
        assert!(hooks.edits.is_empty());
        browser.handle(Event::Enter, &rows, &mut hooks, false);
        assert!(
            matches!(&hooks.edits[..], [PreferenceEdit::Set(key, value, Some(expected))] if key == id && *value == finder && *expected == stock)
        );
    }

    #[test]
    fn numeric_edit_is_private_until_confirm_and_retains_input_on_conflict() {
        let mut original = row(
            "editor.chord-timeout",
            "Chord timeout",
            Value::Number("120".into()),
        );
        original.control = PreferenceControl::Text {
            value_kind: PreferenceTextKind::Number,
            hint: Some("milliseconds · positive integer"),
        };
        let mut hooks = TestHooks {
            rows: vec![original.clone()],
            ..TestHooks::default()
        };
        let mut browser = Browser::new(&hooks.rows, None);
        browser.overlay = browser.open_edit(&original, Scope::Saved);
        for event in [Event::Ctrl(b'u'), Event::Text("250".into())] {
            browser.handle(event, std::slice::from_ref(&original), &mut hooks, false);
        }
        assert!(hooks.edits.is_empty());
        hooks.rows[0].saved = Some(Value::Number("500".into()));
        let rows = hooks.rows.clone();
        browser.handle(Event::Enter, &rows, &mut hooks, false);
        let Overlay::Conflict {
            pending, latest, ..
        } = &browser.overlay
        else {
            panic!("expected conflict")
        };
        assert_eq!(pending.value().unwrap(), Value::Number("250".into()));
        assert_eq!(*latest, Some(Value::Number("500".into())));
        assert!(hooks.edits.is_empty());
        browser.handle(Event::Down, &rows, &mut hooks, false);
        browser.handle(Event::Down, &rows, &mut hooks, false);
        browser.handle(Event::Enter, &rows, &mut hooks, false);
        assert!(
            matches!(&hooks.edits[..], [PreferenceEdit::Try(_, value)] if *value == Value::Number("250".into()))
        );
    }

    #[test]
    fn search_text_does_not_invoke_navigation_shortcuts() {
        let mut hooks = TestHooks::default();
        let mut browser = Browser::new(&[], None);
        browser.pane = Pane::Search;
        for key in ["j", "q", "a", "?"] {
            assert!(matches!(
                browser.handle(Event::Text(key.into()), &[], &mut hooks, false),
                Command::None
            ));
        }
        assert_eq!(browser.query.text, "jqa?");
        browser.handle(Event::Enter, &[], &mut hooks, false);
        assert!(browser.pane == Pane::Settings);
        assert!(matches!(
            browser.handle(Event::Text("q".into()), &[], &mut hooks, false),
            Command::Close
        ));
    }

    #[test]
    fn accepting_a_search_result_immediately_opens_its_value_editor() {
        let mut setting = row(
            "editor.keymap",
            "Editing style",
            Value::String("emacs".into()),
        );
        setting.choices = vec![Value::String("emacs".into()), Value::String("vi".into())];
        setting.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.enum",
            empty_label: None,
            preview: PreferencePreview::None,
            hint: None,
        };
        let rows = vec![setting];
        let mut hooks = TestHooks {
            rows: rows.clone(),
            ..TestHooks::default()
        };
        let mut browser = Browser::new(&rows, None);
        browser.pane = Pane::Search;
        browser.handle(Event::Text("keymap".into()), &rows, &mut hooks, false);
        browser.handle(Event::Enter, &rows, &mut hooks, false);
        assert!(
            matches!(&browser.overlay, Overlay::Edit(pending) if pending.id == "editor.keymap")
        );
        assert!(hooks.edits.is_empty());
        browser.handle(Event::Right, &rows, &mut hooks, false);
        browser.handle(Event::Enter, &rows, &mut hooks, false);
        assert!(
            matches!(&hooks.edits[..], [PreferenceEdit::Set(id, value, None)] if id == "editor.keymap" && *value == Value::String("vi".into()))
        );
    }

    #[test]
    fn programmable_picker_selection_opens_editor_without_saving() {
        let mut private_row = row("history.private", "Private history", Value::Bool(false));
        private_row.control = PreferenceControl::Bool { hint: None };
        let rows = vec![private_row];
        let mut hooks = TestHooks {
            rows: rows.clone(),
            ..TestHooks::default()
        };
        let mut browser = Browser::new(&rows, None);
        browser.reveal("history.private", &rows, true);
        assert!(
            matches!(&browser.overlay, Overlay::Edit(pending) if pending.id == "history.private")
        );
        assert!(hooks.edits.is_empty());
        browser.handle(Event::Down, &rows, &mut hooks, false);
        browser.handle(Event::Text(" ".into()), &rows, &mut hooks, true);
        assert!(
            matches!(&hooks.edits[..], [PreferenceEdit::Set(id, Value::Bool(true), None)] if id == "history.private")
        );
    }

    #[test]
    fn programmable_value_picker_returns_to_editor_before_saving() {
        for (id, original, selected, context, control) in [
            (
                "appearance.theme",
                Value::String("rc".into()),
                Value::String("starship".into()),
                "picker.preferences.theme",
                PreferenceControl::Choice {
                    picker_context: "picker.preferences.theme",
                    empty_label: None,
                    preview: PreferencePreview::Theme,
                    hint: None,
                },
            ),
            (
                "history.private",
                Value::Bool(false),
                Value::Bool(true),
                "picker.preferences.enum",
                PreferenceControl::Bool { hint: None },
            ),
            (
                "menu.route.picker.preferences.settings",
                Value::String("stock".into()),
                Value::Dict(vec![("inherit".into(), Value::Bool(true))]),
                "picker.preferences.menu",
                PreferenceControl::Choice {
                    picker_context: "picker.preferences.menu",
                    empty_label: None,
                    preview: PreferencePreview::MenuRoute,
                    hint: None,
                },
            ),
            (
                "picker.provider",
                Value::String(String::new()),
                Value::String("pick-custom".into()),
                "picker.preferences.provider",
                PreferenceControl::Choice {
                    picker_context: "picker.preferences.provider",
                    empty_label: Some("None (require explicit provider)"),
                    preview: PreferencePreview::None,
                    hint: None,
                },
            ),
        ] {
            let mut setting = row(id, "Preference", original.clone());
            setting.choices = vec![original, selected.clone()];
            setting.control = control;
            let rows = vec![setting];
            let mut hooks = TestHooks {
                rows: rows.clone(),
                picker_result: Some(Ok(Some("1".into()))),
                ..TestHooks::default()
            };
            let mut browser = Browser::new(&rows, None);
            browser.reveal(id, &rows, true);
            assert!(matches!(
                browser.handle(Event::Text("/".into()), &rows, &mut hooks, true),
                Command::SearchValue
            ));
            let Overlay::Edit(pending) = &mut browser.overlay else {
                panic!("expected value editor")
            };
            pending.search_choices(&mut hooks);
            assert_eq!(hooks.picker_context.as_deref(), Some(context));
            assert_eq!(pending.value().unwrap(), selected);
            assert!(hooks.edits.is_empty());
            browser.handle(Event::Enter, &rows, &mut hooks, false);
            assert!(
                matches!(&hooks.edits[..], [PreferenceEdit::Set(setting_id, value, None)] if setting_id == id && *value == selected)
            );
        }
    }

    #[test]
    fn binding_action_picker_previews_a_typed_command_before_saving() {
        let id = "binding.emacs.ctrl-o";
        let mut setting = row(id, "emacs.ctrl-o", flag("inherit"));
        setting.control = PreferenceControl::Binding {
            map: BindingMap::Emacs,
        };
        let rows = vec![setting];
        let mut hooks = TestHooks {
            rows: rows.clone(),
            picker_result: Some(Ok(Some("backward-char".into()))),
            ..TestHooks::default()
        };
        let mut browser = Browser::new(&rows, None);
        browser.reveal(id, &rows, true);
        assert!(matches!(
            browser.handle(Event::Ctrl(b'y'), &rows, &mut hooks, false),
            Command::SearchValue
        ));
        let Overlay::Edit(pending) = &mut browser.overlay else {
            panic!("expected binding editor")
        };
        pending.search_choices(&mut hooks);
        assert_eq!(
            hooks.picker_context.as_deref(),
            Some("picker.preferences.binding-action")
        );
        let value = Value::Dict(vec![
            (
                "command".into(),
                Value::Vector(vec![
                    Value::String("editor".into()),
                    Value::String("backward-char".into()),
                ]),
            ),
            ("chord".into(), Value::Bool(false)),
        ]);
        assert_eq!(pending.value().unwrap(), value);
        assert!(hooks.edits.is_empty());
        browser.handle(Event::Enter, &rows, &mut hooks, false);
        assert!(
            matches!(&hooks.edits[..], [PreferenceEdit::Set(key, saved, None)] if key == id && *saved == value)
        );
    }

    #[test]
    fn collection_editor_preserves_explicit_removal_and_case_sensitive_ids() {
        let mut removed = row("abbreviation.HI", "HI", flag("remove"));
        removed.saved = Some(flag("remove"));
        removed.control = PreferenceControl::Abbreviation;
        let mut new = row("abbreviation.hi", "hi", flag("remove"));
        new.control = PreferenceControl::Abbreviation;
        let rows = vec![removed.clone(), new.clone()];
        assert_eq!(start_row(&rows, "abbreviation.hi").unwrap().id, new.id);
        let mut upper = row("environment.EXAMPLE", "EXAMPLE", Value::Vector(Vec::new()));
        upper.control = PreferenceControl::Words {
            kind: PreferenceWordKind::Environment,
            escaped: false,
        };
        let mut lower = row("environment.example", "example", Value::Vector(Vec::new()));
        lower.control = PreferenceControl::Words {
            kind: PreferenceWordKind::Environment,
            escaped: false,
        };
        let rows = vec![upper, lower.clone()];
        let mut browser = Browser::new(&rows, None);
        browser.pane = Pane::Search;
        browser.handle(
            Event::Paste("environment.example".into()),
            &rows,
            &mut TestHooks::default(),
            false,
        );
        assert_eq!(browser.selected.as_deref(), Some(lower.id.as_str()));
        assert_eq!(
            Pending::new(&removed, Scope::Saved).value().unwrap(),
            flag("remove")
        );
        assert_eq!(
            Pending::new(&new, Scope::Saved).value().unwrap(),
            Value::String(String::new())
        );
        let mut inherited = row(
            "binding.emacs.ctrl-b",
            "emacs.ctrl-b",
            Value::Dict(vec![
                (
                    "command".into(),
                    Value::Vector(vec![
                        Value::String("editor".into()),
                        Value::String("backward-char".into()),
                    ]),
                ),
                ("chord".into(), Value::Bool(false)),
            ]),
        );
        inherited.local = Some(flag("inherit"));
        inherited.control = PreferenceControl::Binding {
            map: BindingMap::Emacs,
        };
        assert_eq!(
            Pending::new(&inherited, Scope::Local).value().unwrap(),
            flag("inherit")
        );
    }

    #[test]
    fn word_list_editor_keeps_exact_words_and_supports_insert_remove_move_and_inherit() {
        let value = Value::Vector(vec![
            Value::String("/bin/editor".into()),
            Value::String("two words".into()),
            Value::String("".into()),
        ]);
        let mut setting = row("editor.external-command", "External editor", value.clone());
        setting.control = PreferenceControl::Words {
            kind: PreferenceWordKind::Command,
            escaped: false,
        };
        let mut pending = Pending::new(&setting, Scope::Saved);
        assert_eq!(pending.value().unwrap(), value);
        for event in [
            Event::Tab,
            Event::Ctrl(b'f'),
            Event::Ctrl(b'o'),
            Event::Paste("{file}".into()),
        ] {
            assert!(pending.field_key(&event));
        }
        assert_eq!(
            pending.value().unwrap(),
            Value::Vector(vec![
                Value::String("/bin/editor".into()),
                Value::String("".into()),
                Value::String("two words".into()),
                Value::String("{file}".into())
            ])
        );
        assert!(pending.field_key(&Event::Ctrl(b'k')));
        assert!(pending.field_key(&Event::Ctrl(b'r')));
        assert_eq!(pending.value().unwrap(), flag("inherit"));
        assert!(pending.field_key(&Event::Ctrl(b'r')));
        assert_eq!(
            pending.value().unwrap(),
            Value::Vector(vec![
                Value::String("/bin/editor".into()),
                Value::String("".into()),
                Value::String("two words".into())
            ])
        );
    }

    #[test]
    fn programmable_value_picker_cancel_preserves_selection_and_failure_opens_stock_search() {
        let mut setting = row("appearance.theme", "Theme", Value::String("rc".into()));
        setting.choices = vec![Value::String("rc".into()), Value::String("starship".into())];
        setting.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.theme",
            empty_label: None,
            preview: PreferencePreview::Theme,
            hint: None,
        };
        let rows = vec![setting];
        let mut hooks = TestHooks {
            rows: rows.clone(),
            picker_result: Some(Ok(None)),
            ..TestHooks::default()
        };
        let mut browser = Browser::new(&rows, None);
        browser.reveal("appearance.theme", &rows, true);
        browser.handle(Event::Down, &rows, &mut hooks, false);
        let Overlay::Edit(pending) = &mut browser.overlay else {
            panic!("expected value editor")
        };
        pending.search_choices(&mut hooks);
        assert_eq!(pending.value().unwrap(), Value::String("starship".into()));
        assert!(!pending.literal());
        hooks.picker_result = Some(Err(io::Error::other("unknown menu function")));
        pending.search_choices(&mut hooks);
        assert_eq!(pending.value().unwrap(), Value::String("starship".into()));
        assert!(pending.literal());
        assert_eq!(pending.error.as_deref(), Some("unknown menu function"));
        assert!(hooks.edits.is_empty());
        browser.handle(Event::Text("rc".into()), &rows, &mut hooks, false);
        browser.handle(Event::Enter, &rows, &mut hooks, false);
        assert!(
            matches!(&hooks.edits[..], [PreferenceEdit::Set(_, value, None)] if *value == Value::String("rc".into()))
        );
    }

    #[test]
    fn undo_restores_saved_and_local_values_in_one_edit() {
        let mut original = row("history.private", "Private history", Value::Bool(true));
        original.saved = Some(Value::Bool(false));
        original.local = Some(Value::Bool(true));
        let mut current = original.clone();
        current.saved = Some(Value::Bool(true));
        current.local = None;
        let mut hooks = TestHooks {
            rows: vec![current.clone()],
            ..TestHooks::default()
        };
        let mut browser = Browser::new(&hooks.rows, None);
        browser.undo = Some(Undo {
            before: original,
            after: current.saved,
            local_changed: false,
        });
        browser.undo(&mut hooks).unwrap();
        let [PreferenceEdit::Batch(changes)] = &hooks.edits[..] else {
            panic!("expected a batch")
        };
        assert!(matches!(
            &changes[..],
            [
                PreferenceEdit::Set(_, Value::Bool(false), Some(Value::Bool(true))),
                PreferenceEdit::Try(_, Value::Bool(true))
            ]
        ));
    }

    #[test]
    fn synthetic_ids_drive_controls_pickers_previews_and_hints_without_id_matching() {
        let mut hooks = TestHooks::default();
        hooks.picker_result = Some(Ok(Some("0".into())));

        let mut custom_route = row(
            "custom.route",
            "Custom route",
            Value::String("stock".into()),
        );
        custom_route.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.menu",
            empty_label: None,
            preview: PreferencePreview::MenuRoute,
            hint: None,
        };
        custom_route.choices = vec![
            Value::String("stock".into()),
            Value::String("finder".into()),
        ];
        let mut browser = Browser::new(std::slice::from_ref(&custom_route), None);
        browser.overlay = browser.open_edit(&custom_route, Scope::Saved);
        let rendered = render_text(
            &browser,
            std::slice::from_ref(&custom_route),
            &mut hooks,
            (120, 20),
        );
        assert!(
            rendered.contains("Preview"),
            "expected Preview hint for MenuRoute control: {rendered:?}"
        );
        assert!(matches!(
            browser.handle(
                Event::Ctrl(b't'),
                std::slice::from_ref(&custom_route),
                &mut hooks,
                true
            ),
            Command::PreviewMenu
        ));

        let mut fake_route = row(
            "menu.route.fake",
            "Fake route",
            Value::String("stock".into()),
        );
        fake_route.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.enum",
            empty_label: None,
            preview: PreferencePreview::None,
            hint: None,
        };
        fake_route.choices = vec![Value::String("stock".into())];
        let mut browser = Browser::new(std::slice::from_ref(&fake_route), None);
        browser.overlay = browser.open_edit(&fake_route, Scope::Saved);
        let rendered = render_text(
            &browser,
            std::slice::from_ref(&fake_route),
            &mut hooks,
            (120, 20),
        );
        assert!(
            !rendered.contains("Preview"),
            "unexpected Preview hint when PreferencePreview::None: {rendered:?}"
        );
        assert!(matches!(
            browser.handle(
                Event::Ctrl(b't'),
                std::slice::from_ref(&fake_route),
                &mut hooks,
                true
            ),
            Command::None
        ));

        let mut custom_provider = row("custom.provider", "Provider", Value::String(String::new()));
        custom_provider.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.provider",
            empty_label: Some("None (require explicit provider)"),
            preview: PreferencePreview::None,
            hint: None,
        };
        custom_provider.choices = vec![
            Value::String(String::new()),
            Value::String("pick-custom".into()),
        ];
        assert_eq!(
            choice_label(custom_provider.control, &Value::String(String::new())),
            "None (require explicit provider)"
        );
        let mut pending = Pending::new(&custom_provider, Scope::Saved);
        hooks.picker_result = Some(Ok(Some("1".into())));
        pending.search_choices(&mut hooks);
        assert_eq!(
            hooks.picker_context.as_deref(),
            Some("picker.preferences.provider")
        );
        assert_eq!(
            pending.value().unwrap(),
            Value::String("pick-custom".into())
        );

        let mut custom_bind = row("custom.bind", "Bind", flag("inherit"));
        custom_bind.control = PreferenceControl::Binding {
            map: BindingMap::ViNormal,
        };
        let mut pending = Pending::new(&custom_bind, Scope::Saved);
        hooks.picker_result = Some(Ok(Some("vi-insert".into())));
        pending.search_choices(&mut hooks);
        assert_eq!(
            hooks.picker_context.as_deref(),
            Some("picker.preferences.binding-action")
        );
        assert!(pending.error.is_none(), "{:?}", pending.error);

        let mut custom_dirs = row("custom.dirs", "Trusted dirs", flag("inherit"));
        custom_dirs.control = PreferenceControl::Words {
            kind: PreferenceWordKind::Directories,
            escaped: false,
        };
        custom_dirs.saved = Some(flag("inherit"));
        let mut browser = Browser::new(std::slice::from_ref(&custom_dirs), None);
        browser.overlay = browser.open_edit(&custom_dirs, Scope::Saved);
        let rendered = render_text(
            &browser,
            std::slice::from_ref(&custom_dirs),
            &mut hooks,
            (120, 20),
        );
        assert!(
            rendered.contains("Use passive completion only (no trusted directories)"),
            "expected Directories inherit copy: {rendered:?}"
        );
        browser.handle(
            Event::Ctrl(b'r'),
            std::slice::from_ref(&custom_dirs),
            &mut hooks,
            false,
        );
        browser.handle(
            Event::Ctrl(b'o'),
            std::slice::from_ref(&custom_dirs),
            &mut hooks,
            false,
        );
        let rendered = render_text(
            &browser,
            std::slice::from_ref(&custom_dirs),
            &mut hooks,
            (120, 20),
        );
        assert!(
            rendered.contains("Directory 1"),
            "expected Directory 1 label: {rendered:?}"
        );

        let mut custom_esc = row(
            "custom.esc",
            "Escaped words",
            Value::Vector(vec![Value::String("\t".into())]),
        );
        custom_esc.control = PreferenceControl::Words {
            kind: PreferenceWordKind::Environment,
            escaped: true,
        };
        let mut browser = Browser::new(std::slice::from_ref(&custom_esc), None);
        browser.overlay = browser.open_edit(&custom_esc, Scope::Saved);
        let rendered = render_text(
            &browser,
            std::slice::from_ref(&custom_esc),
            &mut hooks,
            (120, 20),
        );
        assert!(
            rendered.contains("Use \\t, \\n, \\r, \\u0000, or literal characters."),
            "expected escape hint from control.escaped: {rendered:?}"
        );

        let mut custom_num = row("custom.num", "Number", Value::String("not-a-num".into()));
        custom_num.control = PreferenceControl::Text {
            value_kind: PreferenceTextKind::Number,
            hint: Some("ms hint"),
        };
        let mut pending = Pending::new(&custom_num, Scope::Saved);
        assert_eq!(pending.value().unwrap_err(), "Enter a valid number");
        pending.field_key(&Event::Ctrl(b'u'));
        pending.field_key(&Event::Text("42".into()));
        assert_eq!(pending.value().unwrap(), Value::Number("42".into()));
        let mut browser = Browser::new(std::slice::from_ref(&custom_num), None);
        browser.overlay = Overlay::Edit(pending);
        let rendered = render_text(
            &browser,
            std::slice::from_ref(&custom_num),
            &mut hooks,
            (120, 20),
        );
        assert!(
            rendered.contains("ms hint"),
            "expected inline hint on Text control: {rendered:?}"
        );

        let mut custom_str = row("custom.str", "String", Value::Number("42".into()));
        custom_str.control = PreferenceControl::Text {
            value_kind: PreferenceTextKind::String,
            hint: None,
        };
        assert_eq!(
            Pending::new(&custom_str, Scope::Saved).value().unwrap(),
            Value::String("42".into())
        );

        let mut custom_data = row("custom.data", "Data", Value::String("true".into()));
        custom_data.control = PreferenceControl::Text {
            value_kind: PreferenceTextKind::Data,
            hint: None,
        };
        assert_eq!(
            Pending::new(&custom_data, Scope::Saved).value().unwrap(),
            Value::Bool(true)
        );

        let mut custom_bool = row("custom.bool", "Toggle", Value::Bool(false));
        custom_bool.control = PreferenceControl::Bool {
            hint: Some("bool hint"),
        };
        let mut bool_pending = Pending::new(&custom_bool, Scope::Saved);
        let mut refreshed_bool = custom_bool.clone();
        refreshed_bool.choices = vec![Value::String("ignored".into())];
        bool_pending.refresh_choices(&refreshed_bool);
        assert_eq!(bool_pending.value().unwrap(), Value::Bool(false));
        let mut browser = Browser::new(std::slice::from_ref(&custom_bool), None);
        browser.overlay = Overlay::Edit(bool_pending);
        let rendered = render_text(
            &browser,
            std::slice::from_ref(&custom_bool),
            &mut hooks,
            (120, 20),
        );
        assert!(
            rendered.contains("bool hint"),
            "expected inline hint on Bool control: {rendered:?}"
        );

        let mut missing_effective = row(
            "custom.missing",
            "Missing effective",
            Value::String("orphan".into()),
        );
        missing_effective.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.enum",
            empty_label: None,
            preview: PreferencePreview::None,
            hint: None,
        };
        missing_effective.choices = vec![Value::String("a".into()), Value::String("b".into())];
        let mut choice_pending = Pending::new(&missing_effective, Scope::Saved);
        assert_eq!(
            choice_pending.value().unwrap(),
            Value::String("orphan".into())
        );
        missing_effective.choices = vec![Value::String("b".into()), Value::String("c".into())];
        choice_pending.refresh_choices(&missing_effective);
        assert_eq!(
            choice_pending.value().unwrap(),
            Value::String("orphan".into())
        );
    }

    #[test]
    fn preview_hooks_and_add_entry_follow_control_descriptors_not_ids_or_groups() {
        #[derive(Default)]
        struct PreviewHooks {
            base: TestHooks,
            theme_previews: Vec<String>,
            color_samples: Vec<Value>,
            ensured: Option<PreferenceRow>,
        }
        impl BrowserHooks for PreviewHooks {
            fn bindings(&self) -> &RefCell<Bindings> {
                self.base.bindings()
            }
            fn chord_timeout(&self) -> Duration {
                self.base.chord_timeout()
            }
            fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
                self.base.binding_action(words)
            }
            fn run_binding(
                &mut self,
                words: &[OsString],
                map: BindingMap,
            ) -> io::Result<BindingRun> {
                self.base.run_binding(words, map)
            }
        }
        impl PreferencesHooks for PreviewHooks {
            fn rows(&mut self) -> Vec<PreferenceRow> {
                self.base.rows()
            }
            fn ensure_entry(&mut self, _: &str) -> Result<PreferenceRow, String> {
                self.ensured.clone().ok_or_else(|| "none".into())
            }
            fn edit(&mut self, edit: PreferenceEdit) -> Result<(), String> {
                self.base.edit(edit)
            }
            fn persistent(&self) -> bool {
                true
            }
            fn theme_preview(
                &mut self,
                id: &str,
                _: &Value,
                _: (usize, usize),
            ) -> Option<ThemePreview> {
                self.theme_previews.push(id.into());
                None
            }
            fn color_preview_samples(&mut self, value: &Value) -> Vec<String> {
                self.color_samples.push(value.clone());
                Vec::new()
            }
        }

        let mut theme_row = row("custom.theme", "Theme", Value::String("rc".into()));
        theme_row.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.theme",
            empty_label: None,
            preview: PreferencePreview::Theme,
            hint: None,
        };
        theme_row.choices = vec![Value::String("rc".into())];
        let mut color_row = row("custom.color", "Color", Value::String("auto".into()));
        color_row.control = PreferenceControl::Choice {
            picker_context: "picker.preferences.enum",
            empty_label: None,
            preview: PreferencePreview::Color,
            hint: None,
        };
        color_row.choices = vec![Value::String("auto".into())];

        let mut hooks = PreviewHooks::default();
        let mut browser = Browser::new(std::slice::from_ref(&theme_row), None);
        browser.overlay = browser.open_edit(&theme_row, Scope::Saved);
        let _ = frame(
            &browser,
            std::slice::from_ref(&theme_row),
            &mut hooks,
            (120, 20),
        );
        assert_eq!(hooks.theme_previews, vec!["custom.theme"]);
        assert!(hooks.color_samples.is_empty());

        let mut browser = Browser::new(std::slice::from_ref(&color_row), None);
        browser.overlay = browser.open_edit(&color_row, Scope::Saved);
        let _ = frame(
            &browser,
            std::slice::from_ref(&color_row),
            &mut hooks,
            (120, 20),
        );
        assert_eq!(hooks.theme_previews, vec!["custom.theme", "custom.color"]);
        assert_eq!(hooks.color_samples, vec![Value::String("auto".into())]);

        let mut env_row = row("custom.env", "Custom env", flag("inherit"));
        env_row.group = "custom-group".into();
        env_row.saved = Some(flag("inherit"));
        env_row.control = PreferenceControl::Words {
            kind: PreferenceWordKind::Environment,
            escaped: false,
        };
        hooks.ensured = Some(env_row.clone());
        let mut browser = Browser::new(&[], None);
        let overlay = browser.add_entry(
            AddEntry::Environment {
                field: Field::new("FOO".into()),
                error: None,
            },
            &Event::Enter,
            None,
            &mut hooks,
        );
        let Overlay::Edit(pending) = overlay else {
            panic!("expected edit overlay");
        };
        assert_eq!(
            pending.value().unwrap(),
            Value::Vector(vec![Value::String(String::new())])
        );
    }
}
