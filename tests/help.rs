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
        .args(["-c", "help theme context |> emit json"])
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
            "help list |> emit json; help editor vi-normal |> emit json",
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
        .args([
            "-c",
            "path=(.); fn cd { echo shadow }; help cd |> emit json",
        ])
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
