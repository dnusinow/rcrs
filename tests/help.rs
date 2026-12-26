use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

fn rcrs() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rcrs"));
    command.arg("--structured-data");
    command
}

#[test]
fn builtin_topics_are_available_to_noninteractive_data_pipes() {
    let output = rcrs()
        .args(["-c", "help theme context |> :to json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let topic: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(topic["name"], "theme context");
    assert_eq!(topic["kind"], "builtin");
    assert_eq!(topic["usage"], "theme context");
    assert!(topic["summary"].as_str().unwrap().contains("prompt"));
}

#[test]
fn help_lists_shell_actions_and_commands_in_a_stable_order() {
    let output = rcrs()
        .args([
            "-c",
            "help list |> :to json; help editor vi-normal |> :to json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut lines = stdout.lines();
    let inventory: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    let names: Vec<_> = inventory
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(names.contains(&"bind"));
    assert!(names.contains(&"help"));
    assert!(names.contains(&":to"));
    for retired in ["emit", "data", "data test", "data discard"] {
        assert!(!names.contains(&retired), "{retired}");
    }
    let topic: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(topic["name"], "editor vi-normal");
    assert_eq!(topic["kind"], "builtin");
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn help_shows_shadowed_definitions_without_running_external_commands() {
    let directory = Fixture(std::env::temp_dir().join(format!("rcrs-help-{}", std::process::id())));
    fs::create_dir_all(&directory.0).unwrap();
    let external = directory.0.join("cd");
    fs::write(&external, "#!/bin/sh\ntouch launched\n").unwrap();
    fs::set_permissions(&external, fs::Permissions::from_mode(0o755)).unwrap();
    let output = rcrs()
        .current_dir(&directory.0)
        .args(["-c", "path=(.); fn cd { echo shadow }; help cd |> :to json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let topic: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(topic["kind"], "function");
    let shadowed = topic["shadowed"].as_array().unwrap();
    assert_eq!(shadowed[0]["kind"], "builtin");
    assert_eq!(shadowed[1]["kind"], "external");
    assert!(shadowed[1]["path"].as_str().unwrap().ends_with("/cd"));
    assert!(!directory.0.join("launched").exists());
}

#[test]
fn interactive_help_prints_a_page_and_keeps_data_pipe_results_structured() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = rcrs()
        .args(["-p", "-i"])
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"help editor\nhelp editor yank-pop |> :to json\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("Usage  editor"), "{text}");
    assert!(text.contains("Related topics\n"), "{text}");
    assert!(text.contains("  editor yank-pop\n"), "{text}");
    assert!(!text.contains("{{"), "{text}");
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["name"], "editor yank-pop");
}

#[test]
fn bare_help_handles_plain_and_piped_output() {
    let output = rcrs()
        .args(["-c", "help | cat; help |> :to json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("help search"), "{text}");
    let home: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert!(
        home.as_array()
            .unwrap()
            .iter()
            .any(|topic| topic["name"] == "editor")
    );
}

#[test]
fn help_search_catalog_and_live_setting_queries_share_structured_topics() {
    let output = rcrs().args(["-c",
        "help search save draft |> :to json; rcrs_chord_timeout_ms=89; help setting rcrs_chord_timeout_ms |> :to json; help syntax data-pipe |> :to json",
    ]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut docs = stdout
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let matches = docs.next().unwrap();
    assert!(
        matches
            .as_array()
            .unwrap()
            .iter()
            .any(|topic| topic["name"] == "editor push-line")
    );
    let setting = docs.next().unwrap();
    assert_eq!(setting["default"], "120");
    assert_eq!(setting["effective"], "89");
    let syntax = docs.next().unwrap();
    assert_eq!(syntax["name"], "data-pipe");
    assert!(
        syntax["examples"]
            .as_array()
            .unwrap()
            .iter()
            .any(|example| example.as_str().unwrap().contains("|>"))
    );
}

#[test]
fn help_key_and_reverse_lookup_reflect_live_overrides() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = rcrs()
        .args(["-p", "-i"])
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            concat!(
                "bind emacs ctrl-o editor yank-pop\n",
                "help key ctrl-o |> :to json\n",
                "bind where-is editor yank-pop |> :to json\n",
                "help editor yank-pop |> :to json\n",
                "bind emacs ctrl-o editor yank\n",
                "bind where-is editor yank-pop |> :to json\n",
                "help setting RCRS_DIALECT |> :to json\n",
            )
            .as_bytes(),
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut docs = stdout
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let key = docs.next().unwrap();
    assert_eq!(key["source"], "user");
    assert_eq!(key["topic"], "editor yank-pop");
    assert_eq!(key["documentation"]["category"], "action");
    let has_ctrl_o = |entries: &Value| {
        entries
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["keys"] == "ctrl-o")
    };
    assert!(has_ctrl_o(&docs.next().unwrap()));
    assert!(
        docs.next().unwrap()["shortcuts"]
            .as_array()
            .unwrap()
            .contains(&Value::from("ctrl-o"))
    );
    assert!(!has_ctrl_o(&docs.next().unwrap()));
    assert_eq!(docs.next().unwrap()["timing"], "launch");
}

#[test]
fn data_operation_help_uses_explicit_formats_and_data_last_signatures() {
    let output = rcrs().args(["-c", "help :to |> :get usage |> :to json; help :update |> :get usage |> :to json; help :select-keys |> :get usage |> :to json; help :rename-keys |> :get usage |> :to json; help :conj |> :get usage |> :to json"]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"\":to FORMAT VALUE | :to --pretty rcrs VALUE\"\n\":update PATH FUNCTION VALUE\"\n\":select-keys KEYS DICT\"\n\":rename-keys RENAMES DICT\"\n\":conj [ITEM ...] VECTOR\"\n");
}

#[test]
fn batch_help_marks_native_session_commands_menu_and_config_unavailable() {
    let output = rcrs()
        .args([
            "-c",
            "help menu |> :to json; help config |> :to json; help list |> :to json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut lines = stdout.lines();
    let menu: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(menu["name"], "menu");
    assert_eq!(menu["kind"], "builtin");
    assert_eq!(menu["available"], false);

    let config: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(config["name"], "config");
    assert_eq!(config["kind"], "builtin");
    assert_eq!(config["available"], false);

    let inventory: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    let entries = inventory.as_array().unwrap();
    for name in ["menu", "config"] {
        let entry = entries
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing {name} in batch help list"));
        assert_eq!(entry["available"], false, "{name}: {entry}");
    }
}

#[test]
fn whatis_reports_core_builtins_accurately_across_dialects_and_modes() {
    let plan9_native = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--dialect=plan9port",
            "--structured-data",
            "-c",
            "whatis true false rfork",
        ])
        .output()
        .unwrap();
    assert!(plan9_native.status.success(), "{plan9_native:?}");
    assert_eq!(
        String::from_utf8(plan9_native.stdout).unwrap(),
        "builtin true\nbuiltin false\nbuiltin rfork\n"
    );

    let plan9_classic = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--dialect=plan9port",
            "--rc-compat",
            "-c",
            "whatis true false rfork",
        ])
        .output()
        .unwrap();
    assert!(plan9_classic.status.success(), "{plan9_classic:?}");
    assert_eq!(
        String::from_utf8(plan9_classic.stdout).unwrap(),
        "builtin true\nbuiltin false\nbuiltin rfork\n"
    );

    let plan9_no_umask = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--dialect=plan9port",
            "--rc-compat",
            "-c",
            "path=(); whatis umask",
        ])
        .output()
        .unwrap();
    assert!(!plan9_no_umask.status.success(), "{plan9_no_umask:?}");

    let plan9_no_return = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--dialect=plan9port",
            "--rc-compat",
            "-c",
            "path=(); whatis return",
        ])
        .output()
        .unwrap();
    assert!(!plan9_no_return.status.success(), "{plan9_no_return:?}");

    let rakitzis_classic = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--dialect=rakitzis",
            "--rc-compat",
            "-c",
            "whatis -b true false echo umask return",
        ])
        .output()
        .unwrap();
    assert!(rakitzis_classic.status.success(), "{rakitzis_classic:?}");
    assert_eq!(
        String::from_utf8(rakitzis_classic.stdout).unwrap(),
        "builtin true\nbuiltin false\nbuiltin echo\nbuiltin umask\nbuiltin return\n"
    );

    let rakitzis_no_rfork = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--dialect=rakitzis", "--rc-compat", "-c", "whatis -b rfork"])
        .output()
        .unwrap();
    assert!(!rakitzis_no_rfork.status.success(), "{rakitzis_no_rfork:?}");

    let mut plain = rcrs::core::Shell::new(rcrs::core::Dialect::Plan9Port, "rcrs".into(), vec![]);
    plain
        .run(b"path=(); whatis jobs fg bg >/dev/null >[2]/dev/null")
        .unwrap();
    assert_ne!(plain.status(), 0);

    let mut with_jobs =
        rcrs::core::Shell::new(rcrs::core::Dialect::Plan9Port, "rcrs".into(), vec![]);
    with_jobs.set_terminal(None).unwrap();
    with_jobs
        .run(b"path=(); whatis jobs fg bg >/dev/null >[2]/dev/null")
        .unwrap();
    assert_eq!(with_jobs.status(), 0);
}
