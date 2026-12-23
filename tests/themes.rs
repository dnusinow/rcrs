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
    assert_eq!(names.len(), 53);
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
        ThemeAction::Browse(vec![
            "custom".into(),
            "rc".into(),
            "starship".into(),
            "workbench".into()
        ])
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

fn preview_script(source: &str) -> std::process::Output {
    use std::io::Write;
    use std::process::{Command, Stdio};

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
        .write_all(source.as_bytes())
        .unwrap();
    shell.wait_with_output().unwrap()
}

#[test]
fn programmable_preview_returns_styled_slots_with_context_and_arguments() {
    let output = preview_script(
        "
            fn preview-demo {
                echo output-must-not-leak
                place=words{get cwd $3}
                yield {{
                    primary: {{ {{text: $1, style: {{fg: green}}}}, {{kind: line_break}}, {{text: $place}} }},
                    right: {{ {{text: right-marker}} }},
                    right_line: 1,
                    continuation: {{}}
                }}
            }
            layout={{
                {{record: prompt, name: preview-demo, args: {{'two words', ''}}}},
                {{record: segment, slot: continuation, kind: text, value: do-not-display}}
            }}
            theme define program $layout
            theme preview program
        ",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout.contains("primary: two words"), "{stdout}");
    assert!(stdout.contains("right-marker"), "{stdout}");
    assert!(
        stdout.contains(&std::env::current_dir().unwrap().display().to_string()),
        "{stdout}"
    );
    assert!(!stdout.contains("output-must-not-leak"), "{stdout}");
    assert!(!stdout.contains("do-not-display"), "{stdout}");
}

#[test]
fn invalid_programmable_preview_uses_the_declarative_fallback() {
    let output = preview_script(
        "
            fn malformed { yield {{primary: {{ {{text: wrong-field, wrong: true}} }} }} }
            theme define invalid -- segment primary text value fallback -- prompt malformed
            theme preview invalid
        ",
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("primary: fallback"),
        "{output:?}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("primary node 1"),
        "{output:?}"
    );
}

#[test]
fn preview_ignores_callbacks_for_slots_replaced_by_a_program() {
    let output = preview_script(
        "fn unused { false }
         fn success { yield {{primary: {{ {{text: rendered}} }} }} }
         theme define replaced -- segment primary function name unused -- prompt success
         theme preview replaced
        ",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"primary: rendered\ncontinuation:  \n");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("unused"));
}

#[test]
fn preview_escapes_control_bytes_in_program_output_and_diagnostics() {
    let output = preview_script(
        r#"fn safe-bytes {
            ifs='' { bytes=`{printf '\377\033'} }
            yield {{primary: {{ {{text: $bytes}} }} }}
        }
        theme define safe -- prompt safe-bytes
        theme preview safe
        fn bad-style {
            ifs='' { control=`{printf '\033[2J'} }
            yield {{primary: {{ {{text: example, style: $control}} }} }}
        }
        theme define invalid -- prompt bad-style
        theme preview invalid
        "#,
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains(r"primary: \xff\x1b"));
    assert!(String::from_utf8_lossy(&output.stderr).contains(r"undefined style \x1b[2J"));
    assert!(!output.stdout.contains(&0x1b));
    assert!(!output.stderr.contains(&0x1b));
}

#[test]
fn theme_context_exposes_a_current_structured_snapshot() {
    let output = preview_script(
        "rcrs_keymap=vi
         rcrs_prompt_glyphs=powerline
         false
         theme context |> emit json
         theme context |> get preview |> emit json
        ",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    let mut lines = stdout.lines();
    let context: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(
        context["cwd"],
        std::env::current_dir().unwrap().to_str().unwrap()
    );
    assert_eq!(
        context["status"],
        serde_json::json!({"code": 1, "failed": true, "words": ["1"]})
    );
    assert_eq!(context["mode"], "vi-insert");
    assert_eq!(context["glyphs"], "powerline");
    assert_eq!(context["color"], "none");
    assert_eq!(context["preview"], false);
    assert_eq!(context["columns"], 80);
    assert_eq!(context["rows"], 24);
    assert!(context["duration_ms"].is_u64());
    assert_eq!(
        context["jobs"],
        serde_json::json!({"active": 0, "stopped": 0})
    );
    assert_eq!(lines.collect::<Vec<_>>(), ["false"]);
}

#[test]
fn theme_context_can_be_serialized_inside_a_pipe_or_command_substitution() {
    let output = preview_script(
        "false
         {theme context |> emit json} | cat
         ifs='' { snapshot=`{theme context |> emit json} }
         printf '%s' $snapshot
        ",
    );
    assert!(output.status.success(), "{output:?}");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("theme:"),
        "{output:?}"
    );
    let snapshots: Vec<serde_json::Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(snapshots.len(), 2, "{output:?}");
    assert_eq!(snapshots[0]["status"]["failed"], true);
    assert_eq!(snapshots[1]["status"]["failed"], false);
    assert_eq!(snapshots[0]["cwd"], snapshots[1]["cwd"]);
}
