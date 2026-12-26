use super::browser::{Action, AddEntry, Browser, Overlay};
use super::widgets::{Input, Pane, Pending, Scope, choice_label, value_label, window};
use super::{
    PreferenceControl, PreferencePreview, PreferenceRow, PreferenceWordKind, PreferencesHooks,
};
use crate::data::Value;
use crate::editor::input::Event;
use crate::editor::render::Frame;
use crate::editor::{BindingMap, EditorAction};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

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

pub(super) fn frame(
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

pub(super) fn action_key(action: EditorAction) -> Option<Event> {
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
