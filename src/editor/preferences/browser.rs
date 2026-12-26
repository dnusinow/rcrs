use super::widgets::{CommandWord, Field, Input, Pane, Pending, Scope, move_index, value_label};
use super::{
    PreferenceControl, PreferenceEdit, PreferencePreview, PreferenceRow, PreferenceWordKind,
    PreferencesHooks,
};
use crate::data::Value;
use crate::editor::bindings::capture_key_name;
use crate::editor::input::Event;
use crate::editor::{BindingMap, Bindings};
use crate::help_catalog::rank;

#[derive(Clone, Copy)]
pub(super) enum Action {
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
    pub(super) fn label(self) -> &'static str {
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

pub(super) struct Undo {
    pub(super) before: PreferenceRow,
    pub(super) after: Option<Value>,
    pub(super) local_changed: bool,
}

pub(super) enum AddEntry {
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

pub(super) enum Overlay {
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
pub(super) enum Command {
    #[default]
    None,
    Search,
    SearchValue,
    PreviewMenu,
    Docs(String),
    EditRc,
    Close,
}

pub(super) struct Browser {
    pub(super) pane: Pane,
    pub(super) category: String,
    pub(super) selected: Option<String>,
    pub(super) query: Field,
    pub(super) overlay: Overlay,
    pub(super) status: Option<String>,
    pub(super) undo: Option<Undo>,
}

impl Browser {
    pub(super) fn new(rows: &[PreferenceRow], start: Option<&str>) -> Self {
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

    pub(super) fn categories(rows: &[PreferenceRow]) -> Vec<&str> {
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

    pub(super) fn matches<'a>(&self, rows: &'a [PreferenceRow]) -> Vec<&'a PreferenceRow> {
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

    pub(super) fn selected<'a>(&self, rows: &'a [PreferenceRow]) -> Option<&'a PreferenceRow> {
        rows.iter()
            .find(|row| self.selected.as_deref() == Some(row.id.as_str()))
    }

    pub(super) fn reconcile(&mut self, rows: &[PreferenceRow]) {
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

    pub(super) fn literal(&self) -> bool {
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

    pub(super) fn raw_input(&self) -> bool {
        matches!(
            &self.overlay,
            Overlay::Add(_)
                | Overlay::Edit(Pending {
                    input: Input::Binding(_) | Input::Abbreviation { .. } | Input::Words { .. },
                    ..
                })
        )
    }

    pub(super) fn capturing(&self) -> bool {
        matches!(self.overlay, Overlay::Add(AddEntry::Capture { .. }))
    }

    fn select_category(&mut self, category: &str, rows: &[PreferenceRow]) {
        self.category = category.into();
        self.query = Field::new(String::new());
        self.reconcile(rows);
    }

    pub(super) fn reveal(&mut self, id: &str, rows: &[PreferenceRow], persistent: bool) {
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

    pub(super) fn open_edit(&self, row: &PreferenceRow, scope: Scope) -> Overlay {
        if row.writable {
            Overlay::Edit(Pending::new(row, scope))
        } else {
            Overlay::Help
        }
    }

    pub(super) fn add_entry(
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

    pub(super) fn undo(&mut self, hooks: &mut dyn PreferencesHooks) -> Result<(), String> {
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

    pub(super) fn handle(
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
                        && matches!(row.control, PreferenceControl::Bool { .. })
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

pub(super) fn start_row<'a>(rows: &'a [PreferenceRow], id: &str) -> Option<&'a PreferenceRow> {
    rows.iter()
        .find(|row| row.id == id)
        .or_else(|| rows.iter().find(|row| row.id.eq_ignore_ascii_case(id)))
}

fn exact_environment_name(row: &PreferenceRow, name: &str) -> bool {
    row.group == "environment" && row.legacy.split(" / ").any(|variable| variable == name)
}
