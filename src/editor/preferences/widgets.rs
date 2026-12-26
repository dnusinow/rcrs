use super::{
    PreferenceControl, PreferencePreview, PreferenceRow, PreferenceTextKind, PreferencesHooks,
};
use crate::data::{self, Value};
use crate::editor::input::Event;
use crate::editor::{ACTIONS, Choice, EditorAction};
use std::ffi::OsStr;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    Settings,
    Search,
    Categories,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Saved,
    Local,
}

impl Scope {
    pub(super) fn default_for(persistent: bool) -> Self {
        if persistent { Self::Saved } else { Self::Local }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Saved => "Save for following terminals",
            Self::Local => "This terminal only",
        }
    }
}

#[derive(Clone)]
pub(super) struct Field {
    pub(super) text: String,
    cursor: usize,
}

impl Field {
    pub(super) fn new(text: String) -> Self {
        Self {
            cursor: text.len(),
            text,
        }
    }

    pub(super) fn handle(&mut self, key: &Event) -> bool {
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

    pub(super) fn render(&self, prefix: &str, columns: usize) -> (String, usize) {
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

pub(super) struct Pending {
    pub(super) id: String,
    pub(super) control: PreferenceControl,
    pub(super) scope: Scope,
    pub(super) shared_only: bool,
    pub(super) expected: Option<Value>,
    pub(super) input: Input,
    pub(super) error: Option<String>,
    pub(super) preview_result: Option<String>,
}

pub(super) enum Input {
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

pub(super) fn flag(name: &str) -> Value {
    Value::Dict(vec![(name.into(), Value::Bool(true))])
}

pub(super) struct CommandWord {
    field: Field,
    // Existing non-UTF-8 arguments remain byte-exact unless the user edits them.
    bytes: Option<(Vec<u8>, String)>,
}

impl CommandWord {
    pub(super) fn text(word: String) -> Self {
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

pub(super) struct WordListInput {
    pub(super) words: Vec<CommandWord>,
    pub(super) selected: usize,
    pub(super) escaped: bool,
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

    pub(super) fn render(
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

pub(super) struct BindingInput {
    pub(super) list: WordListInput,
    pub(super) chord: bool,
    pub(super) inherit: bool,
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

    pub(super) fn value(&self) -> Result<Value, String> {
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
    pub(super) fn picker_context(&self) -> &'static str {
        match self.control {
            PreferenceControl::Choice { picker_context, .. } => picker_context,
            PreferenceControl::Binding { .. } => "picker.preferences.binding-action",
            _ => "picker.preferences.enum",
        }
    }

    pub(super) fn preview(&self) -> PreferencePreview {
        match self.control {
            PreferenceControl::Choice { preview, .. } => preview,
            _ => PreferencePreview::None,
        }
    }

    pub(super) fn hint(&self) -> Option<&'static str> {
        match self.control {
            PreferenceControl::Bool { hint }
            | PreferenceControl::Choice { hint, .. }
            | PreferenceControl::Text { hint, .. } => hint,
            _ => None,
        }
    }

    pub(super) fn new(row: &PreferenceRow, scope: Scope) -> Self {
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

    pub(super) fn choices(
        control: PreferenceControl,
        values: &[Value],
        query: &Option<Field>,
    ) -> Vec<usize> {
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

    pub(super) fn refresh_choices(&mut self, row: &PreferenceRow) {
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

    pub(super) fn value(&self) -> Result<Value, String> {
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

    pub(super) fn literal(&self) -> bool {
        matches!(
            self.input,
            Input::Text(_)
                | Input::Choices { query: Some(_), .. }
                | Input::Binding(_)
                | Input::Words { .. }
                | Input::Abbreviation { .. }
        )
    }

    pub(super) fn navigate(&mut self, step: isize) {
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

    pub(super) fn field_key(&mut self, key: &Event) -> bool {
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

    pub(super) fn search_choices(&mut self, hooks: &mut dyn PreferencesHooks) {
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

    pub(super) fn preview_menu(&mut self, hooks: &mut dyn PreferencesHooks) {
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

pub(super) fn window(selected: usize, count: usize, room: usize) -> std::ops::Range<usize> {
    let size = room.min(count);
    let start = selected.saturating_sub(size / 2).min(count - size);
    start..start + size
}

pub(super) fn move_index(current: usize, step: isize, count: usize) -> usize {
    current
        .saturating_add_signed(step)
        .min(count.saturating_sub(1))
}

pub(super) fn value_label(value: &Value) -> String {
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

pub(super) fn choice_label(control: PreferenceControl, value: &Value) -> String {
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
