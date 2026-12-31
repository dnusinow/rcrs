use super::schema::{
    Kind, SETTINGS, abbreviation_value, binding_value, inherit, remove, setting, string,
    words_value,
};
use super::*;
use crate::config::parse_profile;
use rcrs::completion::Registry;
use rcrs::core::Dialect;
use rcrs::core::Shell;
use rcrs::data::Value;
use rcrs::editor::{BindingMap, MenuRegistry, PreferenceEdit};
use rcrs::themes::ThemeManager;
use std::cell::RefCell;
use std::env;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture {
    directory: PathBuf,
    shell: Shell,
    themes: ThemeManager,
    completions: Registry,
    menus: Rc<RefCell<MenuRegistry>>,
    keys: Rc<KeymapConfig>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let directory = env::temp_dir().join(format!(
            "rcrs-preferences-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        for setting in SETTINGS {
            if let Some(name) = setting.variable
                && !matches!(setting.kind, Kind::EnvironmentWords)
            {
                shell.set_variable_arguments(name, None);
            }
        }
        let mut themes = ThemeManager::new();
        themes.select("workbench").unwrap();
        Self {
            directory,
            shell,
            themes,
            completions: Registry::default(),
            menus: Rc::new(RefCell::new(MenuRegistry::default())),
            keys: Rc::new(KeymapConfig::default()),
        }
    }

    fn path(&self) -> PathBuf {
        self.directory.join("rc")
    }

    fn write(&self, source: &str) {
        fs::write(self.path(), source).unwrap();
    }

    fn initialize(&mut self, source: &str) -> Preferences {
        self.write(source);
        let profile = parse_profile(source.as_bytes(), self.shell.dialect()).unwrap();
        Preferences::initialize(
            Some(self.path()),
            &mut self.shell,
            &mut self.themes,
            &mut self.completions,
            Some(profile),
            Rc::clone(&self.menus),
            Rc::clone(&self.keys),
        )
    }

    fn refresh(&mut self, prefs: &mut Preferences) -> Result<PreferenceEffects, PreferenceError> {
        prefs.refresh(
            &mut self.shell,
            &mut self.themes,
            &mut self.completions,
            true,
        )
    }

    fn edit(
        &mut self,
        prefs: &mut Preferences,
        change: PreferenceEdit,
    ) -> Result<PreferenceEffects, PreferenceError> {
        prefs.edit(
            &mut self.shell,
            &mut self.themes,
            &mut self.completions,
            change,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn completion_trust_persists_canonical_directories_and_resets_to_empty() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize("");
    let trusted = fixture.directory.join("trusted");
    let alias = fixture.directory.join("alias");
    fs::create_dir(&trusted).unwrap();
    std::os::unix::fs::symlink(&trusted, &alias).unwrap();
    let id = "completion.trusted-directories";
    let value = words_value(&[alias.into_os_string()]);
    assert!(fixture.completions.trusted_directories().is_empty());
    fixture
        .edit(&mut prefs, PreferenceEdit::Set(id.into(), value, None))
        .unwrap();
    let path = trusted.canonicalize().unwrap();
    assert_eq!(fixture.completions.trusted_directories(), &[path.clone()]);
    let source = fs::read_to_string(fixture.path()).unwrap();
    let profile = parse_profile(source.as_bytes(), fixture.shell.dialect()).unwrap();
    assert_eq!(
        profile.values.get(id),
        Some(&words_value(&[path.clone().into_os_string()]))
    );
    fixture.completions.set_trusted_directories(Vec::new());
    let mut prefs = fixture.initialize(&source);
    assert_eq!(fixture.completions.trusted_directories(), &[path]);
    let previous = profile.values.get(id).cloned();
    fixture
        .edit(&mut prefs, PreferenceEdit::Reset(id.into(), previous))
        .unwrap();
    assert!(fixture.completions.trusted_directories().is_empty());
}

#[test]
fn nonregular_profile_and_failed_save_retain_accepted_preferences() {
    let mut fixture = Fixture::new();
    let mut prefs =
        fixture.initialize("config preferences {{ version: 2, 'appearance.color': ansi16 }}\n");
    let mut independent = Fixture::new();
    let mut independent_prefs = independent.initialize("");
    let original = fs::read(fixture.path()).unwrap();

    // An invalid adjacent lock makes publication fail even for a privileged
    // test runner, without changing the underlying rc file.
    let lock = fixture.directory.join(".rc.preferences.lock");
    fs::create_dir(&lock).unwrap();
    assert!(
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set(
                        "appearance.color".into(),
                        string("truecolor"),
                        Some(string("ansi16"))
                    ),
                    PreferenceEdit::Try("history.private".into(), Value::Bool(true)),
                ])
            )
            .is_err()
    );
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    assert_eq!(prefs.color_policy(), "ansi16");
    assert_ne!(
        fixture.shell.variable(b"rcrs_history_private"),
        Some(vec!["1".into()])
    );
    fs::remove_dir(lock).unwrap();

    fs::remove_file(fixture.path()).unwrap();
    let path = std::ffi::CString::new(fixture.path().as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let error = fixture.refresh(&mut prefs).unwrap_err();
    assert!(error.message.contains("expected an rc file"));
    assert_eq!(prefs.color_policy(), "ansi16");
    assert!(!prefs.valid_revision());

    fs::remove_file(fixture.path()).unwrap();
    fixture.write("config preferences {{ version: 2, 'appearance.color': truecolor }}\n");
    fixture.refresh(&mut prefs).unwrap();
    independent.refresh(&mut independent_prefs).unwrap();
    assert_eq!(prefs.color_policy(), "truecolor");
    assert!(prefs.valid_revision());
    assert_eq!(independent_prefs.color_policy(), "auto");

    fs::remove_file(fixture.path()).unwrap();
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(prefs.color_policy(), "auto");
    assert!(prefs.valid_revision());
}

#[test]
fn arbitrary_environment_variables_are_discovered_saved_and_reset_independently() {
    let mut fixture = Fixture::new();
    fixture.shell.run(b"PREFS_TEST_SCALAR='initial value'; MANPATH='/first::/last'; PREFS_TEST_LIST=(one 'two words')").unwrap();
    let mut prefs = fixture.initialize("");
    let words = |items: &[&str]| Value::Vector(items.iter().map(|word| string(word)).collect());
    let scalar = "environment.PREFS_TEST_SCALAR";
    let added = "environment.PREFS_TEST_ADDED";
    let manpath = "environment.MANPATH";
    assert_eq!(
        prefs.states[scalar].startup.effective,
        words(&["initial value"])
    );
    assert_eq!(
        prefs.states[manpath].startup.effective,
        words(&["/first", "", "/last"])
    );
    assert_eq!(
        prefs.states["environment.PREFS_TEST_LIST"]
            .startup
            .effective,
        words(&["one", "two words"])
    );
    assert_eq!(setting("environment.PATH").unwrap().id, "environment.path");
    assert_eq!(
        setting("environment.HOME").unwrap().id,
        "environment.exported-home"
    );
    assert_eq!(
        setting("environment.VISUAL").unwrap().id,
        "editor.external-command"
    );
    assert!(setting("environment.status").is_err());
    assert!(setting("environment.nl").is_err());
    let list = setting(manpath)
        .unwrap()
        .parse_argument(&Argument::Word("/new::/other".into()))
        .unwrap();
    assert_eq!(list, words(&["/new", "", "/other"]));
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set(scalar.into(), words(&["saved value"]), None),
                PreferenceEdit::Set(added.into(), words(&["literal; no execution"]), None),
                PreferenceEdit::Set(manpath.into(), list.clone(), None),
            ]),
        )
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"MANPATH").unwrap(),
        ["/new::/other"]
    );
    assert_eq!(
        fixture.shell.variable(b"PREFS_TEST_ADDED").unwrap(),
        ["literal; no execution"]
    );
    let mut second = Fixture::new();
    second
        .shell
        .run(b"PREFS_TEST_SCALAR='other baseline'")
        .unwrap();
    let mut other = second.initialize(&fs::read_to_string(fixture.path()).unwrap());
    assert_eq!(
        second.shell.variable(b"PREFS_TEST_SCALAR").unwrap(),
        ["saved value"]
    );
    assert_eq!(second.shell.variable(b"MANPATH").unwrap(), ["/new::/other"]);
    second
        .shell
        .run(b"PREFS_TEST_SCALAR='local override'")
        .unwrap();
    second.refresh(&mut other).unwrap();
    assert_eq!(other.states[scalar].local, Some(words(&["local override"])));
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Reset(scalar.into(), Some(words(&["saved value"]))),
                PreferenceEdit::Reset(added.into(), Some(words(&["literal; no execution"]))),
                PreferenceEdit::Reset(manpath.into(), Some(list)),
            ]),
        )
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"MANPATH").unwrap(),
        ["/first::/last"]
    );
    assert_eq!(fixture.shell.variable(b"PREFS_TEST_ADDED"), None);
    second.write(&fs::read_to_string(fixture.path()).unwrap());
    second.refresh(&mut other).unwrap();
    assert_eq!(
        second.shell.variable(b"PREFS_TEST_SCALAR").unwrap(),
        ["local override"]
    );
    assert_eq!(second.shell.variable(b"PREFS_TEST_ADDED"), None);
    second
        .edit(&mut other, PreferenceEdit::Follow(scalar.into()))
        .unwrap();
    assert_eq!(
        second.shell.variable(b"PREFS_TEST_SCALAR").unwrap(),
        ["other baseline"]
    );

    second.shell.run(b"PREFS_TEST_LATE=local").unwrap();
    second.refresh(&mut other).unwrap();
    assert_eq!(
        other.states["environment.PREFS_TEST_LATE"].local,
        Some(words(&["local"]))
    );
    second
        .edit(
            &mut other,
            PreferenceEdit::Follow("environment.PREFS_TEST_LATE".into()),
        )
        .unwrap();
    assert_eq!(second.shell.variable(b"PREFS_TEST_LATE"), None);
}

#[test]
fn environment_preferences_preserve_per_terminal_baselines_aliases_and_empty_lists() {
    let mut fixture = Fixture::new();
    fixture
        .shell
        .run(b"path=(/bin '/old path'); home=/rc-home; HOME=/exported; cdpath=(); ifs=(,:)")
        .unwrap();
    // An inherited shell can have a search path without an exported PATH.
    fixture.shell.set_variable_arguments(b"PATH", None);
    let mut prefs = fixture.initialize("");
    let path = "environment.path";
    let cdpath = "environment.cdpath";
    let words = |items: &[&str]| Value::Vector(items.iter().map(|item| string(item)).collect());
    let replacement = words(&["/usr/bin", "/new path", ""]);
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set(path.into(), replacement.clone(), None),
                PreferenceEdit::Set(cdpath.into(), words(&["", "/elsewhere"]), None),
                PreferenceEdit::Try("environment.home".into(), words(&["/new-home"])),
                PreferenceEdit::Try("environment.ifs".into(), words(&[",", ":"])),
            ]),
        )
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"path").unwrap(),
        ["/usr/bin", "/new path", ""]
    );
    assert_eq!(
        fixture.shell.variable(b"PATH").unwrap(),
        ["/usr/bin:/new path:"]
    );
    assert_eq!(
        fixture.shell.variable(b"cdpath").unwrap(),
        ["", "/elsewhere"]
    );
    assert_eq!(fixture.shell.variable(b"home").unwrap(), ["/new-home"]);
    assert_eq!(fixture.shell.variable(b"HOME").unwrap(), ["/exported"]);
    assert_eq!(fixture.shell.variable(b"ifs").unwrap(), [",", ":"]);

    let mut other = Fixture::new();
    other
        .shell
        .run(b"path=/other; cdpath=/other-directory")
        .unwrap();
    let mut other_prefs = other.initialize(&fs::read_to_string(fixture.path()).unwrap());
    other.shell.run(b"PATH='/local one:/local two'").unwrap();
    other.refresh(&mut other_prefs).unwrap();
    assert_eq!(
        other_prefs.states[path].local,
        Some(words(&["/local one", "/local two"]))
    );
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Reset(path.into(), Some(replacement)),
        )
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"path").unwrap(),
        ["/bin", "/old path"]
    );
    assert_eq!(fixture.shell.variable(b"PATH"), None);
    other.write(&fs::read_to_string(fixture.path()).unwrap());
    other.refresh(&mut other_prefs).unwrap();
    assert_eq!(
        other.shell.variable(b"path").unwrap(),
        ["/local one", "/local two"]
    );
    other
        .edit(&mut other_prefs, PreferenceEdit::Follow(path.into()))
        .unwrap();
    assert_eq!(other.shell.variable(b"path").unwrap(), ["/other"]);
    assert_eq!(other.shell.variable(b"PATH").unwrap(), ["/other"]);

    fixture
        .edit(&mut prefs, PreferenceEdit::Try(path.into(), inherit()))
        .unwrap();
    assert_eq!(fixture.shell.variable(b"path"), None);
    assert_eq!(fixture.shell.variable(b"PATH"), None);
    fixture
        .edit(&mut prefs, PreferenceEdit::Follow(path.into()))
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"path").unwrap(),
        ["/bin", "/old path"]
    );
    fixture
        .edit(&mut prefs, PreferenceEdit::Try(cdpath.into(), words(&[])))
        .unwrap();
    assert_eq!(fixture.shell.variable(b"cdpath"), Some(Vec::new()));
    fixture
        .edit(&mut prefs, PreferenceEdit::Try(cdpath.into(), inherit()))
        .unwrap();
    assert_eq!(fixture.shell.variable(b"cdpath"), None);
    assert!(
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("environment.exported-home".into(), words(&["/one", "/two"]))
            )
            .is_err()
    );
    assert_eq!(fixture.shell.variable(b"HOME").unwrap(), ["/exported"]);

    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Set("environment.ifs".into(), words(&["\0", "\t"]), None),
        )
        .unwrap();
    assert_eq!(fixture.shell.variable(b"ifs").unwrap(), ["\0", "\t"]);
    other.write(&fs::read_to_string(fixture.path()).unwrap());
    other.refresh(&mut other_prefs).unwrap();
    assert_eq!(other.shell.variable(b"ifs").unwrap(), ["\0", "\t"]);
}

#[test]
fn command_search_path_and_external_editor_are_resolved_in_one_transaction() {
    use std::os::unix::fs::PermissionsExt;
    let mut fixture = Fixture::new();
    fixture.shell.run(b"path=(/bin /usr/bin)").unwrap();
    let mut prefs = fixture.initialize("");
    let editor = fixture.directory.join("prefs-transaction-editor");
    fs::write(&editor, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&editor, fs::Permissions::from_mode(0o700)).unwrap();
    let command = words_value(&["prefs-transaction-editor".into()]);
    let path = words_value(&[fixture.directory.as_os_str().to_owned(), "/bin".into()]);
    assert!(
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("editor.external-command".into(), command.clone())
            )
            .is_err()
    );
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set("editor.external-command".into(), command.clone(), None),
                PreferenceEdit::Set("environment.path".into(), path.clone(), None),
            ]),
        )
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"VISUAL").unwrap(),
        ["prefs-transaction-editor"]
    );
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Reset("environment.path".into(), Some(path)),
        )
        .unwrap();
    assert_eq!(fixture.shell.variable(b"VISUAL"), None);
    let row = prefs
        .rows(&fixture.shell, &fixture.themes, &fixture.completions)
        .into_iter()
        .find(|row| row.id == "editor.external-command")
        .unwrap();
    assert_eq!(row.saved, Some(command));
    assert!(row.pending.is_some());
}

#[test]
fn terminal_policies_share_transaction_rules_and_keep_launch_environment() {
    let mut fixture = Fixture::new();
    fixture
        .shell
        .run(b"NO_COLOR=1; RCRS_TERMINAL_INTEGRATION=0")
        .unwrap();
    let mut prefs = fixture.initialize("");
    let color = "appearance.color";
    let integration = "system.terminal-integration";
    assert_eq!(prefs.color_policy(), "auto");
    assert_eq!(prefs.integration_policy(), "auto");
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set(color.into(), string("truecolor"), None),
                PreferenceEdit::Set(integration.into(), string("on"), None),
            ]),
        )
        .unwrap();
    let saved = fs::read(fixture.path()).unwrap();
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try(color.into(), string("ansi16")),
        )
        .unwrap();
    assert_eq!(prefs.color_policy(), "ansi16");
    assert_eq!(prefs.integration_policy(), "on");
    assert!(
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Batch(vec![
                    PreferenceEdit::Set(integration.into(), string("off"), None),
                    PreferenceEdit::Set(color.into(), string("invalid"), None),
                ])
            )
            .is_err()
    );
    assert_eq!(prefs.color_policy(), "ansi16");
    assert_eq!(prefs.integration_policy(), "on");
    assert_eq!(fs::read(fixture.path()).unwrap(), saved);
    fixture
        .edit(&mut prefs, PreferenceEdit::Follow(color.into()))
        .unwrap();
    assert_eq!(prefs.color_policy(), "truecolor");
    let Value::Dict(fields) = prefs.record(
        &setting(color).unwrap(),
        &fixture.shell,
        &fixture.themes,
        &fixture.completions,
    ) else {
        panic!("expected a preference record");
    };
    assert!(fields.contains(&("effective".into(), string("truecolor"))));
    assert!(fields.contains(&("resolved".into(), string("off"))));
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Reset(integration.into(), Some(string("on"))),
        )
        .unwrap();
    assert_eq!(prefs.integration_policy(), "auto");
    assert_eq!(fixture.shell.variable(b"NO_COLOR").unwrap(), ["1"]);
    assert_eq!(
        fixture
            .shell
            .variable(b"RCRS_TERMINAL_INTEGRATION")
            .unwrap(),
        ["0"]
    );
}

#[test]
fn shared_history_retention_is_independent_of_local_capacity_and_rejects_local_edits() {
    let mut fixture = Fixture::new();
    fixture
        .shell
        .run(b"RCRS_HISTORY_SIZE=25; RCRS_HISTORY_PERSIST=0")
        .unwrap();
    let mut prefs = fixture.initialize("");
    let number = |n: usize| Value::Number(n.to_string());
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set("history.capacity".into(), number(8), None),
                PreferenceEdit::Set("history.retention".into(), number(50), None),
            ]),
        )
        .unwrap();
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("history.capacity".into(), number(2)),
        )
        .unwrap();
    assert_eq!(prefs.history_capacity(), 2);
    assert_eq!(
        fixture.shell.variable(b"RCRS_HISTORY_SIZE").unwrap(),
        ["25"]
    );
    assert_eq!(prefs.history_retention(), 50);
    let before = fs::read(fixture.path()).unwrap();
    let error = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Try("history.capacity".into(), number(0)),
                PreferenceEdit::Try("history.retention".into(), number(1)),
            ]),
        )
        .unwrap_err();
    assert!(error.message.contains("shared journal policy"));
    assert_eq!(prefs.history_capacity(), 2);
    assert_eq!(prefs.history_retention(), 50);
    assert_eq!(fs::read(fixture.path()).unwrap(), before);
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Reset("history.capacity".into(), Some(number(8))),
        )
        .unwrap();
    assert_eq!(prefs.history_capacity(), 25);
    assert_eq!(prefs.history_retention(), 50);
    let row = prefs
        .rows(&fixture.shell, &fixture.themes, &fixture.completions)
        .into_iter()
        .find(|row| row.id == "history.retention")
        .unwrap();
    assert_eq!(row.effective, number(50));
    assert!(row.shared_only);
    assert!(row.writable);
}

#[test]
fn word_list_preferences_preserve_arguments_and_restore_original_variables() {
    let mut fixture = Fixture::new();
    fixture
        .shell
        .run(b"VISUAL=(); EDITOR=(/bin/echo fallback); prompt=('original> ' 'continued> ')")
        .unwrap();
    let mut prefs = fixture.initialize("# executable source\n");
    let command = words_value(&[
        "/bin/sh".into(),
        "-c".into(),
        "two words".into(),
        "".into(),
        "{file}".into(),
    ]);
    let prompt = words_value(&["new> ".into(), "".into()]);
    let editor = "editor.external-command";
    let prompts = "appearance.prompt";
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set(editor.into(), command.clone(), None),
                PreferenceEdit::Set(prompts.into(), prompt.clone(), None),
            ]),
        )
        .unwrap();
    assert_eq!(
        words_value(&super::super::buffer_editor::editor_command(&fixture.shell)),
        command
    );
    assert_eq!(
        words_value(&super::super::prompt_words(&fixture.shell)),
        prompt
    );
    let stored =
        parse_profile(&fs::read(fixture.path()).unwrap(), fixture.shell.dialect()).unwrap();
    assert_eq!(stored.values[editor], command);
    assert_eq!(stored.values[prompts], prompt);

    fixture.shell.run(b"VISUAL=(/bin/cat 'local arg')").unwrap();
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(
        prefs.states[editor].local,
        Some(words_value(&["/bin/cat".into(), "local arg".into()]))
    );
    fixture
        .edit(&mut prefs, PreferenceEdit::Follow(editor.into()))
        .unwrap();
    assert_eq!(
        words_value(&super::super::buffer_editor::editor_command(&fixture.shell)),
        command
    );
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Reset(editor.into(), Some(command)),
                PreferenceEdit::Reset(prompts.into(), Some(prompt)),
            ]),
        )
        .unwrap();
    assert_eq!(fixture.shell.variable(b"VISUAL"), Some(Vec::new()));
    assert_eq!(
        super::super::buffer_editor::editor_command(&fixture.shell),
        ["/bin/echo", "fallback"]
    );
    assert_eq!(
        fixture.shell.variable(b"prompt").unwrap(),
        ["original> ", "continued> "]
    );
    assert!(
        fs::read_to_string(fixture.path())
            .unwrap()
            .starts_with("# executable source\n")
    );
}

#[test]
fn picker_provider_choices_follow_functions_and_missing_saved_references_recover() {
    let mut fixture = Fixture::new();
    fixture
        .shell
        .run(b"fn baseline { yield {{}} }; rcrs_picker_provider=baseline")
        .unwrap();
    let mut prefs =
        fixture.initialize("config preferences {{ version: 2, 'picker.provider': 'future' }}\n");
    let row = |fixture: &Fixture, prefs: &Preferences| {
        prefs
            .rows(&fixture.shell, &fixture.themes, &fixture.completions)
            .into_iter()
            .find(|row| row.id == "picker.provider")
            .unwrap()
    };
    let initial = row(&fixture, &prefs);
    assert_eq!(initial.effective, string("baseline"));
    assert!(initial.pending.is_some());
    assert!(initial.choices.contains(&string("baseline")));
    fixture.shell.run(b"fn future { yield {{}} }").unwrap();
    fixture.refresh(&mut prefs).unwrap();
    let resolved = row(&fixture, &prefs);
    assert_eq!(resolved.effective, string("future"));
    assert!(resolved.pending.is_none());
    assert!(resolved.choices.contains(&string("future")));
    assert!(
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Try("picker.provider".into(), string("missing"))
            )
            .is_err()
    );
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("picker.provider".into(), string("")),
        )
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"rcrs_picker_provider"),
        Some(Vec::new())
    );
    fixture
        .edit(&mut prefs, PreferenceEdit::Follow("picker.provider".into()))
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"rcrs_picker_provider").unwrap(),
        ["future"]
    );
}

#[test]
fn saved_external_editor_tracks_availability_without_overwriting_startup_fallback() {
    use std::os::unix::fs::PermissionsExt;

    let mut fixture = Fixture::new();
    fixture.shell.run(b"VISUAL=(/bin/cat)").unwrap();
    let editor = fixture.directory.join("future-editor");
    let command = words_value(&[editor.clone().into_os_string(), "{file}".into()]);
    let profile = format!(
        "config preferences {{{{ version: 2, 'editor.external-command': {} }}}}\n",
        rcrs::data::encode("rcrs", &command).unwrap()
    );
    let mut prefs = fixture.initialize(&profile);
    let get_row = |fixture: &Fixture, prefs: &Preferences| {
        prefs
            .rows(&fixture.shell, &fixture.themes, &fixture.completions)
            .into_iter()
            .find(|row| row.id == "editor.external-command")
            .unwrap()
    };
    assert!(get_row(&fixture, &prefs).pending.is_some());
    assert_eq!(
        super::super::buffer_editor::editor_command(&fixture.shell),
        ["/bin/cat"]
    );
    fs::write(&editor, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&editor, fs::Permissions::from_mode(0o700)).unwrap();
    fixture.refresh(&mut prefs).unwrap();
    assert!(get_row(&fixture, &prefs).pending.is_none());
    assert_eq!(
        words_value(&super::super::buffer_editor::editor_command(&fixture.shell)),
        command
    );
    fs::remove_file(&editor).unwrap();
    fixture.refresh(&mut prefs).unwrap();
    assert!(get_row(&fixture, &prefs).pending.is_some());
    assert_eq!(
        super::super::buffer_editor::editor_command(&fixture.shell),
        ["/bin/cat"]
    );
    assert_eq!(fs::read_to_string(fixture.path()).unwrap(), profile);
}

#[test]
fn collection_preferences_preserve_startup_entries_and_live_overrides() {
    let mut fixture = Fixture::new();
    fixture
        .shell
        .run(b"rcrs_abbreviations=(hi 'echo startup' other 'echo untouched')")
        .unwrap();
    let startup_command = ["editor".into(), "forward-char".into()];
    fixture
        .keys
        .bindings
        .borrow_mut()
        .set_explicit_binding(BindingMap::Emacs, "ctrl-o", Some((&startup_command, false)))
        .unwrap();
    let mut prefs = fixture.initialize("# preserve\n");
    let key = "binding.emacs.ctrl-o";
    let abbr = "abbreviation.hi";
    let command = vec!["editor".into(), "backward-char".into()];
    let value = binding_value(&command, false);
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Set(key.into(), value.clone(), None),
                PreferenceEdit::Set(abbr.into(), remove(), None),
            ]),
        )
        .unwrap();
    assert_eq!(
        fixture
            .keys
            .bindings
            .borrow()
            .explicit_binding(BindingMap::Emacs, "ctrl-o")
            .unwrap(),
        Some((command, false))
    );
    assert_eq!(abbreviation_value(&fixture.shell, "hi"), remove());
    assert_eq!(
        abbreviation_value(&fixture.shell, "other"),
        string("echo untouched")
    );
    fixture
        .shell
        .run(b"rcrs_abbreviations=(other 'echo untouched' local 'echo new')")
        .unwrap();
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(
        prefs.states["abbreviation.local"].local,
        Some(string("echo new"))
    );
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Batch(vec![
                PreferenceEdit::Reset(key.into(), Some(value)),
                PreferenceEdit::Reset(abbr.into(), Some(remove())),
            ]),
        )
        .unwrap();
    assert_eq!(
        fixture
            .keys
            .bindings
            .borrow()
            .explicit_binding(BindingMap::Emacs, "ctrl-o")
            .unwrap(),
        Some((startup_command.to_vec(), false))
    );
    assert_eq!(
        abbreviation_value(&fixture.shell, "hi"),
        string("echo startup")
    );
    assert_eq!(
        abbreviation_value(&fixture.shell, "local"),
        string("echo new")
    );
    assert!(
        fs::read_to_string(fixture.path())
            .unwrap()
            .starts_with("# preserve\n")
    );
}

#[test]
fn binding_conflicts_reject_the_entire_collection_transaction() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize("");
    let binding = binding_value(&["editor".into(), "backward-char".into()], false);
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("binding.emacs.ctrl-o".into(), binding.clone()),
        )
        .unwrap();
    let result = fixture.edit(
        &mut prefs,
        PreferenceEdit::Batch(vec![
            PreferenceEdit::Set("binding.emacs.ctrl-o a".into(), binding, None),
            PreferenceEdit::Set("abbreviation.xx".into(), string("echo failure"), None),
            PreferenceEdit::Set("history.private".into(), Value::Bool(true), None),
        ]),
    );
    assert!(result.unwrap_err().message.contains("conflicts"));
    assert_eq!(fs::read_to_string(fixture.path()).unwrap(), "");
    assert_eq!(abbreviation_value(&fixture.shell, "xx"), remove());
    assert_eq!(fixture.shell.variable(b"rcrs_history_private"), None);
    assert!(
        fixture
            .keys
            .bindings
            .borrow()
            .explicit_binding(BindingMap::Emacs, "ctrl-o a")
            .unwrap()
            .is_none()
    );
}

#[test]
fn shared_changes_follow_precedence_and_restore_startup_binding() {
    let mut fixture = Fixture::new();
    fixture
        .shell
        .set_variable_arguments(b"rcrs_keymap", Some(Vec::new()));
    let mut prefs = fixture.initialize(
        "config preferences {{\n version: 2,\n 'editor.keymap': 'vi',\n 'completion.matching': 'smart'\n}}\n",
    );
    assert_eq!(fixture.shell.variable(b"rcrs_keymap").unwrap(), ["vi"]);
    assert!(fixture.completions.smart_matching());
    fixture.shell.run(b"rcrs_keymap=emacs").unwrap();
    fixture.write("config preferences {{\n version: 2,\n 'editor.keymap': 'vi'\n}}\n");
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(prefs.states["editor.keymap"].local, Some(string("emacs")));
    assert!(!fixture.completions.smart_matching());
    fixture
        .edit(&mut prefs, PreferenceEdit::Follow("editor.keymap".into()))
        .unwrap();
    assert_eq!(fixture.shell.variable(b"rcrs_keymap").unwrap(), ["vi"]);
    fixture.write("");
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(fixture.shell.variable(b"rcrs_keymap"), Some(Vec::new()));
}

#[test]
fn invalid_revision_retains_previous_values_and_pending_theme_recovers() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize(
        "config preferences {{\n version: 2,\n 'appearance.theme': 'custom',\n 'history.private': true\n}}\n",
    );
    assert_eq!(fixture.themes.active_name(), "workbench");
    assert_eq!(
        fixture.shell.variable(b"rcrs_history_private").unwrap(),
        ["1"]
    );
    fixture.write("config preferences {{\n version: 2,\n 'appearance.theme': 'starship',\n 'history.private': 'invalid'\n}}\n");
    assert!(fixture.refresh(&mut prefs).is_err());
    assert_eq!(fixture.themes.active_name(), "workbench");
    assert_eq!(
        fixture.shell.variable(b"rcrs_history_private").unwrap(),
        ["1"]
    );
    fixture.write(
        "config preferences {{\n version: 2,\n 'appearance.theme': 'custom',\n 'history.private': false\n}}\n",
    );
    fixture
        .themes
        .command(&["define".into(), "custom".into()])
        .unwrap();
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(fixture.themes.active_name(), "custom");
    assert_eq!(
        fixture.shell.variable(b"rcrs_history_private").unwrap(),
        ["0"]
    );
}

#[test]
fn stale_save_preserves_local_value_and_reset_restores_unset_binding() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize("# comment without final newline");
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("navigation.autocd".into(), Value::Bool(true)),
        )
        .unwrap();
    assert!(fixture.shell.autocd_enabled());
    fixture.write("# comment without final newline\nconfig preferences {{\n version: 2,\n 'navigation.autocd': false\n}}\n");
    assert!(
        fixture
            .edit(
                &mut prefs,
                PreferenceEdit::Set("navigation.autocd".into(), Value::Bool(true), None)
            )
            .is_err()
    );
    assert!(fixture.shell.autocd_enabled());
    fixture.refresh(&mut prefs).unwrap();
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Reset("navigation.autocd".into(), Some(Value::Bool(false))),
        )
        .unwrap();
    assert_eq!(fixture.shell.variable(b"rcrs_autocd"), None);
    assert!(!prefs.executable_changed);
}
const ARGUMENT_ROUTE: &str = "menu.route.completion.argument";
const CUSTOM_ROUTE: &str = "menu.route.picker.custom.context";

fn define_menu(fixture: &Fixture, name: &str) {
    fixture
        .menus
        .borrow_mut()
        .define(name, &Value::Dict(Vec::new()))
        .unwrap();
}

fn menu_command(fixture: &Fixture, args: &[&str]) {
    fixture
        .menus
        .borrow_mut()
        .command(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
        .unwrap();
}

#[test]
fn menu_routes_preserve_inheritance_and_independent_startup_baselines() {
    let mut fixture = Fixture::new();
    let mut second = Fixture::new();
    for f in [&fixture, &second] {
        define_menu(f, "custom");
        menu_command(f, &["use", "completion", "custom"]);
    }
    menu_command(&second, &["use", "completion.argument", "stock"]);
    let mut prefs = fixture.initialize("");
    let mut other = second.initialize("");
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Set(ARGUMENT_ROUTE.into(), string("stock"), None),
        )
        .unwrap();
    let source = fs::read_to_string(fixture.path()).unwrap();
    second.write(&source);
    second.refresh(&mut other).unwrap();
    assert_eq!(
        fixture.menus.borrow().explicit_route("completion.argument"),
        Some("stock")
    );
    assert_eq!(
        second.menus.borrow().explicit_route("completion.argument"),
        Some("stock")
    );

    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Set(ARGUMENT_ROUTE.into(), inherit(), Some(string("stock"))),
        )
        .unwrap();
    second.write(&fs::read_to_string(fixture.path()).unwrap());
    second.refresh(&mut other).unwrap();
    assert_eq!(other.states[ARGUMENT_ROUTE].saved, Some(inherit()));
    assert_eq!(
        fixture.menus.borrow().resolve("completion.argument").name,
        "custom"
    );
    assert_eq!(
        second.menus.borrow().resolve("completion.argument").name,
        "custom"
    );

    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Reset(ARGUMENT_ROUTE.into(), Some(inherit())),
        )
        .unwrap();
    second.write(&fs::read_to_string(fixture.path()).unwrap());
    second.refresh(&mut other).unwrap();
    assert_eq!(
        fixture.menus.borrow().explicit_route("completion.argument"),
        None
    );
    assert_eq!(
        second.menus.borrow().explicit_route("completion.argument"),
        Some("stock")
    );
    assert_eq!(
        fixture.menus.borrow().explicit_route("completion"),
        Some("custom")
    );
    assert_eq!(
        second.menus.borrow().explicit_route("completion"),
        Some("custom")
    );
}

#[test]
fn custom_routes_discover_direct_overrides_and_pending_frontends() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize(
        "config preferences {{ version: 2, 'menu.route.picker.custom.context': 'future' }}\n",
    );
    assert!(prefs.route_ids().any(|id| id == CUSTOM_ROUTE));
    assert_eq!(
        fixture.menus.borrow().resolve("picker.custom.context").name,
        "stock"
    );
    assert!(
        prefs
            .rows(&fixture.shell, &fixture.themes, &fixture.completions)
            .iter()
            .any(|row| row.id == CUSTOM_ROUTE && row.pending.is_some())
    );
    define_menu(&fixture, "future");
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(
        fixture
            .menus
            .borrow()
            .explicit_route("picker.custom.context"),
        Some("future")
    );
    let generation = fixture.menus.borrow().route_generation();
    menu_command(&fixture, &["use", "picker.custom.context", "future"]);
    assert_eq!(fixture.menus.borrow().route_generation(), generation);
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(prefs.states[CUSTOM_ROUTE].local, None);
    menu_command(&fixture, &["reset", "picker.custom.context"]);
    assert_ne!(fixture.menus.borrow().route_generation(), generation);
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(prefs.states[CUSTOM_ROUTE].local, Some(inherit()));
    fixture.write(
        "config preferences {{ version: 2, 'menu.route.picker.custom.context': 'stock' }}\n",
    );
    fixture.refresh(&mut prefs).unwrap();
    assert_eq!(
        fixture
            .menus
            .borrow()
            .explicit_route("picker.custom.context"),
        None
    );
    fixture
        .edit(&mut prefs, PreferenceEdit::Follow(CUSTOM_ROUTE.into()))
        .unwrap();
    assert_eq!(
        fixture
            .menus
            .borrow()
            .explicit_route("picker.custom.context"),
        Some("stock")
    );

    menu_command(&fixture, &["use", "picker.other", "future"]);
    fixture.refresh(&mut prefs).unwrap();
    assert!(prefs.route_ids().any(|id| id == "menu.route.picker.other"));
    fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Follow("menu.route.picker.other".into()),
        )
        .unwrap();
    assert_eq!(fixture.menus.borrow().explicit_route("picker.other"), None);
}

#[test]
fn config_apply_validates_route_and_scalar_changes_as_one_batch() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize("");
    let patch = |route: Value, local: bool| {
        let mut args = vec![Argument::Word("apply".into())];
        if local {
            args.push(Argument::Word("--local".into()));
        }
        args.push(Argument::Value(Value::Dict(vec![
            ("history.private".into(), Value::Bool(true)),
            (ARGUMENT_ROUTE.into(), route),
        ])));
        args
    };
    for local in [false, true] {
        let result = prefs.command(
            &mut fixture.shell,
            &mut fixture.themes,
            &mut fixture.completions,
            &patch(string("missing"), local),
        );
        assert!(result.is_err());
        assert_eq!(fixture.shell.variable(b"rcrs_history_private"), None);
        assert_eq!(
            fixture.menus.borrow().explicit_route("completion.argument"),
            None
        );
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), "");
    }
    prefs
        .command(
            &mut fixture.shell,
            &mut fixture.themes,
            &mut fixture.completions,
            &patch(string("stock"), false),
        )
        .unwrap();
    assert_eq!(
        fixture.shell.variable(b"rcrs_history_private").unwrap(),
        ["1"]
    );
    assert_eq!(
        fixture.menus.borrow().explicit_route("completion.argument"),
        Some("stock")
    );
    let profile =
        parse_profile(&fs::read(fixture.path()).unwrap(), fixture.shell.dialect()).unwrap();
    assert_eq!(profile.values["history.private"], Value::Bool(true));
    assert_eq!(profile.values[ARGUMENT_ROUTE], string("stock"));

    prefs
        .command(
            &mut fixture.shell,
            &mut fixture.themes,
            &mut fixture.completions,
            &patch(Value::Dict(vec![("inherit".into(), string("true"))]), true),
        )
        .unwrap();
    assert_eq!(
        fixture.menus.borrow().explicit_route("completion.argument"),
        None
    );
    assert_eq!(prefs.states[ARGUMENT_ROUTE].saved, Some(string("stock")));
    assert_eq!(prefs.states[ARGUMENT_ROUTE].local, Some(inherit()));
    assert_eq!(
        prefs.states["history.private"].local,
        Some(Value::Bool(true))
    );
}

#[test]
fn route_and_scalar_batch_conflict_preserves_every_runtime_value() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize("");
    fixture
        .write("config preferences {{ version: 2, 'menu.route.completion.argument': 'stock' }}\n");
    let result = fixture.edit(
        &mut prefs,
        PreferenceEdit::Batch(vec![
            PreferenceEdit::Set("history.private".into(), Value::Bool(true), None),
            PreferenceEdit::Set(ARGUMENT_ROUTE.into(), inherit(), None),
            PreferenceEdit::Try("navigation.autocd".into(), Value::Bool(true)),
        ]),
    );
    assert!(result.is_err());
    assert_eq!(fixture.shell.variable(b"rcrs_history_private"), None);
    assert_eq!(
        fixture.menus.borrow().explicit_route("completion.argument"),
        None
    );
    assert!(!fixture.shell.autocd_enabled());
    let profile =
        parse_profile(&fs::read(fixture.path()).unwrap(), fixture.shell.dialect()).unwrap();
    assert_eq!(profile.values.len(), 1);
    assert_eq!(profile.values[ARGUMENT_ROUTE], string("stock"));
}

#[test]
fn every_preference_row_emits_its_expected_control_descriptor() {
    use rcrs::editor::{
        PreferenceControl, PreferencePreview, PreferenceTextKind, PreferenceWordKind,
    };

    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize("");
    prefs
        .ensure_entry(
            "binding.emacs.ctrl-o",
            &mut fixture.shell,
            &fixture.themes,
            &fixture.completions,
        )
        .unwrap();
    prefs
        .ensure_entry(
            "abbreviation.ll",
            &mut fixture.shell,
            &fixture.themes,
            &fixture.completions,
        )
        .unwrap();
    prefs
        .ensure_entry(
            "environment.CUSTOM",
            &mut fixture.shell,
            &fixture.themes,
            &fixture.completions,
        )
        .unwrap();
    prefs
        .ensure_entry(
            "environment.MANPATH",
            &mut fixture.shell,
            &fixture.themes,
            &fixture.completions,
        )
        .unwrap();

    let rows = prefs.rows(&fixture.shell, &fixture.themes, &fixture.completions);
    let by_id = |id: &str| {
        rows.iter()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("missing row {id}"))
    };

    assert_eq!(
        by_id("appearance.theme").control,
        PreferenceControl::Choice {
            picker_context: "picker.preferences.theme",
            empty_label: None,
            preview: PreferencePreview::Theme,
            hint: None,
        }
    );
    assert_eq!(
        by_id("appearance.glyphs").control,
        PreferenceControl::Choice {
            picker_context: "picker.preferences.enum",
            empty_label: None,
            preview: PreferencePreview::Theme,
            hint: None,
        }
    );
    assert_eq!(
        by_id("appearance.color").control,
        PreferenceControl::Choice {
            picker_context: "picker.preferences.enum",
            empty_label: None,
            preview: PreferencePreview::Color,
            hint: None,
        }
    );
    assert_eq!(
        by_id("system.terminal-integration").control,
        PreferenceControl::Choice {
            picker_context: "picker.preferences.enum",
            empty_label: None,
            preview: PreferencePreview::None,
            hint: Some("Changes take effect at the next prompt boundary."),
        }
    );
    assert_eq!(
        by_id("appearance.prompt").control,
        PreferenceControl::Words {
            kind: PreferenceWordKind::Prompt,
            escaped: false,
        }
    );
    assert_eq!(
        by_id("editor.external-command").control,
        PreferenceControl::Words {
            kind: PreferenceWordKind::Command,
            escaped: false,
        }
    );
    assert_eq!(
        by_id("completion.trusted-directories").control,
        PreferenceControl::Words {
            kind: PreferenceWordKind::Directories,
            escaped: false,
        }
    );
    assert_eq!(
        by_id("environment.ifs").control,
        PreferenceControl::Words {
            kind: PreferenceWordKind::Environment,
            escaped: true,
        }
    );
    assert_eq!(
        by_id("environment.CUSTOM").control,
        PreferenceControl::Words {
            kind: PreferenceWordKind::Environment,
            escaped: false,
        }
    );
    assert_eq!(
        by_id("environment.MANPATH").control,
        PreferenceControl::Words {
            kind: PreferenceWordKind::Environment,
            escaped: false,
        }
    );
    assert_eq!(
        by_id("picker.provider").control,
        PreferenceControl::Choice {
            picker_context: "picker.preferences.provider",
            empty_label: Some("None (require explicit provider)"),
            preview: PreferencePreview::None,
            hint: None,
        }
    );
    assert_eq!(
        by_id("menu.route.completion").control,
        PreferenceControl::Choice {
            picker_context: "picker.preferences.menu",
            empty_label: None,
            preview: PreferencePreview::MenuRoute,
            hint: None,
        }
    );
    assert_eq!(
        by_id("editor.chord-timeout").control,
        PreferenceControl::Text {
            value_kind: PreferenceTextKind::Number,
            hint: Some("milliseconds · positive integer"),
        }
    );
    assert_eq!(
        by_id("history.capacity").control,
        PreferenceControl::Text {
            value_kind: PreferenceTextKind::Number,
            hint: Some("commands · 0 clears the local window and stops recording"),
        }
    );
    assert_eq!(
        by_id("history.retention").control,
        PreferenceControl::Text {
            value_kind: PreferenceTextKind::Number,
            hint: Some("journal entries · later compaction may discard older commands"),
        }
    );
    assert_eq!(
        by_id("history.persistence").control,
        PreferenceControl::Bool {
            hint: Some("Off keeps commands in this terminal's memory."),
        }
    );
    assert_eq!(
        by_id("history.private").control,
        PreferenceControl::Bool { hint: None }
    );
    assert_eq!(
        by_id("binding.emacs.ctrl-o").control,
        PreferenceControl::Binding {
            map: BindingMap::Emacs,
        }
    );
    assert_eq!(
        by_id("abbreviation.ll").control,
        PreferenceControl::Abbreviation
    );

    for row in &rows {
        let is_launch = row.timing == "launch";
        assert_eq!(
            row.control == PreferenceControl::ReadOnly,
            is_launch,
            "row {} timing={} control={:?}",
            row.id,
            row.timing,
            row.control
        );
        if is_launch {
            assert!(!row.writable && !row.shared_only, "{}", row.id);
        }
    }

    // Without an active profile, history.retention keeps its schema control
    // while runtime editability is gated by !writable && shared_only.
    let mut fixture_no_profile = Fixture::new();
    let no_profile = Preferences::initialize(
        None,
        &mut fixture_no_profile.shell,
        &mut fixture_no_profile.themes,
        &mut fixture_no_profile.completions,
        None,
        Rc::clone(&fixture_no_profile.menus),
        Rc::clone(&fixture_no_profile.keys),
    );
    let no_profile_rows = no_profile.rows(
        &fixture_no_profile.shell,
        &fixture_no_profile.themes,
        &fixture_no_profile.completions,
    );
    let retention = no_profile_rows
        .iter()
        .find(|row| row.id == "history.retention")
        .unwrap();
    assert_eq!(
        retention.control,
        PreferenceControl::Text {
            value_kind: PreferenceTextKind::Number,
            hint: Some("journal entries · later compaction may discard older commands"),
        }
    );
    assert!(!retention.writable);
    assert!(retention.shared_only);
}

#[test]
fn every_setting_declares_non_empty_domain_effects() {
    for pref in SETTINGS {
        assert!(
            pref.effects().any(),
            "static setting {} must declare at least one effect domain",
            pref.id
        );
    }
    for dynamic in [
        "binding.emacs.ctrl-o",
        "abbreviation.ll",
        "menu.route.completion",
        "environment.CUSTOM",
        "environment.MANPATH",
    ] {
        let pref = setting(dynamic).unwrap();
        assert!(
            pref.effects().any(),
            "dynamic setting {dynamic} must declare at least one effect domain"
        );
    }

    let theme = setting("appearance.theme").unwrap().effects();
    assert_eq!(
        theme,
        PreferenceEffects {
            prompt: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(!theme.resets_editor_overlays());

    let keymap = setting("editor.keymap").unwrap().effects();
    assert_eq!(
        keymap,
        PreferenceEffects {
            keymap: true,
            prompt: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(keymap.resets_editor_overlays());

    let binding = setting("binding.emacs.ctrl-o").unwrap().effects();
    assert_eq!(
        binding,
        PreferenceEffects {
            bindings: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(binding.resets_editor_overlays());

    let matching = setting("completion.matching").unwrap().effects();
    assert_eq!(
        matching,
        PreferenceEffects {
            completion: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(matching.resets_editor_overlays());

    for id in ["menu.route.completion", "picker.provider"] {
        let menus = setting(id).unwrap().effects();
        assert_eq!(
            menus,
            PreferenceEffects {
                menus: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(menus.resets_editor_overlays());
    }

    for id in ["environment.CUSTOM", "environment.MANPATH"] {
        let env = setting(id).unwrap().effects();
        assert_eq!(
            env,
            PreferenceEffects {
                environment: true,
                ..PreferenceEffects::NONE
            }
        );
        assert!(env.resets_editor_overlays());
    }

    let history = setting("history.private").unwrap().effects();
    assert_eq!(
        history,
        PreferenceEffects {
            history: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(!history.resets_editor_overlays());

    for id in [
        "editor.chord-timeout",
        "editor.prefix-hints",
        "abbreviation.ll",
        "editor.external-command",
        "navigation.autocd",
    ] {
        let editor = setting(id).unwrap().effects();
        assert_eq!(
            editor,
            PreferenceEffects {
                editor: true,
                ..PreferenceEffects::NONE
            },
            "unexpected effects for {id}"
        );
        assert!(!editor.resets_editor_overlays(), "{id}");
    }
}

#[test]
fn edits_and_refresh_report_exact_effects_retry_and_partial_errors() {
    let mut fixture = Fixture::new();
    let mut prefs = fixture.initialize("");

    assert_eq!(
        fixture.refresh(&mut prefs).unwrap(),
        PreferenceEffects::NONE
    );

    let completion_fx = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("completion.matching".into(), string("smart")),
        )
        .unwrap();
    assert_eq!(
        completion_fx,
        PreferenceEffects {
            completion: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(completion_fx.resets_editor_overlays());

    let history_fx = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("history.private".into(), Value::Bool(true)),
        )
        .unwrap();
    assert_eq!(
        history_fx,
        PreferenceEffects {
            history: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(!history_fx.resets_editor_overlays());

    let theme_fx = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("appearance.theme".into(), string("rc")),
        )
        .unwrap();
    assert_eq!(
        theme_fx,
        PreferenceEffects {
            prompt: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(!theme_fx.resets_editor_overlays());

    let chord_fx = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("editor.chord-timeout".into(), Value::Number("250".into())),
        )
        .unwrap();
    assert_eq!(
        chord_fx,
        PreferenceEffects {
            editor: true,
            ..PreferenceEffects::NONE
        }
    );
    assert!(!chord_fx.resets_editor_overlays());

    // Retrying history.persistence = true when already true still reports history effect.
    let retry_fx = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("history.persistence".into(), Value::Bool(true)),
        )
        .unwrap();
    assert!(retry_fx.history);
    assert!(prefs.take_history_retry());

    // plan_bindings replacement sets bindings = true.
    let binding_fx = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try(
                "binding.emacs.ctrl-o".into(),
                binding_value(&["editor".into(), "submit".into()], false),
            ),
        )
        .unwrap();
    assert!(binding_fx.bindings);
    assert!(binding_fx.resets_editor_overlays());

    // Direct legacy rcrs_bindings mutation observed via keys.sync_legacy sets bindings = true.
    fixture
        .shell
        .run(b"rcrs_bindings=(emacs ctrl-p submit)")
        .unwrap();
    let legacy_binding_fx = fixture.refresh(&mut prefs).unwrap();
    assert!(legacy_binding_fx.bindings);
    assert!(legacy_binding_fx.resets_editor_overlays());

    // Direct shell change followed by invalid profile on disk preserves partial effects in PreferenceError.
    fixture.shell.run(b"rcrs_keymap=vi").unwrap();
    fixture.write("config preferences {{ version: 2, invalid }}\n");
    let refresh_err = fixture.refresh(&mut prefs).unwrap_err();
    assert!(refresh_err.effects.keymap && refresh_err.effects.prompt);
    assert!(refresh_err.effects.resets_editor_overlays());

    // Direct shell change followed by failing edit preserves partial effects in PreferenceError.
    fixture.write("");
    fixture.refresh(&mut prefs).unwrap();
    fixture.shell.run(b"rcrs_history_private=0").unwrap();
    let edit_err = fixture
        .edit(
            &mut prefs,
            PreferenceEdit::Try("editor.chord-timeout".into(), Value::Number("0".into())),
        )
        .unwrap_err();
    assert!(edit_err.effects.history);

    // ensure_entry returns direct observation effects alongside the row.
    fixture.shell.run(b"rcrs_keymap=emacs").unwrap();
    let (row, ensure_fx) = prefs
        .ensure_entry(
            "environment.CUSTOM",
            &mut fixture.shell,
            &fixture.themes,
            &fixture.completions,
        )
        .unwrap();
    assert_eq!(row.id, "environment.CUSTOM");
    assert!(ensure_fx.keymap && ensure_fx.prompt);
}

#[test]
fn every_static_preference_setting_has_a_help_catalog_entry() {
    let context = rcrs::help_catalog::CatalogContext {
        dialect: Dialect::Plan9Port,
        native: true,
        interactive: true,
    };
    for setting in SETTINGS {
        let entry =
            rcrs::help_catalog::lookup(context, rcrs::help_catalog::Category::Setting, setting.id)
                .unwrap_or_else(|| panic!("missing help_catalog setting entry for {}", setting.id));
        assert!(
            entry.setting.is_some(),
            "setting {} missing structured setting metadata",
            setting.id
        );
    }
}
