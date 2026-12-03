use std::{collections::HashMap, ffi::OsString, path::PathBuf, time::Duration};

use rcrs::themes::{PromptContext, Slot, ThemeAction, ThemeManager};

fn command(themes: &mut ThemeManager, words: &[&str]) -> Result<ThemeAction, String> {
    let words = words.iter().map(OsString::from).collect::<Vec<_>>();
    themes.command(&words)
}

#[test]
fn bundled_themes_validate_and_preserve_custom_overrides() {
    let mut themes = ThemeManager::new();
    themes.load_bundled().unwrap();
    let ThemeAction::List(names) = command(&mut themes, &["list"]).unwrap() else {
        panic!("expected theme names");
    };
    assert_eq!(names.len(), 52);
    for representative in ["robbyrussell", "bobby", "bobthefish", "tide-lean"] {
        assert!(names.iter().any(|name| name == representative));
    }
    let context = PromptContext {
        cwd: "/home/lea/project".into(),
        home: Some("/home/lea".into()),
        user: Some("lea".into()),
        host: Some("workstation".into()),
        git: Some(b"main".to_vec()),
        primary: "% ".into(),
        continuation: "> ".into(),
        ..PromptContext::default()
    };
    for name in names {
        let theme = themes.get(&name).unwrap();
        let primary = theme.render(Slot::Primary, &context, &HashMap::new());
        assert!(!primary.is_empty(), "empty bundled theme {name}");
    }
    command(
        &mut themes,
        &[
            "define",
            "robbyrussell",
            "--",
            "segment",
            "primary",
            "text",
            "value",
            "custom",
        ],
    )
    .unwrap();
    themes.load_bundled().unwrap();
    let output =
        themes
            .get("robbyrussell")
            .unwrap()
            .render(Slot::Primary, &context, &HashMap::new());
    assert_eq!(output[0].text, "custom");
}

#[test]
fn browse_lists_registered_themes_and_requires_a_terminal() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut themes = ThemeManager::new();
    command(&mut themes, &["define", "custom"]).unwrap();
    assert_eq!(
        command(&mut themes, &["browse"]).unwrap(),
        ThemeAction::Browse(vec!["custom".into(), "rc".into(), "workbench".into()])
    );
    assert!(command(&mut themes, &["browse", "custom"]).is_err());

    let mut shell = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    shell
        .stdin
        .take()
        .unwrap()
        .write_all(b"theme browse\n")
        .unwrap();
    let output = shell.wait_with_output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("theme: browse requires an interactive terminal")
    );
}

#[test]
fn bulk_definitions_preserve_values_and_publish_atomically() {
    let mut themes = ThemeManager::new();
    command(
        &mut themes,
        &[
            "define",
            "test",
            "--",
            "segment",
            "primary",
            "text",
            "value",
            "--",
            "style",
            "accent",
            "--",
            "style",
            "accent",
            "fg",
            "cyan",
            "--",
            "clear",
            "continuation",
        ],
    )
    .unwrap();
    command(&mut themes, &["use", "test"]).unwrap();
    assert!(
        command(
            &mut themes,
            &["define", "test", "--", "segment", "primary", "text"]
        )
        .is_err()
    );
    let context = PromptContext::default();
    let results = HashMap::new();
    assert_eq!(
        themes.active().render(Slot::Primary, &context, &results)[0].text,
        "--"
    );
    assert!(
        themes
            .active()
            .render(Slot::Continuation, &context, &results)
            .is_empty()
    );
}

#[test]
fn callbacks_keep_argv_and_escape_display_bytes() {
    let mut themes = ThemeManager::new();
    command(
        &mut themes,
        &[
            "define",
            "test",
            "--",
            "segment",
            "primary",
            "function",
            "name",
            "workspace",
            "arg",
            "two words",
            "arg",
            "",
            "prefix",
            "[",
            "suffix",
            "]",
        ],
    )
    .unwrap();
    command(&mut themes, &["use", "test"]).unwrap();
    let context = PromptContext::default();
    let requests = themes.active().requests(Slot::Primary, &context);
    assert_eq!(requests[0].args, ["two words", ""]);
    let results = HashMap::from([(requests[0].clone(), b"a\x1b\n\xff\n".to_vec())]);
    assert_eq!(
        themes.active().render(Slot::Primary, &context, &results)[0].text,
        "[a\\x1b\\n\\xff]"
    );
    assert!(
        themes
            .active()
            .render(Slot::Primary, &context, &HashMap::new())
            .is_empty()
    );
}

#[test]
fn live_style_edit_and_reserved_themes() {
    let mut themes = ThemeManager::new();
    assert!(command(&mut themes, &["define", "rc"]).is_err());
    assert!(command(&mut themes, &["clear", "workbench", "primary"]).is_err());
    command(&mut themes, &["define", "test"]).unwrap();
    command(&mut themes, &["use", "test"]).unwrap();
    command(
        &mut themes,
        &["segment", "test", "primary", "text", "value", "updated"],
    )
    .unwrap();
    assert_eq!(
        themes
            .active()
            .render(Slot::Primary, &PromptContext::default(), &HashMap::new())[0]
            .text,
        "updated"
    );
}

#[test]
fn workbench_shows_only_relevant_status_details() {
    let themes = ThemeManager::new();
    let workbench = themes.get("workbench").unwrap();
    let mut context = PromptContext {
        cwd: PathBuf::from("/home/dev/src/rcrs"),
        home: Some(PathBuf::from("/home/dev")),
        primary: "% ".into(),
        duration: Some(Duration::from_millis(1_999)),
        jobs: 1,
        ..PromptContext::default()
    };
    let results = HashMap::new();
    let render = |context: &PromptContext| {
        workbench
            .render(Slot::Primary, context, &results)
            .into_iter()
            .map(|run| run.text)
            .collect::<String>()
    };
    assert_eq!(render(&context), "~/src/rcrs % ");
    assert!(workbench.needs_git());
    context.git = Some(b"main".to_vec());
    context.status = 7;
    context.failed = true;
    context.duration = Some(Duration::from_millis(2_300));
    context.stopped_jobs = 1;
    assert_eq!(
        render(&context),
        "~/src/rcrs git:main !7 2.3s [1 stopped] % "
    );
}

#[test]
fn duration_segments_accept_a_millisecond_threshold() {
    let mut themes = ThemeManager::new();
    command(
        &mut themes,
        &[
            "define", "timing", "--", "segment", "primary", "duration", "min_ms", "500",
        ],
    )
    .unwrap();
    command(&mut themes, &["use", "timing"]).unwrap();
    let results = HashMap::new();
    for (duration, expected) in [
        (None, ""),
        (Some(Duration::from_millis(499)), ""),
        (Some(Duration::from_millis(500)), "500ms"),
        (Some(Duration::from_secs(63)), "1m 03s"),
    ] {
        let context = PromptContext {
            duration,
            ..PromptContext::default()
        };
        let rendered = themes.active().render(Slot::Primary, &context, &results);
        assert_eq!(
            rendered.into_iter().map(|run| run.text).collect::<String>(),
            expected
        );
    }
    assert!(
        command(
            &mut themes,
            &["segment", "timing", "primary", "duration", "min_ms", "-1"],
        )
        .is_err()
    );
}
