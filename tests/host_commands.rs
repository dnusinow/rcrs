use rcrs::core::{Argument, Dialect, Shell};
use rcrs::data::Value;
use std::cell::RefCell;
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::rc::Rc;

fn run_interactive(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(args)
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
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn unified_hook_supports_reentrant_structured_calls() {
    let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
    shell.set_structured_data(true);
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = Rc::clone(&seen);
    shell.set_builtin_handler(move |shell, args| match args {
        [Argument::Word(cmd), Argument::Value(Value::Dict(fields))] if cmd == "outer" => {
            log.borrow_mut().push(format!("outer:{}", fields.len()));
            if shell.run(b"inner {{nested: 2}}").is_err() {
                return Some(1);
            }
            Some(shell.status())
        }
        [Argument::Word(cmd), Argument::Value(Value::Dict(fields))] if cmd == "inner" => {
            log.borrow_mut().push(format!("inner:{}", fields.len()));
            shell.set_data_result(Value::Dict(fields.clone()));
            Some(0)
        }
        _ => None,
    });

    shell.run(b"outer {{top: 1}}").unwrap();
    assert_eq!(shell.status(), 0);
    assert_eq!(*seen.borrow(), vec!["outer:1", "inner:1"]);
}

#[test]
fn unified_hook_handles_builtin_shadow_with_dict_and_flat_vector_fallthrough() {
    let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
    shell.set_structured_data(true);
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let called_names = Rc::new(RefCell::new(Vec::<String>::new()));
    let typed_args = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = Rc::clone(&seen);
    let calls = Rc::clone(&called_names);
    let shapes = Rc::clone(&typed_args);
    shell.set_builtin_handler(move |shell, args| {
        let [Argument::Word(cmd), rest @ ..] = args else {
            return None;
        };
        let has_value = rest.iter().any(|arg| matches!(arg, Argument::Value(_)));
        calls.borrow_mut().push(format!(
            "{}:{}",
            cmd.to_string_lossy(),
            if has_value { "value" } else { "words" }
        ));
        if cmd != "typed" {
            return None;
        }
        if let [Argument::Value(Value::Dict(fields))] = rest {
            log.borrow_mut().push(format!("dict:{}", fields.len()));
            shell.set_data_result(Value::String("dict".into()));
            return Some(0);
        }
        if has_value {
            shapes.borrow_mut().push("fallback".into());
            return None;
        }
        let words: Vec<_> = rest
            .iter()
            .map(|arg| match arg {
                Argument::Word(word) => word.to_string_lossy().into_owned(),
                Argument::Value(_) => unreachable!(),
            })
            .collect();
        let summary = format!("words:{}", words.join(","));
        log.borrow_mut().push(summary.clone());
        shell.set_data_result(Value::String(summary));
        Some(0)
    });

    shell
        .run(
            b"fn typed { echo shadowed }; \
              builtin typed {{k: 1}}; \
              items={{a, b}}; \
              builtin typed $items",
        )
        .unwrap();
    assert_eq!(shell.status(), 0);
    assert_eq!(*seen.borrow(), vec!["dict:1", "words:a,b"]);
    assert_eq!(*typed_args.borrow(), vec!["fallback"]);
    assert!(
        !called_names
            .borrow()
            .iter()
            .any(|call| call == "builtin:value"),
        "builtin <cmd> $val fallthrough must not invoke the hook a second time with \"builtin\" before projection: {:?}",
        *called_names.borrow()
    );
}

#[test]
fn detach_interactive_clears_unified_hook_for_structured_and_word_calls() {
    let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
    shell.set_structured_data(true);
    let hits = Rc::new(RefCell::new(0usize));
    let count = Rc::clone(&hits);
    shell.set_builtin_handler(move |_, args| {
        let [Argument::Word(cmd), ..] = args else {
            return None;
        };
        if cmd != "probe" {
            return None;
        }
        *count.borrow_mut() += 1;
        Some(0)
    });

    shell.run(b"probe; probe {{a: 1}}").unwrap();
    assert_eq!(*hits.borrow(), 2);

    shell.detach_interactive();
    shell.run(b"path=(); probe >[2]/dev/null").unwrap();
    assert_ne!(shell.status(), 0);
    shell.run(b"path=(); probe {{a: 1}} >[2]/dev/null").unwrap();
    assert_ne!(shell.status(), 0);
    assert_eq!(*hits.borrow(), 2);

    // Forked subshell in an interactive session inherits the unified hook cleanly.
    let output = run_interactive(
        &["--structured-data", "-i"],
        "names=`{theme list}; echo $#names\n",
    );
    assert!(output.status.success(), "{output:?}");
    let count_str = String::from_utf8(output.stdout).unwrap();
    let parsed: usize = count_str.trim().parse().expect("theme count");
    assert!(
        parsed > 0,
        "expected bundled themes in subshell: {count_str}"
    );
}

#[test]
fn binary_builtin_menu_and_theme_bypass_function_shadow_with_dicts_and_vectors() {
    let output = run_interactive(
        &["--structured-data", "-i"],
        concat!(
            "fn menu { echo shadowed-menu }\n",
            "fn theme { echo shadowed-theme }\n",
            "builtin menu define custom {{offer: query}}\n",
            "builtin menu list |> :to json\n",
            "segs={{'--', segment, primary, text, value, 'vec> '}}\n",
            "builtin theme define vec-theme $segs\n",
            "layout={{ {{kind: text, value: 'dict> '}} }}\n",
            "builtin theme define dict-theme $layout\n",
            "builtin theme list\n",
        ),
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("shadowed-menu"), "{stdout}");
    assert!(!stdout.contains("shadowed-theme"), "{stdout}");
    assert!(stdout.contains("\"custom\""), "{stdout}");
    assert!(stdout.contains("vec-theme"), "{stdout}");
    assert!(stdout.contains("dict-theme"), "{stdout}");
}

#[test]
fn word_only_host_commands_reject_non_projectable_values_with_projection_error() {
    for cmd in ["bind $cb", "complete $cb", "help $cb"] {
        let output = run_interactive(
            &["--structured-data", "-i"],
            &format!("fn f {{}}; cb={{:ref f}}; {cmd}\n"),
        );
        assert!(!output.status.success(), "{cmd}: {output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("cannot project function to a shell word"),
            "{cmd} did not emit projection error: {stderr}"
        );
    }

    let batch = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "-c", "fn f {}; cb={:ref f}; help $cb"])
        .output()
        .unwrap();
    assert!(!batch.status.success(), "{batch:?}");
    let stderr = String::from_utf8(batch.stderr).unwrap();
    assert!(
        stderr.contains("cannot project function to a shell word"),
        "batch help did not emit projection error: {stderr}"
    );
}

#[test]
fn classic_interactive_help_errors_while_whatis_omits_help() {
    let whatis = run_interactive(&["--rc-compat", "-i"], "path=(); whatis help\n");
    assert!(!whatis.status.success(), "{whatis:?}");
    let whatis_stdout = String::from_utf8(whatis.stdout).unwrap();
    assert!(!whatis_stdout.contains("builtin help"), "{whatis_stdout}");

    let help = run_interactive(&["--rc-compat", "-i"], "help\n");
    assert!(!help.status.success(), "{help:?}");
    let stderr = String::from_utf8(help.stderr).unwrap();
    assert!(
        stderr.contains("help: structured data is unavailable in rc compatibility mode"),
        "{stderr}"
    );
}

#[test]
fn non_tty_interactive_session_omits_config_in_word_typed_and_whatis_forms() {
    let whatis = run_interactive(&["--structured-data", "-i"], "path=(); whatis config\n");
    assert!(!whatis.status.success(), "{whatis:?}");
    let whatis_stdout = String::from_utf8(whatis.stdout).unwrap();
    assert!(!whatis_stdout.contains("builtin config"), "{whatis_stdout}");

    let word = run_interactive(&["--structured-data", "-i"], "path=(); config list\n");
    assert!(!word.status.success(), "{word:?}");
    let word_stderr = String::from_utf8(word.stderr).unwrap();
    assert!(
        word_stderr.contains("config: No such file or directory"),
        "expected external lookup failure for word config without TTY: {word_stderr}"
    );

    let typed_dict = run_interactive(
        &["--structured-data", "-i"],
        "path=(); config apply {{'history.private': true}}\n",
    );
    assert!(!typed_dict.status.success(), "{typed_dict:?}");
    let typed_dict_stderr = String::from_utf8(typed_dict.stderr).unwrap();
    assert!(
        typed_dict_stderr.contains("config: No such file or directory"),
        "expected external lookup failure for projected dict config without TTY: {typed_dict_stderr}"
    );

    let typed_fn = run_interactive(
        &["--structured-data", "-i"],
        "fn f {}; cb={:ref f}; path=(); config apply $cb\n",
    );
    assert!(!typed_fn.status.success(), "{typed_fn:?}");
    let typed_fn_stderr = String::from_utf8(typed_fn.stderr).unwrap();
    assert!(
        typed_fn_stderr.contains("cannot project function to a shell word"),
        "expected projection error rather than config_command without TTY: {typed_fn_stderr}"
    );
}

#[test]
fn batch_mode_omits_menu_from_whatis_and_interactive_preserves_x_trace() {
    let batch_help = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "-c", "path=(); whatis help"])
        .output()
        .unwrap();
    assert!(batch_help.status.success(), "{batch_help:?}");
    assert_eq!(
        String::from_utf8(batch_help.stdout).unwrap(),
        "builtin help\n"
    );

    let batch_menu = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "-c", "path=(); whatis menu"])
        .output()
        .unwrap();
    assert!(!batch_menu.status.success(), "{batch_menu:?}");
    assert!(
        String::from_utf8(batch_menu.stderr)
            .unwrap()
            .contains("menu not found")
    );

    let traced = run_interactive(&["--structured-data", "-i", "-x"], "theme list\n");
    assert!(traced.status.success(), "{traced:?}");
    let stderr = String::from_utf8(traced.stderr).unwrap();
    assert!(
        stderr
            .lines()
            .any(|line| line.strip_prefix("% ").unwrap_or(line).trim() == "theme list"),
        "missing -x trace line for host builtin: {stderr}"
    );
}
