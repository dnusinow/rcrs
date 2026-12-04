use std::io::Write;
use std::process::{Command, Output, Stdio};

fn shell(source: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "--dialect=plan9port", "-i", "-p"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn bindings_can_be_inspected_as_data_and_reset() {
    let output = shell(
        "rcrs_keymap=vi
         rcrs_chord_timeout_ms=75
         bind chord vi-insert 'k j' editor vi-normal
         bind show 'k j' |> emit json
         bind reset vi-insert 'k j'
         bind list |> emit json
         bind maps |> emit json
         editor actions |> emit json
        ",
    );
    assert!(output.status.success(), "{output:?}");
    let text = std::str::from_utf8(&output.stdout).unwrap();
    let rows: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 4, "{text}");
    assert!(rows[0].to_string().contains("vi-normal"), "{text}");
    assert!(rows[0].to_string().contains("75"), "{text}");
    assert!(!rows[1].to_string().contains("\"chord\""), "{text}");
    assert!(rows[2].to_string().contains("history-search"), "{text}");
    assert!(rows[3].to_string().contains("submit"), "{text}");
}

#[test]
fn inspection_reports_the_completion_fallback_and_session_builtins() {
    let output = shell(
        "bind emacs ctrl-o editor submit
         bind show completion ctrl-o |> emit json
         whatis bind editor help\n",
    );
    assert!(output.status.success(), "{output:?}");
    let text = std::str::from_utf8(&output.stdout).unwrap();
    let mut lines = text.lines();
    let binding: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(binding["map"], "emacs");
    assert_eq!(binding["fallback_for"], "completion");
    assert_eq!(binding["command"], serde_json::json!(["editor", "submit"]));
    assert_eq!(
        lines.collect::<Vec<_>>(),
        ["builtin bind", "builtin editor", "builtin help"]
    );
}
