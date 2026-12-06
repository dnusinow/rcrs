use std::io::Write;
use std::process::{Command, Stdio};

fn tutorial(args: &[&str], inputs: &str) -> (String, String, bool) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--tutorial"])
        .args(args)
        .env("NO_COLOR", "1")
        .env_remove("RCRS_TUTORIAL_COACH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(inputs.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
        output.status.success(),
    )
}

#[test]
fn paths_work_without_a_coach_and_track_progress() {
    let (text, err, ok) = tutorial(&[], "1\n:hint\n:solution\n:try\n:next\n:menu\n2\n:quit\n");
    assert!(ok, "{err}");
    assert!(text.contains("New to the command line"), "{text}");
    assert!(text.contains("New to rcrs"), "{text}");
    assert!(text.contains("Well done"), "{text}");
    assert!(text.contains("1 complete"), "{text}");
    assert!(!text.contains('\u{1b}'));
}

#[test]
fn coach_is_on_demand_and_adapted_drills_require_selection() {
    let dir = std::env::temp_dir().join(format!("rcrs-tutorial-coach-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let adapter = dir.join("adapter.sh");
    std::fs::write(&adapter, r#"#!/bin/sh
input=$(cat)
case "$input" in
  *'REQUEST: adapt'*)
    printf '%s\n' '{"title":"Say it","goal":"Print my tree","hint":"Use echo","solution":"echo oak","expected_stdout":"oak"}'
    ;;
  *)
    printf '%s\n' 'Coach addressed your question'
    ;;
esac
"#).unwrap();
    let (text, err, ok) = tutorial(
        &[
            "experienced",
            "--coach-command",
            "/bin/sh",
            adapter.to_str().unwrap(),
        ],
        ":ask what is a pipe?\n:adapt use trees\n:use\n:try\necho oak\n:quit\n",
    );
    let _ = std::fs::remove_dir_all(dir);
    assert!(ok, "{err}");
    assert!(text.contains("Coach addressed your question"), "{text}");
    assert!(text.contains("Say it"), "{text}");
    assert!(text.contains("review the suggestion"), "{text}");
    assert_eq!(text.matches("Well done").count(), 1, "{text}");
}

#[test]
fn tutorial_requires_a_foreground_prompt_as_a_builtin() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["-p", "-i"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"tutorial\necho still-reading\n")?;
            child.wait_with_output()
        })
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("foreground terminal prompt"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("still-reading"));
}

#[test]
fn all_shipped_solutions_match_their_exercises() {
    for track in ["beginner", "experienced"] {
        let (text, err, ok) = tutorial(&[track], &format!("{}:quit\n", ":try\n:next\n".repeat(7)));
        assert!(ok, "{track}: {err}");
        assert_eq!(text.matches("Well done").count(), 7, "{track}: {text}");
    }
}

#[test]
fn multiline_attempt_keeps_bindings_between_commands() {
    let (text, err, ok) = tutorial(
        &["beginner"],
        ":next\n:next\n:next\n:begin\ncolors=(red blue)\nprintf '%s\\n' $colors\n:run\n:quit\n",
    );
    assert!(ok, "{err}");
    assert!(text.contains("Well done"), "{text}");
}
