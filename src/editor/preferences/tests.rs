use super::browser::{AddEntry, Browser, Command, Overlay, Undo, start_row};
use super::render::frame;
use super::widgets::{Field, Pane, Pending, Scope, choice_label, flag};
use super::*;
use crate::data::Value;
use crate::editor::input::Event;
use crate::editor::render::Display;
use crate::editor::{
    BindingMap, BindingRun, Bindings, BrowserHooks, Choice, DEFAULT_CHORD_TIMEOUT, EditorAction,
    ThemePreview,
};
use std::io;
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
    assert!(matches!(&browser.overlay, Overlay::Edit(pending) if pending.id == "editor.keymap"));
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
    assert!(matches!(&browser.overlay, Overlay::Edit(pending) if pending.id == "history.private"));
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
    assert!(
        rendered.contains("\\t"),
        "expected escaped \\t rendering from control.escaped: {rendered:?}"
    );
    let Overlay::Edit(mut esc_pending) = browser.overlay else {
        panic!("expected edit overlay for custom.esc");
    };
    assert_eq!(
        esc_pending.value().unwrap(),
        Value::Vector(vec![Value::String("\t".into())])
    );
    esc_pending.field_key(&Event::Ctrl(b'u'));
    esc_pending.field_key(&Event::Paste("\\n".into()));
    assert_eq!(
        esc_pending.value().unwrap(),
        Value::Vector(vec![Value::String("\n".into())])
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
    choice_pending.navigate(1);
    assert_eq!(choice_pending.value().unwrap(), Value::String("b".into()));
    choice_pending.navigate(1);
    assert_eq!(choice_pending.value().unwrap(), Value::String("c".into()));

    let mut non_bool_with_bool_value = row("custom.data.bool", "Data bool", Value::Bool(false));
    non_bool_with_bool_value.control = PreferenceControl::Text {
        value_kind: PreferenceTextKind::Data,
        hint: None,
    };
    let mut browser = Browser::new(std::slice::from_ref(&non_bool_with_bool_value), None);
    browser.handle(
        Event::Text(" ".into()),
        std::slice::from_ref(&non_bool_with_bool_value),
        &mut hooks,
        false,
    );
    assert!(
        matches!(browser.overlay, Overlay::Main),
        "Space must not open editor or toggle a non-Bool control holding Value::Bool"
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
        fn run_binding(&mut self, words: &[OsString], map: BindingMap) -> io::Result<BindingRun> {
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
