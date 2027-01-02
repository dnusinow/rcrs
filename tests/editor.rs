mod common;

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rcrs::editor::{Choice, Completion, Keymap, Mode, State};

#[test]
fn deletes_whole_graphemes() {
    let mut state = State::new(Keymap::Emacs);
    state.insert("a🧑‍💻e\u{301}");
    assert!(state.backspace());
    assert_eq!(state.source(), "a🧑‍💻");
    assert!(state.backspace());
    assert_eq!(state.source(), "a");
}

#[test]
fn vi_mode_starts_in_insert() {
    let state = State::new(Keymap::Vi);
    assert_eq!(state.mode(), Mode::ViInsert);
}

#[test]
fn completion_replaces_only_its_word() {
    let mut state = State::new(Keymap::Emacs);
    state.insert("echo he after");
    let menu = Completion {
        replace: 5..7,
        common: None,
        choices: vec![Choice {
            value: "'hello there'".into(),
            display: "hello there".into(),
            description: None,
            group: None,
        }],
    };
    state.apply_completion(&menu, 0);
    assert_eq!(state.source(), "echo 'hello there' after");
}

#[test]
fn editor_pty_child() {
    use rcrs::editor::{
        BindingHooks, CompletionHooks, EditingHooks, Editor, MenuHooks, Outcome, Prompt,
        PromptHooks, SessionHooks, Validation,
    };
    use std::mem::MaybeUninit;

    if std::env::var_os("RCRS_TEST_EDITOR_CHILD").is_none() {
        return;
    }

    struct TestHooks;
    impl PromptHooks for TestHooks {
        fn prompt(&mut self, continuation: bool, mode: Mode) -> Prompt {
            Prompt {
                left: if continuation {
                    "more> ".to_owned()
                } else {
                    format!("{mode:?}> ")
                },
                right: "right-prompt".to_owned(),
                layout: None,
            }
        }
    }

    impl EditingHooks for TestHooks {
        fn check(&mut self, source: &str) -> Validation {
            if source.starts_with('{') && !source.ends_with('}') {
                Validation::Incomplete
            } else {
                Validation::Complete
            }
        }

        fn history(&mut self) -> Vec<String> {
            [
                "echo ALPHA older",
                "echo alpha\nbeta",
                "history-entry",
                "echo alpha\nbeta",
            ]
            .map(str::to_owned)
            .into()
        }

        fn suggestion(&self, prefix: &str) -> Option<&str> {
            "echo 'snow 雪' next"
                .strip_prefix(prefix)
                .filter(|suffix| !suffix.is_empty())
        }
    }

    impl CompletionHooks for TestHooks {
        fn complete(&mut self, _: &str, cursor: usize) -> Option<Completion> {
            Some(Completion {
                replace: cursor..cursor,
                common: None,
                choices: [
                    "option-a", "option-b", "option-c", "option-d", "option-e", "option-f",
                    "option-g", "option-h", "option-i", "option-j",
                ]
                .into_iter()
                .map(|value| Choice {
                    value: value.into(),
                    display: value.into(),
                    description: (value == "option-j").then(|| "Remote branch".into()),
                    group: None,
                })
                .collect(),
            })
        }
    }

    impl MenuHooks for TestHooks {}
    impl BindingHooks for TestHooks {}
    impl SessionHooks for TestHooks {}

    fn flags() -> libc::tcflag_t {
        let mut result = MaybeUninit::<libc::termios>::uninit();
        // tcgetattr initializes the value on success.
        assert_eq!(
            unsafe { libc::tcgetattr(libc::STDIN_FILENO, result.as_mut_ptr()) },
            0
        );
        (unsafe { result.assume_init() }.c_lflag)
            & (libc::ISIG | libc::ICANON | libc::ECHO | libc::IEXTEN)
    }

    let initial = flags();
    let mut editor = Editor::new(Keymap::Vi);
    editor
        .set_bindings(&["vi-normal".into(), "H".into(), "beginning-of-line".into()])
        .unwrap();
    assert!(
        editor
            .set_bindings(&["vi-normal".into(), "H".into(), "missing-action".into()])
            .is_err()
    );
    let mut hooks = TestHooks;

    let submission = editor.read(&mut hooks).unwrap();
    println!("SUBMISSION={submission:?}");
    assert_eq!(
        submission,
        Outcome::Submitted("{\nfirst\x1b[31m\nsecond}".into())
    );
    assert_eq!(flags(), initial);

    let submission = editor.read(&mut hooks).unwrap();
    println!("VI_RESULT={submission:?}");
    assert_eq!(submission, Outcome::Submitted("xbc".into()));
    assert_eq!(flags(), initial);

    let submission = editor.read(&mut hooks).unwrap();
    println!("FILTER_RESULT={submission:?}");
    assert_eq!(submission, Outcome::Submitted("option-j".into()));
    assert_eq!(flags(), initial);

    let submission = editor.read(&mut hooks).unwrap();
    println!("HISTORY_RESULT={submission:?}");
    assert_eq!(submission, Outcome::Submitted("echo alpha\nbeta!".into()));

    let submission = editor.read(&mut hooks).unwrap();
    println!("SUGGESTION_RESULT={submission:?}");
    assert_eq!(submission, Outcome::Submitted("echo 'snow 雪' next".into()));

    let submission = editor.read(&mut hooks).unwrap();
    println!("UNACCEPTED_RESULT={submission:?}");
    assert_eq!(submission, Outcome::Submitted("echo ".into()));

    assert_eq!(editor.read(&mut hooks).unwrap(), Outcome::Interrupted);
    assert_eq!(flags(), initial);
    println!("INTERRUPTED_STILL_COOKED");

    assert_eq!(editor.read(&mut hooks).unwrap(), Outcome::Eof);
    assert_eq!(flags(), initial);
    println!("EOF_STILL_COOKED");
}

fn read_until(tty: &mut File, received: &mut Vec<u8>, fragment: &str) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut chunk = [0; 4096];
    loop {
        if let Some(index) = received
            .windows(fragment.len())
            .position(|window| window == fragment.as_bytes())
        {
            return received.drain(..index + fragment.len()).collect();
        }
        let mut poll = libc::pollfd {
            fd: tty.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert!(
            Instant::now() < deadline,
            "waiting for {fragment:?}: {:?}",
            String::from_utf8_lossy(received)
        );
        // poll prevents a blocking read when an assertion in the child fails.
        if unsafe { libc::poll(&mut poll, 1, 20) } > 0 {
            let count = tty.read(&mut chunk).expect("read editor PTY");
            assert!(
                count > 0,
                "editor PTY closed waiting for {fragment:?}: {:?}",
                String::from_utf8_lossy(received)
            );
            received.extend_from_slice(&chunk[..count]);
        }
    }
}

fn editor_pty() -> (File, File) {
    let mut master = -1;
    let mut slave = -1;
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 48,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // openpty returns two owned descriptors on success, and size stays live here.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::addr_of_mut!(size),
            )
        },
        0
    );
    unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) }
}

// Fixture commands configure the shell in one edit. Keep individual key events
// for the interaction that the test exercises.
fn submit_setup(tty: &mut File, received: &mut Vec<u8>, source: &str) {
    write!(tty, "\x1b[200~{source}\x1b[201~\r").unwrap();
    wait_for_keys_prompt(tty, received);
}

fn wait_for_keys_prompt(tty: &mut File, received: &mut Vec<u8>) {
    read_until(tty, received, "\x1b[?2004l");
    read_until(tty, received, "\x1b[?2004h");
    read_until(tty, received, "keys> ");
}

fn wait_for_pty_child(
    child: &mut std::process::Child,
    tty: &mut File,
    received: &mut Vec<u8>,
) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "shell did not exit: {:?}",
            String::from_utf8_lossy(received)
        );
        let mut poll = libc::pollfd {
            fd: tty.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut poll, 1, 10) } > 0 && poll.revents & libc::POLLIN != 0 {
            let mut chunk = [0; 4096];
            if let Ok(count) = tty.read(&mut chunk) {
                received.extend_from_slice(&chunk[..count]);
            }
        }
    }
}

#[test]
fn interactive_continuation_handles_escaped_newlines_and_quoted_words() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::piped())
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"theme use rc; prompt=(ready^'> ' more^'> ')\r")
            .unwrap();
        read_until(&mut tty, &mut received, "ready> ");

        tty.write_all(b"echo one \\\r").unwrap();
        read_until(&mut tty, &mut received, "more> ");
        read_until(
            &mut tty,
            &mut received,
            "escaped newline requires more input",
        );
        tty.write_all(b"two\\\r").unwrap();
        read_until(
            &mut tty,
            &mut received,
            "escaped newline requires more input",
        );
        tty.write_all(b"three\r").unwrap();
        read_until(&mut tty, &mut received, "\x1b[?2004l");
        read_until(&mut tty, &mut received, "ready> ");

        tty.write_all(b"echo blank\\\r").unwrap();
        read_until(&mut tty, &mut received, "more> ");
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "\x1b[?2004l");
        read_until(&mut tty, &mut received, "ready> ");

        tty.write_all(b"echo comment # \\\r").unwrap();
        read_until(&mut tty, &mut received, "\x1b[?2004l");
        read_until(&mut tty, &mut received, "ready> ");
        tty.write_all(b"echo 'literal\\\r").unwrap();
        read_until(&mut tty, &mut received, "more> ");
        tty.write_all(b"value'\r").unwrap();
        read_until(&mut tty, &mut received, "\x1b[?2004l");
        read_until(&mut tty, &mut received, "ready> ");

        tty.write_all(b"printf '<%s>\\n' \"Phase\r").unwrap();
        read_until(&mut tty, &mut received, "more> ");
        tty.write_all(b"2\"\r").unwrap();
        read_until(&mut tty, &mut received, "\x1b[?2004l");
        read_until(&mut tty, &mut received, "ready> ");

        tty.write_all(b"printf '<%s>\\n' \"/a b/input.rs\"\x1b/\r")
            .unwrap();
        read_until(&mut tty, &mut received, "\x1b[?2004l");
        read_until(&mut tty, &mut received, "ready> ");

        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut stdout = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert_eq!(
            stdout,
            "one two three\nblank\ncomment\nliteral\\\nvalue\n<Phase\n2>\n</a b/>\n"
        );
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn timed_chords_and_bound_shell_commands_preserve_the_draft() {
    let (mut master, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = child.stdout.take().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut master, &mut received, "% ");
        master
            .write_all(
                b"rcrs_keymap=vi; rcrs_chord_timeout_ms=400; bind chord vi-insert 'k j' editor vi-normal; fn bound { echo old-binding }; bind vi-insert ctrl-o bound; fn bound { echo key-command }; theme use rc; prompt=(keys^'> ' '')\r",
            )
            .unwrap();
        wait_for_keys_prompt(&mut master, &mut received);

        // After a quick k j, i is a normal-mode command and contributes no text.
        master.write_all(b"echo fastkji\r").unwrap();
        wait_for_keys_prompt(&mut master, &mut received);

        master.write_all(b"echo slowk").unwrap();
        read_until(&mut master, &mut received, "slowk");
        master.write_all(b"j\r").unwrap();
        wait_for_keys_prompt(&mut master, &mut received);

        master
            .write_all(b"\x1b[200~echo pastedkj\x1b[201~\r")
            .unwrap();
        wait_for_keys_prompt(&mut master, &mut received);

        master.write_all(b"echo drft\x1b[D\x1b[D\x0f").unwrap();
        read_until(&mut master, &mut received, "echo drft");
        wait_for_keys_prompt(&mut master, &mut received);
        master.write_all(b"a\r").unwrap();
        wait_for_keys_prompt(&mut master, &mut received);
        master.write_all(b"\x04").unwrap();
        let status = wait_for_pty_child(&mut child, &mut master, &mut received);
        let mut stdout = String::new();
        output.read_to_string(&mut stdout).unwrap();
        assert!(status.success());
        assert_eq!(stdout, "fast\nslowkj\npastedkj\nkey-command\ndraft\n");
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn bound_foreground_command_receives_ctrl_c_and_restores_the_edit() {
    use std::os::unix::process::CommandExt;

    let (mut master, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped());
    // The PTY is the child's controlling terminal, so its line discipline can
    // deliver Ctrl-C directly to the foreground process group.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1
                || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut master, &mut received, "% ");
        let child_command = "stty -a | grep -Eq '(^|[[:space:]])icanon([[:space:];]|$)' && echo bound-foreground-ready >&2; exec /bin/sleep 20";
        write!(
            master,
            "bind emacs ctrl-o /bin/sh -c '{}'; theme use rc; prompt=(keys^'> ' '')\r",
            child_command.replace('\'', "''")
        )
        .unwrap();
        read_until(&mut master, &mut received, "keys> ");
        master.write_all(b"echo drft\x1b[D\x1b[D\x0f").unwrap();
        read_until(&mut master, &mut received, "bound-foreground-ready");
        master.write_all(b"\x03").unwrap();
        read_until(&mut master, &mut received, "\x1b[?2004h");
        read_until(&mut master, &mut received, "keys> ");
        read_until(&mut master, &mut received, "echo drft");
        master.write_all(b"a\r").unwrap();
        wait_for_keys_prompt(&mut master, &mut received);
        master.write_all(b"exit 0\r").unwrap();
        let status = wait_for_pty_child(&mut child, &mut master, &mut received);
        let mut output = [0; 6];
        stdout.read_exact(&mut output).unwrap();
        assert!(status.success());
        assert_eq!(&output, b"draft\n");
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn pty_preserves_paste_and_restores_terminal_modes() {
    let (mut tty, slave) = editor_pty();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "editor_pty_child", "--nocapture"])
        .env("RCRS_TEST_EDITOR_CHILD", "1")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "right-prompt");
        tty.write_all(b"{\r").unwrap();
        read_until(&mut tty, &mut received, "more> ");
        tty.write_all(b"\x1b[200~first\x1b[31m\nsecond}\x1b[201~\r")
            .unwrap();
        read_until(
            &mut tty,
            &mut received,
            "SUBMISSION=Submitted(\"{\\nfirst\\u{1b}[31m\\nsecond}\")",
        );

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"abc\x12history\x07\t").unwrap();
        read_until(&mut tty, &mut received, "option-a");
        tty.write_all(b"\x06option-b").unwrap();
        read_until(&mut tty, &mut received, "Filter (1): option-b");
        tty.write_all(b"\x07").unwrap();
        tty.write_all(b"\x1b").unwrap();
        read_until(&mut tty, &mut received, "ViNormal> ");
        tty.write_all(b"Hxi x").unwrap();
        tty.write_all(b"\x01\x04\r").unwrap();
        read_until(&mut tty, &mut received, "VI_RESULT=Submitted(\"xbc\")");

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\t").unwrap();
        read_until(&mut tty, &mut received, "Ctrl-F filter");
        tty.write_all(b"\x06rEmOtEx").unwrap();
        read_until(&mut tty, &mut received, "No matches");
        tty.write_all(b"\r\x7f").unwrap();
        read_until(&mut tty, &mut received, "Remote branch");
        tty.write_all(b"\r\r").unwrap();
        read_until(
            &mut tty,
            &mut received,
            "FILTER_RESULT=Submitted(\"option-j\")",
        );

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\x12alpha").unwrap();
        read_until(&mut tty, &mut received, "History (2): alpha");
        read_until(&mut tty, &mut received, "> echo alpha ↵ beta");
        tty.write_all(b"\x12").unwrap();
        read_until(&mut tty, &mut received, "> echo ALPHA older");
        tty.write_all(b" BETA").unwrap();
        read_until(&mut tty, &mut received, "History (1): alpha BETA");
        tty.write_all(b"\r!\r").unwrap();
        read_until(
            &mut tty,
            &mut received,
            "HISTORY_RESULT=Submitted(\"echo alpha\\nbeta!\")",
        );

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"echo ").unwrap();
        read_until(&mut tty, &mut received, "\x1b[2m'snow 雪' next");
        tty.write_all(b"\x1b[1;3C").unwrap();
        read_until(&mut tty, &mut received, "echo 'snow 雪'\x1b[0m\x1b[2m next");
        tty.write_all(b"\x1b[C\r").unwrap();
        read_until(
            &mut tty,
            &mut received,
            "SUGGESTION_RESULT=Submitted(\"echo 'snow 雪' next\")",
        );

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"echo ").unwrap();
        read_until(&mut tty, &mut received, "\x1b[2m'snow 雪' next");
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "\x1b[K\r\n");
        read_until(
            &mut tty,
            &mut received,
            "UNACCEPTED_RESULT=Submitted(\"echo \")",
        );

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\x03").unwrap();
        read_until(&mut tty, &mut received, "INTERRUPTED_STILL_COOKED");
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\x04").unwrap();
        read_until(&mut tty, &mut received, "EOF_STILL_COOKED");
        assert!(child.wait().unwrap().success());
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn ghostty_marks_commands_and_redraws_the_same_prompt_on_resize() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--rc-compat", "-p"])
        .env("TERM_PROGRAM", "ghostty")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env_remove("RCRS_TERMINAL_INTEGRATION")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::piped())
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();
    let opening = format!("\x1b]133;A;redraw=1;aid={}\x07", child.id());
    let failed = format!("\x1b]133;D;1;aid={}\x07", child.id());
    let succeeded = format!("\x1b]133;D;0;aid={}\x07", child.id());
    let command_start = "\x1b]133;C;\x07";
    let primary = "\x1b]133;P;k=i\x07";
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        let bytes = read_until(&mut tty, &mut received, primary);
        let first_prompt = String::from_utf8_lossy(&bytes);
        assert!(first_prompt.contains("\x1b]7;file://"));
        assert!(first_prompt.contains(&opening));

        let mut size = libc::winsize {
            ws_row: 24,
            ws_col: 60,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // The master updates the same terminal size the editor reads on its tick.
        assert_eq!(
            unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCSWINSZ, &mut size) },
            0
        );
        let bytes = read_until(&mut tty, &mut received, primary);
        assert!(!String::from_utf8_lossy(&bytes).contains(&opening));

        tty.write_all(b"{\r").unwrap();
        let bytes = read_until(&mut tty, &mut received, "\x1b]133;P;k=s\x07");
        let continuation = String::from_utf8_lossy(&bytes);
        assert!(!continuation.contains(&opening));
        assert!(!continuation.contains(command_start));
        tty.write_all(b"false}\r").unwrap();
        let bytes = read_until(&mut tty, &mut received, &failed);
        assert!(String::from_utf8_lossy(&bytes).contains(command_start));

        read_until(&mut tty, &mut received, primary);
        tty.write_all(b"echo canceled\x03").unwrap();
        let bytes = read_until(&mut tty, &mut received, &opening);
        let canceled = String::from_utf8_lossy(&bytes);
        assert!(canceled.contains("^C"));
        assert!(!canceled.contains(command_start));
        assert!(!canceled.contains("\x1b]133;D;"));
        read_until(&mut tty, &mut received, primary);

        tty.write_all(b"echo stdout\r").unwrap();
        let bytes = read_until(&mut tty, &mut received, &succeeded);
        assert!(String::from_utf8_lossy(&bytes).contains(command_start));
        read_until(&mut tty, &mut received, primary);
        tty.write_all(b"\x04").unwrap();
        let mut stdout = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(stdout, "stdout\n");
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn theme_browser_previews_cancels_and_applies() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--structured-data", "-p"])
        .env("TERM_PROGRAM", "ghostty")
        .env("NO_COLOR", "1")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env_remove("RCRS_TERMINAL_INTEGRATION")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::piped())
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();
    let opening = format!("\x1b]133;A;redraw=1;aid={}\x07", child.id());

    fn expect_preview(tty: &mut File, received: &mut Vec<u8>, name: &str, prompt: &str) {
        let displayed = read_until(tty, received, prompt);
        if !String::from_utf8_lossy(&displayed).contains(name) {
            read_until(tty, received, name);
        }
    }

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "\x1b]133;P;k=i\x07");
        tty.write_all(
            concat!(
                "fn browser_continuation { echo 'SECOND-CONTINUATION' }; ",
                "fn browser_move { builtin editor browser-next }; ",
                "bind theme-browser ctrl-o browser_move; ",
                "theme define browserzzz-first (-- segment primary text value 'FIRST-THEME> '); ",
                "theme define browserzzz-second (-- segment primary text value 'SECOND-THEME> ' ",
                "-- segment continuation function name browser_continuation); ",
                "theme use browserzzz-first\r",
            )
            .as_bytes(),
        )
        .unwrap();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "FIRST-THEME> ");

        for finish in [b"\x1b".as_slice(), b"\r"] {
            tty.write_all(b"theme browse\r").unwrap();
            read_until(&mut tty, &mut received, "Themes");
            expect_preview(
                &mut tty,
                &mut received,
                "> browserzzz-first",
                "FIRST-THEME> ",
            );
            tty.write_all(b"\x0f").unwrap();
            expect_preview(
                &mut tty,
                &mut received,
                "> browserzzz-second",
                "SECOND-THEME> ",
            );
            read_until(&mut tty, &mut received, "SECOND-CONTINUATION");
            tty.write_all(finish).unwrap();
            read_until(&mut tty, &mut received, &opening);
            let prompt = if finish == b"\x1b" {
                "FIRST-THEME> "
            } else {
                "SECOND-THEME> "
            };
            read_until(&mut tty, &mut received, prompt);
        }

        tty.write_all(b"theme browse\r").unwrap();
        read_until(&mut tty, &mut received, "Themes");
        tty.write_all(b"/BROWSERZZZ").unwrap();
        read_until(&mut tty, &mut received, "[2 matches]");
        expect_preview(
            &mut tty,
            &mut received,
            "> browserzzz-second",
            "SECOND-THEME> ",
        );
        tty.write_all(b"\x1b[A").unwrap();
        expect_preview(
            &mut tty,
            &mut received,
            "> browserzzz-first",
            "FIRST-THEME> ",
        );
        tty.write_all(b" q").unwrap();
        read_until(&mut tty, &mut received, "No matches");
        tty.write_all(b"\r\x7f").unwrap();
        read_until(&mut tty, &mut received, "[2 matches]");
        expect_preview(
            &mut tty,
            &mut received,
            "> browserzzz-first",
            "FIRST-THEME> ",
        );
        tty.write_all(b"\x1b").unwrap();
        read_until(&mut tty, &mut received, "Themes");
        tty.write_all(b"\x1b").unwrap();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "SECOND-THEME> ");

        tty.write_all(b"theme browse\r").unwrap();
        read_until(&mut tty, &mut received, "Themes");
        tty.write_all(b"/\x1b[200~BROWSERZZZ first\x1b[201~")
            .unwrap();
        read_until(&mut tty, &mut received, "[1 match]");
        expect_preview(
            &mut tty,
            &mut received,
            "> browserzzz-first",
            "FIRST-THEME> ",
        );
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "FIRST-THEME> ");

        tty.write_all(b"echo browser-result\r").unwrap();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "FIRST-THEME> ");
        tty.write_all(b"\x04").unwrap();
        let mut stdout = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(stdout, "browser-result\n");
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn programmable_prompt_redraws_during_multiline_input_and_in_the_browser() {
    let dir = std::env::temp_dir().join(format!("rcrs-prompt-pty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--structured-data", "-p"])
        .env("TERM_PROGRAM", "ghostty")
        .env("NO_COLOR", "1")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env_remove("RCRS_TERMINAL_INTEGRATION")
        .current_dir(&dir)
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::piped())
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();
    let opening = format!("\x1b]133;A;redraw=1;aid={}\x07", child.id());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "\x1b]133;P;k=i\x07");
        // The setup command is a fixture. Submit it as one edit so that its
        // per-character redraw cost is outside the prompt-rendering assertion.
        tty.write_all(
            concat!(
                "\x1b[200~",
                "fn pty-theme { badge=LIVE-ONLY; ",
                "if (~ **{:get preview $1} true) badge=PREVIEW-ONLY; ",
                "if (! ~ **{:get preview $1} true) ",
                "/bin/sh -c 'while [ ! -f release ]; do sleep 0.01; done'; ",
                "yield {{primary: {{{{text: $badge}}, {{kind: fill, glyph: '-'}}, ",
                "{{kind: line_break}}, {{text: 'dynamic> '}}}}, ",
                "right: {{{{text: RIGHT-SIDE}}}}, right_line: 1, ",
                "continuation: {{{{text: 'continue> '}}}}}} }; ",
                "theme define pty-program (-- segment primary text value 'fallback> ' ",
                "-- segment continuation text value 'wait> ' -- prompt pty-theme); ",
                "theme use pty-program\x1b[201~\r",
            )
            .as_bytes(),
        )
        .unwrap();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "fallback> ");
        tty.write_all(b"{\r").unwrap();
        read_until(&mut tty, &mut received, "wait> ");
        tty.write_all(b"\x1b[200~echo held-first\x1b[201~\r")
            .unwrap();
        read_until(&mut tty, &mut received, "echo held-first");
        read_until(&mut tty, &mut received, "wait> ");
        tty.write_all(b"\x1b[200~echo typed-text\x1b[201~").unwrap();
        read_until(&mut tty, &mut received, "typed-text");
        std::fs::write(dir.join("release"), "").unwrap();

        let bytes = read_until(&mut tty, &mut received, "RIGHT-SIDE");
        let frame = String::from_utf8_lossy(&bytes);
        let row = frame.rsplit("\r\n").next().unwrap();
        assert!(row.contains("LIVE-ONLY---"), "{frame:?}");
        assert!(row.contains("\x1b]133;P;k=r\x07"), "{frame:?}");
        read_until(&mut tty, &mut received, "dynamic> ");
        read_until(&mut tty, &mut received, "continue> ");
        read_until(&mut tty, &mut received, "echo held-first");
        read_until(&mut tty, &mut received, "continue> ");
        read_until(&mut tty, &mut received, "typed-text");
        tty.write_all(b"}\r").unwrap();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "dynamic> ");

        tty.write_all(b"theme browse\r").unwrap();
        read_until(&mut tty, &mut received, "Themes");
        let bytes = read_until(&mut tty, &mut received, "RIGHT-SIDE");
        assert!(String::from_utf8_lossy(&bytes).contains("PREVIEW-ONLY---"));
        read_until(&mut tty, &mut received, "continue> ");
        tty.write_all(b"\x1b").unwrap();
        read_until(&mut tty, &mut received, &opening);
        read_until(&mut tty, &mut received, "dynamic> ");
        tty.write_all(b"\x04").unwrap();
        let mut stdout = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(stdout, "held-first\ntyped-text\n");
    }));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    std::fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn session_delivers_async_completion_and_drops_stale_results() {
    use std::fs::{self, File};
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    fn wait_for(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "interactive completion timed out"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    let dir = std::env::temp_dir().join(format!("rcrs-async-completion-{}", std::process::id()));
    fs::create_dir_all(dir.join("config/rcrs")).unwrap();
    fs::write(
        dir.join("config/rcrs/rc"),
        "complete external echo fast -- /bin/sh provider.sh fast\n\
         complete external echo stale -- /bin/sh provider.sh stale\n",
    )
    .unwrap();
    fs::write(
        dir.join("provider.sh"),
        "if [ \"$1\" = stale ]; then\n\
             : >provider-started\n\
             while [ ! -f provider-release ]; do sleep 0.01; done\n\
         fi\n\
         printf 'candidate\\000\\000\\000space\\000'\n",
    )
    .unwrap();

    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 160,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::addr_of_mut!(size),
            )
        },
        0
    );
    let (mut tty, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    let mut child = common::rcrs_command()
        .arg("-i")
        .current_dir(&dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        fn read_queued(tty: &mut File, received: &mut Vec<u8>) {
            let mut chunk = [0; 4096];
            let mut poll = libc::pollfd {
                fd: tty.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut poll, 1, 20) } > 0 {
                let count = tty.read(&mut chunk).expect("read completion PTY");
                assert!(count > 0, "completion PTY closed: {received:?}");
                received.extend_from_slice(&chunk[..count]);
            }
        }
        fn read_until(tty: &mut File, received: &mut Vec<u8>, fragment: &str) {
            wait_for(|| {
                if let Some(index) = received
                    .windows(fragment.len())
                    .position(|bytes| bytes == fragment.as_bytes())
                {
                    received.drain(..index + fragment.len());
                    return true;
                }
                read_queued(tty, received);
                false
            });
        }

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"echo fast \t").unwrap();
        read_until(&mut tty, &mut received, "echo fast candidate");
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "fast candidate\r\n");

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"echo stale \t").unwrap();
        wait_for(|| {
            read_queued(&mut tty, &mut received);
            dir.join("provider-started").is_file()
        });
        tty.write_all(b"x").unwrap();
        fs::write(dir.join("provider-release"), "").unwrap();
        read_until(&mut tty, &mut received, "echo stale x");
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "stale x\r\n");

        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\x04").unwrap();
        assert!(child.wait().unwrap().success());
    }));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn programmable_prompt_keeps_declarative_slots_current_in_vi_continuations() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .arg("-p")
        .env("NO_COLOR", "1")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::null())
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(
            concat!(
                "rcrs_keymap=vi; ",
                "fn mode-right { yield {{right: {{ {{text: **{:get mode $1} }} }}, right_line: 1}} }; ",
                "theme define mode-test (-- segment primary mode prefix LEFT- ",
                "-- segment primary line_break -- segment primary text value 'READY> ' ",
                "-- segment continuation text value 'MORE> ' -- prompt mode-right); ",
                "theme use mode-test\r",
            )
            .as_bytes(),
        )
        .unwrap();
        read_until(&mut tty, &mut received, "vi-insert");
        tty.write_all(b"echo (\r").unwrap();
        read_until(&mut tty, &mut received, "MORE> ");
        tty.write_all(b"\x1b").unwrap();
        let bytes = read_until(&mut tty, &mut received, "vi-normal");
        let frame = String::from_utf8_lossy(&bytes);
        assert!(
            frame.rsplit("\r\n").next().unwrap().contains("LEFT-NORMAL"),
            "{frame:?}"
        );
        tty.write_all(b"\x03").unwrap();
        read_until(&mut tty, &mut received, "READY> ");
        tty.write_all(b"\x04").unwrap();
        assert!(child.wait().unwrap().success());
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn bare_help_opens_home_only_as_an_unredirected_terminal_command() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"help\r").unwrap();
        read_until(&mut tty, &mut received, "Help Home");
        read_until(&mut tty, &mut received, "Language syntax");

        tty.write_all(b"ifs").unwrap();
        read_until(&mut tty, &mut received, "> ifs [setting]");
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "Help · ifs");
        read_until(&mut tty, &mut received, "> quoting");
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "Help · quoting");
        tty.write_all(b"\x7f").unwrap();
        read_until(&mut tty, &mut received, "Help · ifs");
        tty.write_all(b"\x7f").unwrap();
        read_until(&mut tty, &mut received, "/ ifs  [");
        tty.write_all(b"\x03").unwrap();
        read_until(&mut tty, &mut received, "% ");

        for command in [b"help >[1=2]\r".as_slice(), b"help | cat\r"] {
            tty.write_all(command).unwrap();
            let output = read_until(&mut tty, &mut received, "rcrs help");
            assert!(!String::from_utf8_lossy(&output).contains("Help Home"));
            read_until(&mut tty, &mut received, "Use help search WORD");
            read_until(&mut tty, &mut received, "% ");
        }

        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn help_browser_searches_and_runs_only_explicitly_bound_commands() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--structured-data", "-p", "-i"])
        .env("RCRS_HISTORY_PERSIST", "0")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::piped())
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(
            concat!(
                "bind help-browser ctrl-s editor browser-search; ",
                "bind help-browser ctrl-o editor browser-accept; ",
                "fn help-marker { echo MARKER-AS-BOUND >[1=2] }; ",
                "bind help-browser ctrl-a help-marker; ",
                "help browse\r",
            )
            .as_bytes(),
        )
        .unwrap();
        read_until(&mut tty, &mut received, "Help   / Search");
        tty.write_all(b"\x13theme context").unwrap();
        read_until(&mut tty, &mut received, "> theme context");
        tty.write_all(b"\x0f").unwrap();
        let opened = read_until(&mut tty, &mut received, "Usage  theme context");
        assert!(!String::from_utf8_lossy(&opened).contains("MARKER-AS-BOUND"));
        tty.write_all(b"\x01").unwrap();
        read_until(&mut tty, &mut received, "MARKER-AS-BOUND");
        read_until(&mut tty, &mut received, "Usage  theme context");
        tty.write_all(b"\x03").unwrap();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"\x04").unwrap();
        let mut stdout = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(stdout, "");
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn last_argument_cycles_and_stashed_drafts_return_after_one_command() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"theme use rc; prompt=(keys^'> ' '')\r")
            .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);

        for command in [
            b"echo 'old one' >/dev/null\r".as_slice(),
            b"echo 'new two' >/dev/null\r",
            b"echo \x1b.\x1b.\r",
        ] {
            tty.write_all(command).unwrap();
            wait_for_keys_prompt(&mut tty, &mut received);
        }

        tty.write_all(b"echo drft\x1b[D\x1b[D\x1bqecho interim\r")
            .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"a\r").unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(output, "old one\ninterim\ndraft\n");
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn file_picker_replaces_a_quoted_word_and_inserts_multiple_literal_paths() {
    let dir = std::env::temp_dir().join(format!("rcrs-file-picker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pick one's.txt"), "").unwrap();
    std::fs::write(dir.join("pick two.txt"), "").unwrap();
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .current_dir(&dir)
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"theme use rc; prompt=(keys^'> ' ''); bind emacs ctrl-o editor pick-file\r")
            .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"/usr/bin/printf '%s\\n' 'old word'\x1b[D\x1b[D\x0f")
            .unwrap();
        read_until(&mut tty, &mut received, "pick two.txt");
        tty.write_all(b"pick\t\t\r\r").unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);

        tty.write_all(b"echo #comment\x1b[D\x1b[D\x1b[D\x1b[D\x1b[D\x1b[D\x1b[D\x1b[D\x0f")
            .unwrap();
        read_until(&mut tty, &mut received, "pick two.txt");
        tty.write_all(b"\x1b[B\r\r").unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);

        tty.write_all(b"echo untouched\x0f").unwrap();
        read_until(&mut tty, &mut received, "pick two.txt");
        tty.write_all(b"\x07\r").unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(
            output,
            "pick one's.txt\npick two.txt\npick two.txt\nuntouched\n"
        );
    }));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn directory_picker_changes_directory_without_replacing_the_draft() {
    let dir = std::env::temp_dir().join(format!("rcrs-directory-picker-{}", std::process::id()));
    let target = dir.join("pick a directory");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(dir.join("pick a file"), "").unwrap();
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["-p", "-i"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .env("TERM_PROGRAM", "ghostty")
        .env_remove("RCRS_TERMINAL_INTEGRATION")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(
            b"theme use rc; prompt=(keys^'> ' ''); bind emacs alt-c editor pick-directory; bind completion ctrl-g editor ignore; fn builtin { echo shadowed }\r",
        )
        .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"/bin/pwd\x1bc").unwrap();
        let picker = read_until(&mut tty, &mut received, "pick a directory/");
        assert!(!String::from_utf8_lossy(&picker).contains("pick a file"));
        tty.write_all(b"\x07\r").unwrap();
        read_until(&mut tty, &mut received, "/pick%20a%20directory\x07");
        tty.write_all(b"\r").unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(
            output.trim(),
            target.canonicalize().unwrap().to_str().unwrap()
        );
    }));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn picker_function_gets_the_query_and_inserts_data_without_running_it() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"theme use rc; prompt=(keys^'> ' ''); fn suggest-args { if (~ **{:get query $1} x) { /bin/sleep 1; yield {{{{label: 'x stale', value: stale}}}} }; if (~ **{:get query $1} xy) { yield {{{{label: 'xy result', value: 'a; echo INJECTED', description: 'description'}}}} }; yield {{{{label: 'initial result', value: initial}}}} }; bind emacs ctrl-o editor pick-provider suggest-args\r").unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"/usr/bin/printf '%s\\n' \x0f").unwrap();
        read_until(&mut tty, &mut received, "initial result");
        tty.write_all(b"x").unwrap();
        read_until(&mut tty, &mut received, "Searching: x");
        tty.write_all(b"y").unwrap();
        read_until(&mut tty, &mut received, "xy result");
        tty.write_all(b"\r\r").unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(output, "a; echo INJECTED\n");
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn directory_trail_skips_unavailable_entries_and_discards_old_forward_paths() {
    let dir = std::env::temp_dir().join(format!("rcrs-directory-trail-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let dir = dir.canonicalize().unwrap();
    for name in ["one", "two", "three", "forked"] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }

    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["-p", "-i"])
        .env("NO_COLOR", "1")
        .env("TERM_PROGRAM", "ghostty")
        .env_remove("RCRS_TERMINAL_INTEGRATION")
        .env("RCRS_HISTORY_PERSIST", "0")
        .current_dir(&dir)
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"theme use rc; prompt=(keys^'> ' '')\r")
            .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);

        tty.write_all(b"cdpath=.; pushd one; builtin cd ../two; @ { cd ../forked }; fn editor { echo shadowed }\r")
            .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        tty.write_all(b"\x1b[1;3D").unwrap();
        let update = read_until(&mut tty, &mut received, "/one\x07");
        let update = String::from_utf8_lossy(&update);
        assert!(update.contains("\x1b]7;file://"));
        assert!(!update.contains("\x1b]133;C;"));
        for command in [
            b"/bin/pwd\r".as_slice(),
            b"\x1b[1;3C/bin/pwd\r",
            b"/bin/rmdir ../one\r",
            b"\x1b[1;3D/bin/pwd\r",
            b"cd three\r",
            b"\x1b[1;3C/bin/pwd; dirs\r",
            b"/bin/echo alpha beta\x1b[1;3DX\r",
        ] {
            tty.write_all(command).unwrap();
            wait_for_keys_prompt(&mut tty, &mut received);
        }
        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        let initial = dir.display();
        assert_eq!(
            output,
            format!(
                "{initial}/one\n{initial}/two\n{initial}\n{initial}/three\n{initial}/three\n{initial}\nalpha Xbeta\n"
            )
        );
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn arrows_browse_a_fixed_history_prefix_and_restore_the_draft_cursor() {
    with_keys_prompt(
        |tty, received| {
            for command in [
                b"echo old-alpha\r".as_slice(),
                b"echo unrelated\r",
                b"echo old-beta\r",
            ] {
                tty.write_all(command).unwrap();
                wait_for_keys_prompt(tty, received);
            }

            tty.write_all(b"echo old-\x1b[A\x1b[A\r").unwrap();
            wait_for_keys_prompt(tty, received);

            // Move the cursor before the suffix, browse, then restore and insert at that cursor.
            tty.write_all(b"echo old-stay\x1b[D\x1b[D\x1b[D\x1b[D\x1b[A\x1b[Bnew-\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "old-alpha\nunrelated\nold-beta\nold-alpha\nold-new-stay\n",
    );
}

fn with_keys_prompt(run: impl FnOnce(&mut File, &mut Vec<u8>), expected_stdout: &str) {
    with_keys_prompt_terminal(false, run, expected_stdout);
}

fn with_keys_prompt_terminal(
    controlling: bool,
    run: impl FnOnce(&mut File, &mut Vec<u8>),
    expected_stdout: &str,
) {
    with_keys_prompt_environment(controlling, |_| {}, run, expected_stdout);
}

fn with_keys_prompt_environment(
    controlling: bool,
    configure: impl FnOnce(&mut Command),
    run: impl FnOnce(&mut File, &mut Vec<u8>),
    expected_stdout: &str,
) {
    use std::os::unix::process::CommandExt;

    let (mut tty, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped());
    configure(&mut command);
    if controlling {
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1
                    || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = command.spawn().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"theme use rc; prompt=(keys^'> ' '')\r")
            .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        run(&mut tty, &mut received);

        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut stdout = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert_eq!(stdout, expected_stdout);
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn recognized_terminals_emit_osc_reports_in_auto_mode() {
    for (program, directory_marker) in [("vscode", "\x1b]633;P;Cwd="), ("zellij", "\x1b]7;file://")]
    {
        with_keys_prompt_environment(
            false,
            |command| {
                command
                    .env("TERM", "xterm-256color")
                    .env("TERM_PROGRAM", program)
                    .env_remove("RCRS_TERMINAL_INTEGRATION");
            },
            |tty, received| {
                tty.write_all(b"true\r").unwrap();
                let command = read_until(tty, received, "\x1b]133;D;0;");
                assert!(String::from_utf8_lossy(&command).contains("\x1b]133;C;\x07"));
                let bytes = read_until(tty, received, "keys> ");
                let output = String::from_utf8_lossy(&bytes);
                assert!(output.contains(directory_marker));
                assert!(output.contains("\x1b]133;A;"));
            },
            "",
        );
    }
}

#[test]
fn preferences_change_color_and_terminal_integration_at_live_boundaries() {
    with_keys_prompt_environment(
        false,
        |command| {
            command
                .env("TERM", "xterm-256color")
                .env_remove("TERM_PROGRAM")
                .env_remove("RCRS_TERMINAL_INTEGRATION")
                .env_remove("COLORTERM");
        },
        |tty, received| {
            submit_setup(
                tty,
                received,
                "theme define live-color -- style accent fg '#123456' -- role command accent -- role completion_selected accent -- segment primary text value 'keys> ' style accent; theme use live-color; bind emacs ctrl-o editor preferences",
            );

            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Preferences · This terminal only");
            tty.write_all(b"/appearance.color\r").unwrap();
            read_until(tty, received, "Preferences / Terminal colors");
            tty.write_all(b"/truecolor").unwrap();
            read_until(tty, received, "Preview · truecolor");
            read_until(tty, received, "\x1b[38;2;18;52;86m");
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"theme context |> :get color |> :to json\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"config try appearance.color truecolor\r")
                .unwrap();
            read_until(tty, received, "\x1b[?2004l");
            read_until(tty, received, "\x1b[?2004h");
            read_until(tty, received, "\x1b[38;2;18;52;86mkeys> ");
            tty.write_all(b"theme context |> :get color |> :to json\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config try appearance.color off\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo $NO_COLOR\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"config try system.terminal-integration on\r")
                .unwrap();
            let bytes = read_until(tty, received, "\x1b]133;A;redraw=1;aid=");
            assert!(!String::from_utf8_lossy(&bytes).contains("\x1b]133;C;"));
            read_until(tty, received, "keys> ");
            tty.write_all(b"config try system.terminal-integration off\r")
                .unwrap();
            let bytes = read_until(tty, received, "\x1b]133;D;0;aid=");
            assert!(String::from_utf8_lossy(&bytes).contains("\x1b]133;C;"));
            let bytes = read_until(tty, received, "keys> ");
            assert!(!String::from_utf8_lossy(&bytes).contains("\x1b]133;A;"));
            tty.write_all(
                b"config show system.terminal-integration |> :get resolved |> :to json\r",
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "\"none\"\n\"truecolor\"\n1\nfalse\n",
    );
}

#[test]
fn directory_hook_runs_once_after_each_change() {
    let dir = std::env::temp_dir().join(format!("rcrs-chpwd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let shown = dir.display().to_string();
    with_keys_prompt(
        |tty, received| {
            for command in [
                "fn rcrs_chpwd { echo hook $1; false }\r".to_owned(),
                format!("cd {shown}\r"),
                format!("cd {shown}\r"),
                "cd /rcrs-no-such-directory\r".to_owned(),
                "echo after-failure\r".to_owned(),
            ] {
                tty.write_all(command.as_bytes()).unwrap();
                wait_for_keys_prompt(tty, received);
            }
        },
        &format!("hook {shown}\nafter-failure\n"),
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn directory_hook_runs_before_a_command_after_navigating_in_the_editor() {
    let dir = std::env::temp_dir().join(format!("rcrs-chpwd-nav-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let start = std::env::current_dir().unwrap().canonicalize().unwrap();
    let shown = dir.display().to_string();
    with_keys_prompt(
        |tty, received| {
            for command in [
                "fn rcrs_chpwd { echo hook $1 }\r".to_owned(),
                format!("cd {shown}\r"),
                "\x1b[1;3D/bin/echo typed\r".to_owned(),
            ] {
                tty.write_all(command.as_bytes()).unwrap();
                wait_for_keys_prompt(tty, received);
            }
        },
        &format!("hook {shown}\nhook {}\ntyped\n", start.display()),
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn autocd_changes_into_a_lone_directory_word_only_when_enabled() {
    let parent = std::env::temp_dir().join(format!("rcrs-autocd-{}", std::process::id()));
    let dir = parent.join("target-dir");
    std::fs::create_dir_all(&dir).unwrap();
    let parent = parent.canonicalize().unwrap();
    let dir = dir.canonicalize().unwrap();
    let start = std::env::current_dir().unwrap().canonicalize().unwrap();
    let shown = dir.display().to_string();
    with_keys_prompt(
        |tty, received| {
            for command in [
                format!("{shown}\r"),
                "/bin/pwd\r".to_owned(),
                "rcrs_autocd=1\r".to_owned(),
                format!("{shown}\r"),
                "/bin/pwd\r".to_owned(),
                "..\r".to_owned(),
                "/bin/pwd\r".to_owned(),
            ] {
                tty.write_all(command.as_bytes()).unwrap();
                wait_for_keys_prompt(tty, received);
            }
        },
        &format!("{}\n{}\n{}\n", start.display(), shown, parent.display()),
    );
    std::fs::remove_dir_all(&parent).unwrap();
}

#[test]
fn replay_submits_an_edited_recall_and_loads_the_next_entry_without_running_it() {
    with_keys_prompt(
        |tty, received| {
            for command in [
                b"bind emacs ctrl-o editor replay-next-history\r".as_slice(),
                b"echo first\r",
                b"echo second\r",
                b"echo third\r",
            ] {
                tty.write_all(command).unwrap();
                wait_for_keys_prompt(tty, received);
            }

            // Accept the first search result, edit it and submit via replay.
            tty.write_all(b"\x12first\r-edited\x0f").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"-also-edited\x0f").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"-and-final\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "first\nsecond\nthird\nfirst-edited\nsecond-also-edited\nthird-and-final\n",
    );
}

#[test]
fn bound_format_draft_edits_without_submitting() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(tty, received, "bind emacs ctrl-o editor format-draft");

            // Formatting inserts the final newline and keeps the cursor at EOF.
            tty.write_all(b"echo   first\x0fecho second\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo   unexpected\x0f\x03").unwrap();
            wait_for_keys_prompt(tty, received);
            submit_setup(tty, received, "true");
        },
        "first\nsecond\n",
    );
}

#[test]
fn external_editor_loads_a_multiline_draft_and_keeps_a_failed_edit_out() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(
                concat!(
                    "VISUAL=(/bin/sh -c 'test \"$(cat \"$1\")\" = \"echo draft\" ",
                    "&& printf \"echo SAVED\\necho SECOND\\n\" > \"$1\"' sh '{file}')\r",
                )
                .as_bytes(),
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo draft\x1be").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"\x7f-EDITED\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"VISUAL=(/bin/sh -c 'printf \"echo FAILED\\n\" > \"$1\"; exit 3' sh)\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo preft\x1b[D\x1b[D\x1be").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"\x7f\x7fa\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "SAVED\nSECOND-EDITED\npaft\n",
    );
}

#[test]
fn external_editor_preference_applies_argv_to_the_real_editor() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(
                concat!(
                    "config try editor.external-command /bin/sh -c '",
                    "test \"$1\" = \"two words\" && test -z \"$2\" && ",
                    "printf \"echo CONFIGURED\\n\" > \"$3\"' sh 'two words' '' '{file}'\r"
                )
                .as_bytes(),
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo draft\x1be").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "CONFIGURED\n",
    );
}

#[test]
fn picker_provider_preference_completes_function_names_and_uses_the_selection() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"fn zzpref-picker { yield {{{{label: 'preferred result', value: 'from picker'}}}} }; bind emacs ctrl-o editor pick-provider\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config try picker.provider zzpref-p\t")
                .unwrap();
            read_until(tty, received, "config try picker.provider zzpref-picker ");
            tty.write_all(b"\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo \x0f").unwrap();
            read_until(tty, received, "preferred result");
            tty.write_all(b"\r\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "from picker\n",
    );
}

#[test]
fn cursor_help_opens_the_pipeline_segments_docs_and_preserves_the_draft() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"true | :to json riht\x1b[D\x1b[D\x1bh")
                .unwrap();
            read_until(tty, received, "Usage  :to");
            tty.write_all(b"q").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"g\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "\"right\"\n",
    );
}

#[test]
fn cursor_help_passes_external_command_names_to_man() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("rcrs-test-man-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let result = std::panic::catch_unwind(|| {
        let man = dir.join("man");
        std::fs::write(&man, "#!/bin/sh\nprintf 'manual for <%s>\\n' \"$1\" >&2\n").unwrap();
        std::fs::set_permissions(&man, std::fs::Permissions::from_mode(0o700)).unwrap();
        let configure = format!(
            "path=({} /usr/bin /bin)\r",
            rcrs::completion::quote(dir.to_str().unwrap())
        );
        with_keys_prompt(
            |tty, received| {
                tty.write_all(configure.as_bytes()).unwrap();
                wait_for_keys_prompt(tty, received);
                tty.write_all(b"/usr/bin/printf 'ex%s' ample\x1bh").unwrap();
                read_until(tty, received, "manual for <printf>");
                read_until(tty, received, "\x1b[?2004h");
                tty.write_all(b"\r").unwrap();
                wait_for_keys_prompt(tty, received);
            },
            "example",
        );
    });
    let _ = std::fs::remove_dir_all(dir);
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn typed_command_abbreviation_expands_visibly_and_can_be_bypassed() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"theme use rc; prompt=(keys^'> ' '')\r")
            .unwrap();
        wait_for_keys_prompt(&mut tty, &mut received);
        for command in [
            b"rcrs_abbreviations=(say 'echo expanded'); fn say { echo literal }\r".as_slice(),
            b"say test\r",
            b"say\x1b \r",
            b"say \x1f\r",
            b"echo say test\r",
            b"'say' test\r",
        ] {
            tty.write_all(command).unwrap();
            wait_for_keys_prompt(&mut tty, &mut received);
        }
        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(
            output,
            "expanded test\nliteral\nliteral\nsay test\nliteral\n"
        );
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn kill_ring_menu_selects_an_older_cut_and_cancels_without_changing_the_draft() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"bind emacs ctrl-o editor browse-kill-ring\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo alpha beta\x17\x17\x19\x0f").unwrap();
            read_until(tty, received, "Kill ring (2)");
            read_until(tty, received, "beta");
            tty.write_all(b"beta\r-selected\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo untouched\x0f").unwrap();
            read_until(tty, received, "Kill ring (2)");
            tty.write_all(b"\x07\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo \x0f").unwrap();
            read_until(tty, received, "Kill ring (2)");
            tty.write_all(b"\x1b[B\r\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "beta-selected\nuntouched\nbeta\n",
    );
}

#[test]
fn alternative_menu_examples_work_in_the_editor() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b". ./examples/menus/palette.rc; . ./examples/menus/grid.rc; menu use completion.argument grid; complete static echo -- Alpha Beta Gamma Delta Epsilon\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo \t").unwrap();
            read_until(tty, received, "Choices  1/5");
            tty.write_all(b"\x1b[B").unwrap();
            read_until(tty, received, "Choices  3/5");
            tty.write_all(b"\x1b[Z").unwrap();
            read_until(tty, received, "Choices  2/5");
            tty.write_all(b"\r\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo alpha\x1bx").unwrap();
            read_until(tty, received, "Actions > ");
            tty.write_all(b"beginning-of-line").unwrap();
            read_until(tty, received, "Actions > beginning-of-line");
            tty.write_all(b"\r").unwrap();
            tty.write_all(b"echo prefix; \r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "Beta\nprefix\nalpha\n",
    );
}

#[test]
fn menu_frontend_renders_completion_and_editor_actions() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn ui-ribbon { yield {{rows: {{ {{ {{text: 'RIBBON '}}, {{text: **{:get context $1} }}, {{text: ' '}}, {{text: **{:get query $1} }} }} }} }} }; menu define ribbon {{offer: query, render: ui-ribbon}}; menu use completion ribbon; menu use picker.editor-actions ribbon; complete static echo -- programmable-only",
            );
            tty.write_all(b"echo program\t").unwrap();
            read_until(tty, received, "RIBBON completion.argument");
            tty.write_all(b"only").unwrap();
            read_until(tty, received, "RIBBON completion.argument only");
            tty.write_all(b"\r\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo untouched\x1bx").unwrap();
            read_until(tty, received, "RIBBON picker.editor-actions");
            tty.write_all(b"\x07\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "programmable-only\nuntouched\n",
    );
}

#[test]
fn menu_frontend_updates_keys_and_returns_a_foreground_choice() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn ribbon-key { if (~ **{:get {{event, name}} '' $1} cancel && ! ~ **{:get query $1} '') yield {{action: set-query, query: ''}}; yield {{action: default}} }; fn ribbon-choice { yield {{action: accept, id: c1}} }; menu define ribbon {{offer: query, update: ribbon-key}}; menu bind ribbon ctrl-t foreground ribbon-choice; menu use completion.argument ribbon; complete static echo -- program-east program-west",
            );
            tty.write_all(b"echo program\t").unwrap();
            read_until(tty, received, "Filter (2)");
            tty.write_all(b"east").unwrap();
            read_until(tty, received, "Filter (1): east");
            tty.write_all(b"\x1b").unwrap();
            read_until(tty, received, "Filter (2): ");
            tty.write_all(b"\x14").unwrap();
            read_until(tty, received, "\x1b[?2004l");
            read_until(tty, received, "\x1b[?2004h");
            read_until(tty, received, "echo program-west");
            tty.write_all(b"\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "program-west\n",
    );
}

#[test]
fn menu_frontend_accept_is_a_command_and_annotations_reach_stock_rows() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn stop-enter { if (~ **{:get {{event, name}} '' $1} accept) yield {{action: stay}}; yield {{action: default}} }; fn show-note { yield {{c0: 'ROW-NOTE'}} }; menu define ribbon {{offer: query, update: stop-enter, annotate: show-note}}; menu use completion ribbon; complete static echo -- program-east",
            );
            tty.write_all(b"echo program\t").unwrap();
            read_until(tty, received, "ROW-NOTE");
            tty.write_all(b"\r\x07\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "program\n",
    );
}

#[test]
fn menu_frontend_accept_from_loading_is_consumed() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn slow-match { sleep 0.15; yield {{c1}} }; fn menu-default { yield {{action: default}} }; menu define ribbon {{offer: query, update: menu-default, match: slow-match}}; menu bind ribbon ctrl-t accept; menu use completion ribbon; complete static echo -- program-east program-west",
            );
            tty.write_all(b"echo program\t\x14").unwrap();
            read_until(tty, received, "Filter (1)");
            tty.write_all(b"\x07").unwrap();
            read_until(tty, received, "echo program");
            tty.write_all(b"\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "program\n",
    );
}

#[test]
fn menu_frontend_replay_uses_the_original_key() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn menu-default { yield {{action: default}} }; menu define ribbon {{offer: query, update: menu-default}}; menu bind ribbon ctrl-t replay; menu use completion ribbon; complete static echo -- program-east program-west",
            );
            tty.write_all(b"echo program\t").unwrap();
            read_until(tty, received, "Filter (2)");
            tty.write_all(b"w\x14x").unwrap();
            read_until(tty, received, "progrmax");
            tty.write_all(b"\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "progrmax\n",
    );
}

#[test]
fn menu_foreground_fixture() {
    if std::env::var_os("RCRS_TEST_MENU_FOREGROUND").is_none() {
        return;
    }
    let mut modes = std::mem::MaybeUninit::<libc::termios>::uninit();
    unsafe {
        assert_eq!(libc::tcgetpgrp(libc::STDIN_FILENO), libc::getpgrp());
        assert_eq!(libc::tcgetattr(libc::STDIN_FILENO, modes.as_mut_ptr()), 0);
        assert_ne!(modes.assume_init().c_lflag & libc::ICANON, 0);
    }
    eprintln!("FOREGROUND-FIXTURE-READY");
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    assert_eq!(input.trim(), "resume-fixture");
}

#[test]
fn menu_frontend_foreground_stop_resume_and_interrupt_restore_the_terminal() {
    with_keys_prompt_terminal(
        true,
        |tty, received| {
            let helper = std::env::current_exe().unwrap();
            write!(tty, "fn foreground-check {{ RCRS_TEST_MENU_FOREGROUND=1 '{}' --exact menu_foreground_fixture --nocapture >[1=2]; yield {{{{action: accept, id: c1}}}} }}; menu define ribbon {{{{offer: query}}}}; menu bind ribbon ctrl-t foreground foreground-check; menu use completion ribbon; complete static echo -- program-east program-west\r",helper.to_string_lossy().replace('\'', "''")).unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo program\t\x14").unwrap();
            read_until(tty, received, "FOREGROUND-FIXTURE-READY");
            let foreground = unsafe { libc::tcgetpgrp(tty.as_raw_fd()) };
            assert!(foreground > 0);
            tty.write_all(b"\x1a").unwrap();
            read_until(tty, received, "\x1b[?2004h");
            read_until(tty, received, "Filter (2)");
            tty.write_all(b"\x07\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"fg\r").unwrap();
            read_until(tty, received, "\x1b[?2004l");
            // The editor disables bracketed paste before the resumed job owns
            // the terminal. Wait for the actual handoff before sending input.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let mut modes = std::mem::MaybeUninit::<libc::termios>::uninit();
                let group = unsafe { libc::tcgetpgrp(tty.as_raw_fd()) };
                assert_eq!(
                    unsafe { libc::tcgetattr(tty.as_raw_fd(), modes.as_mut_ptr()) },
                    0
                );
                let modes = unsafe { modes.assume_init() };
                if group == foreground && modes.c_lflag & libc::ICANON != 0 {
                    break;
                }
                assert!(Instant::now() < deadline, "job did not regain the terminal");
                std::thread::sleep(Duration::from_millis(1));
            }
            tty.write_all(b"resume-fixture\r").unwrap();
            read_until(tty, received, "test result:");
            read_until(tty, received, "\x1b[?2004h");
            read_until(tty, received, "keys> ");

            tty.write_all(b"echo program\t\x14").unwrap();
            read_until(tty, received, "FOREGROUND-FIXTURE-READY");
            tty.write_all(b"\x03").unwrap();
            read_until(tty, received, "\x1b[?2004h");
            read_until(tty, received, "Filter (2)");
            tty.write_all(b"\x07\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "program\nprogram\n",
    );
}

#[test]
fn menu_frontend_timeout_falls_back_to_stock_once() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn slow-render { sleep 1; yield {{rows: {{ {{ {{text: 'STALE-MENU-RENDER'}} }} }} }} }; menu define ribbon {{offer: query, render: slow-render}}; menu use completion ribbon; complete static echo -- program-east program-west",
            );
            tty.write_all(b"echo program\t").unwrap();
            read_until(tty, received, "timed out");
            read_until(tty, received, "Filter (2)");
            tty.write_all(b"\r\r").unwrap();
            let mut transcript = read_until(tty, received, "\x1b[?2004l");
            transcript.extend(read_until(tty, received, "\x1b[?2004h"));
            transcript.extend(read_until(tty, received, "keys> "));
            let transcript = String::from_utf8_lossy(&transcript);
            assert!(!transcript.contains("STALE-MENU-RENDER"));
            assert!(!transcript.contains("timed out"));
        },
        "program-east\n",
    );
}

#[test]
fn emacs_command_picker_can_run_an_action_against_the_open_draft() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"echo alpha beta\x17\x17\x19\x1bx").unwrap();
            read_until(tty, received, "Editor command");
            tty.write_all(b"yank-pop\r-selected\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo untouched\x1bx").unwrap();
            read_until(tty, received, "Editor command");
            tty.write_all(b"forward\x07\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "beta-selected\nuntouched\n",
    );
}

#[test]
fn colon_opens_the_command_picker_in_vi_normal_mode() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"rcrs_keymap=vi; bind vi-insert ctrl-o editor vi-normal\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo a:b\x0f:").unwrap();
            read_until(tty, received, "Editor command");
            tty.write_all(b"vi-append-at-end\r-suffix\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "a:b-suffix\n",
    );
}

#[test]
fn command_picker_shows_current_bindings_and_hides_replaced_shortcuts() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"bind emacs alt-y editor ignore; bind emacs ctrl-o editor yank-pop; bind chord emacs 'k j' editor yank-pop; bind vi-insert ctrl-v editor yank-pop\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo still-editing\x1bxyank-pop").unwrap();
            read_until(tty, received, "Editor command (1): yank-pop");
            let row = read_until(tty, received, "ctrl-o, k j");
            let row = String::from_utf8_lossy(&row);
            assert!(!row.contains("alt-y"));
            assert!(!row.contains("ctrl-v"));
            tty.write_all(b"\x07\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "still-editing\n",
    );
}

#[test]
fn describe_key_inspects_a_chord_and_completion_fallback_without_running_commands() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "touched=no; fn observed { touched=yes; echo unexpected }; bind emacs ctrl-v observed; bind emacs ctrl-o editor describe-key; bind completion ctrl-o editor describe-key; bind chord emacs 'k j' observed; complete static echo -- alpha omega",
            );

            tty.write_all(b"echo draft\x0f").unwrap();
            read_until(tty, received, "Describe key (emacs)");
            tty.write_all(b"\x16").unwrap();
            read_until(tty, received, "ctrl-v: observed (emacs, user)");

            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Describe key (emacs)");
            tty.write_all(b"kj").unwrap();
            read_until(tty, received, "k j: observed (emacs, user)");

            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Describe key (emacs)");
            tty.write_all(b"k").unwrap();
            read_until(tty, received, "k: self-insert (emacs, preset)");

            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Describe key (emacs)");
            tty.write_all(b"\x15").unwrap();
            read_until(tty, received, "ctrl-u: editor backward-kill-line");

            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Describe key (emacs)");
            tty.write_all(b"\x1c").unwrap();
            read_until(tty, received, "ctrl-\\: unbound in emacs");

            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Describe key (emacs)");
            tty.write_all(b"\x07-ok\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo \t").unwrap();
            read_until(tty, received, "omega");
            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Describe key (completion)");
            tty.write_all(b"\x16").unwrap();
            read_until(
                tty,
                received,
                "ctrl-v: observed (completion fallback to emacs, user)",
            );
            read_until(tty, received, "omega");
            tty.write_all(b"\x07$touched\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "draft-ok\nno\n",
    );
}

#[test]
fn prefix_hints_follow_resize_and_disappear_without_changing_dispatch() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"bind emacs 'ctrl-x ctrl-e' editor backward-char; bind emacs 'ctrl-x ctrl-r' editor forward-char; bind chord emacs 'k j' editor backward-char\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo abc\x18").unwrap();
            read_until(tty, received, "ctrl-x  ctrl-e → editor backward-char");
            read_until(tty, received, "ctrl-x  ctrl-r → editor forward-char");

            let size = libc::winsize {
                ws_row: 20,
                ws_col: 28,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            // TIOCSWINSZ copies this live size to the PTY.
            assert_eq!(
                unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCSWINSZ, &size) },
                0
            );
            let resized = read_until(tty, received, "ctrl-x  ctrl-r → editor for");
            let resized = String::from_utf8_lossy(&resized);
            assert!(!resized.contains("backward-char"));

            tty.write_all(b"\x1b").unwrap();
            read_until(tty, received, "keys> ");
            tty.write_all(b"\x18zkjX\x18\x05Y\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "abcYXz\n",
    );
}

#[test]
fn browse_help_from_editor_preserves_the_draft_cursor() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"bind emacs ctrl-o editor browse-help\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo daft\x1b[D\x1b[D\x1b[D\x0f").unwrap();
            read_until(tty, received, "Help Home");
            tty.write_all(b"save draft").unwrap();
            read_until(tty, received, "editor push-line");
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"r\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "draft\n",
    );
}

#[test]
fn preferences_from_editor_apply_locally_and_preserve_the_draft_cursor() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"bind emacs ctrl-o editor preferences\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"echo daft\x1b[D\x1b[D\x1b[D\x0f").unwrap();
            read_until(tty, received, "Preferences · This terminal only");
            tty.write_all(b"/history.private\r").unwrap();
            read_until(tty, received, "Preferences / Private history");
            tty.write_all(b"\x1b[B\r").unwrap();
            read_until(tty, received, "Applied · This terminal");
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"r\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo $rcrs_history_private\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "draft\n1\n",
    );
}

struct ProfilePty {
    tty: File,
    child: std::process::Child,
    received: Vec<u8>,
}

impl ProfilePty {
    fn new(root: &std::path::Path) -> Self {
        let (tty, slave) = editor_pty();
        let child = common::rcrs_command()
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_STATE_HOME", root.join("state"))
            .env("HOME", root)
            .env("NO_COLOR", "1")
            .env("RCRS_HISTORY_PERSIST", "0")
            .env("RCRS_TERMINAL_INTEGRATION", "0")
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave)
            .spawn()
            .unwrap();
        let mut terminal = Self {
            tty,
            child,
            received: Vec::new(),
        };
        terminal.expect("keys> ");
        terminal
    }

    fn send(&mut self, keys: &[u8]) {
        self.tty.write_all(keys).unwrap();
    }

    fn expect(&mut self, fragment: &str) -> Vec<u8> {
        read_until(&mut self.tty, &mut self.received, fragment)
    }

    fn command(&mut self, command: &str, output: Option<&str>) {
        self.send(format!("{command}\r").as_bytes());
        self.expect("\x1b[?2004l");
        if let Some(output) = output {
            self.expect(output);
        }
        self.expect("\x1b[?2004h");
        self.expect("keys> ");
    }

    fn resize(&self, rows: u16, columns: u16) {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        assert_eq!(
            unsafe { libc::ioctl(self.tty.as_raw_fd(), libc::TIOCSWINSZ, &size) },
            0
        );
    }
}

impl Drop for ProfilePty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn directory_trust_is_live_and_persistent_in_the_terminal() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("rcrs-trust-pty-{}", std::process::id()));
    fs::create_dir_all(root.join("rcrs")).unwrap();
    let root = root.canonicalize().unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let profile = root.join("rcrs/rc");
    fs::write(
        &profile,
        format!(
            "theme use rc\nprompt=('keys> ' '')\npath=('{}' /usr/bin /bin)\n",
            root.display()
        ),
    )
    .unwrap();
    let program = root.join("tmux");
    fs::write(&program, "#!/bin/sh\nprintf 'project\\n'\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    {
        let mut terminal = ProfilePty::new(&root);
        terminal.command(&format!("cd '{}'", root.display()), None);
        terminal.command(
            &format!(
                "config set completion.trusted-directories '{}'",
                root.display()
            ),
            None,
        );
        terminal.send(b"tmux attach -t pro\t");
        terminal.expect("project ");
        terminal.send(b"\x03");
        wait_for_keys_prompt(&mut terminal.tty, &mut terminal.received);
        assert!(
            fs::read_to_string(&profile)
                .unwrap()
                .contains("completion.trusted-directories")
        );
    }
    {
        let mut terminal = ProfilePty::new(&root);
        terminal.command(&format!("cd '{}'", root.display()), None);
        terminal.send(b"tmux attach -t pro\t");
        terminal.expect("project ");
        terminal.send(b"\x03");
        wait_for_keys_prompt(&mut terminal.tty, &mut terminal.received);
        terminal.command("config reset completion.trusted-directories", None);
        assert!(
            !fs::read_to_string(&profile)
                .unwrap()
                .contains("completion.trusted-directories")
        );
    }
}

#[test]
fn shared_preferences_keep_pending_input_through_conflicts_and_failed_saves() {
    use std::fs;

    let root = std::env::temp_dir().join(format!("rcrs-prefs-concurrent-{}", std::process::id()));
    fs::create_dir_all(root.join("rcrs")).unwrap();
    let rc = root.join("rcrs/rc");
    fs::write(&rc, "theme use rc\nprompt=('keys> ' '')\n").unwrap();
    let result = std::panic::catch_unwind(|| {
        let mut a = ProfilePty::new(&root);
        let mut b = ProfilePty::new(&root);
        a.resize(26, 100);
        a.send(b"config browse editor.chord-timeout\r");
        a.expect("Preferences / Chord timeout");
        a.send(b"\x15250");
        a.expect("Value: 250");
        b.command("config set history.private true", None);
        b.command("config set editor.chord-timeout 500", None);

        // A narrow resize must preserve a partially entered value.
        a.resize(10, 40);
        a.expect("Value: 250");
        a.resize(26, 100);
        a.expect("Value: 250");
        a.send(b"\r");
        a.expect("Saved now: 500");
        a.expect("Your edit: 250");
        a.send(b"\x1b[B\x1b[B\r");
        a.expect("Applied · This terminal");
        a.send(b"q");
        a.expect("keys> ");
        a.command("echo $rcrs_chord_timeout_ms", Some("250\r\n"));
        b.command("echo $rcrs_chord_timeout_ms", Some("500\r\n"));
        a.command("echo $rcrs_history_private", Some("1\r\n"));

        a.send(b"config browse editor.chord-timeout\r");
        a.expect("Preferences / Chord timeout");
        a.send(b"\x15700");
        a.expect("Value: 700");
        let lock = root.join("rcrs/.rc.preferences.lock");
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
        let saved = fs::read(&rc).unwrap();
        a.send(b"\r");
        a.expect("Ctrl-L Local");
        a.expect("Value: 700");
        assert_eq!(fs::read(&rc).unwrap(), saved);
        a.send(b"\x0c\r");
        a.expect("Applied · This terminal");
        a.send(b"q");
        a.expect("keys> ");
        a.command("echo $rcrs_chord_timeout_ms", Some("700\r\n"));
        b.command("echo $rcrs_chord_timeout_ms", Some("500\r\n"));
    });
    fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn shared_environment_preferences_update_command_lookup_completion_and_shell_expansion() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("rcrs-env-preferences-{}", std::process::id()));
    let old_bin = root.join("old bin");
    let new_bin = root.join("new bin");
    let home = root.join("new home");
    let exported_home = root.join("exported home");
    for directory in [
        &root.join("rcrs"),
        &old_bin,
        &new_bin,
        &home,
        &exported_home,
    ] {
        fs::create_dir_all(directory).unwrap();
    }
    for (directory, names, output) in [
        (
            &old_bin,
            ["env-probe-alpha", "env-probe-beta"],
            "old-command",
        ),
        (
            &new_bin,
            ["env-probe-gamma", "env-probe-delta"],
            "new-command",
        ),
    ] {
        for name in names {
            let executable = directory.join(name);
            fs::write(&executable, format!("#!/bin/sh\nprintf '%s\\n' {output}\n")).unwrap();
            fs::set_permissions(executable, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    fs::write(
        root.join("rcrs/rc"),
        format!(
            "theme use rc\nprompt=('keys> ' '')\npath=('{}' /bin /usr/bin)\n",
            old_bin.display()
        ),
    )
    .unwrap();
    let result = std::panic::catch_unwind(|| {
        let mut a = ProfilePty::new(&root);
        let mut b = ProfilePty::new(&root);
        b.resize(26, 100);
        b.send(b"env-probe-\t");
        b.expect("env-probe-alpha");
        b.expect("env-probe-beta");
        a.command(
            &format!(
                "config set environment.path '{}' /bin /usr/bin",
                new_bin.display()
            ),
            None,
        );
        b.expect("keys> \x1b[0menv-probe-");
        b.send(b"\t");
        b.expect("env-probe-delta");
        b.expect("env-probe-gamma");
        b.send(b"\x03\x03");
        b.expect("keys> ");
        b.command("env-probe-gamma", Some("new-command\r\n"));
        b.command(
            // GNU printenv may quote values when stdout is a terminal.
            "/usr/bin/printenv PATH | /bin/cat",
            Some(&format!("{}:/bin:/usr/bin\r\n", new_bin.display())),
        );

        b.send(b"config browse environment.ifs\r");
        b.expect("Preferences / Substitution separators");
        b.expect("\\u0020\\t\\n\\r");
        b.send(b"\x15\\t\r");
        b.expect("Saved · Applied live");
        b.send(b"q");
        b.expect("keys> ");
        a.command(
            "echo `{ /usr/bin/printf 'left\\tright' }",
            Some("left right\r\n"),
        );

        a.command(
            &format!("config set environment.home '{}'", home.display()),
            None,
        );
        a.command(
            &format!(
                "config set environment.exported-home '{}'",
                exported_home.display()
            ),
            None,
        );
        b.command("echo ~", Some(&format!("{}\r\n", exported_home.display())));
        b.command("cd", None);
        b.command(
            "/bin/pwd",
            Some(&format!("{}\r\n", home.canonicalize().unwrap().display())),
        );
    });
    fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn environment_browser_adds_arbitrary_variables_and_edits_conventional_lists() {
    use std::fs;

    let root = std::env::temp_dir().join(format!("rcrs-env-general-{}", std::process::id()));
    fs::create_dir_all(root.join("rcrs")).unwrap();
    fs::write(root.join("rcrs/rc"), "theme use rc\nprompt=('keys> ' '')\nMANPATH='/first::/last'\nPREFS_GENERIC_EXISTING=original\n").unwrap();
    let result = std::panic::catch_unwind(|| {
        let mut a = ProfilePty::new(&root);
        let mut b = ProfilePty::new(&root);
        a.resize(26, 110);
        b.resize(26, 110);
        a.send(b"config browse environment\r");
        a.expect("Preferences");
        a.send(b"n");
        a.expect("Add an environment variable");
        a.send(b"PREFS_GENERIC_CREATED\r");
        a.expect("Preferences / PREFS_GENERIC_CREATED");
        a.expect("Word 1:");
        a.send(b"literal value; still text\r");
        a.expect("Saved · Applied live");
        a.send(b"q");
        a.expect("keys> ");
        b.command(
            "/usr/bin/printenv PREFS_GENERIC_CREATED | /bin/cat",
            Some("literal value; still text\r\n"),
        );

        a.send(b"config browse environment.MANPATH\r");
        a.expect("Preferences / MANPATH");
        a.expect("Word 3: /last");
        a.send(b"\t/middle\r");
        a.expect("Saved · Applied live");
        a.send(b"q");
        a.expect("keys> ");
        b.command(
            "/usr/bin/printenv MANPATH | /bin/cat",
            Some("/first:/middle:/last\r\n"),
        );

        b.send(b"config show environment.PREFS_GENERIC_CREA\t");
        b.expect("PREFS_GENERIC_CREATED ");
        b.send(b"\x03");
        b.expect("keys> ");
        a.command("config reset environment.PREFS_GENERIC_CREATED", None);
        b.command(
            "config show environment.PREFS_GENERIC_CREATED |> :get effective |> :to json",
            Some("{\"inherit\":true}\r\n"),
        );
    });
    fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn programmable_preference_value_picker_returns_a_preview_before_apply() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn value-ui { yield {{rows: {{ {{ {{text: 'VALUE PICKER '}}, {{text: **{:get context $1} }} }} }} }} }; fn value-choose { yield {{action: accept, id: c1}} }; menu define value-ui {{offer: query, render: value-ui}}; menu bind value-ui ctrl-t foreground value-choose; menu use picker.preferences value-ui; menu use picker.preferences.settings stock; bind emacs ctrl-o editor preferences",
            );

            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Preferences · This terminal only");
            tty.write_all(b"/appearance.theme\r").unwrap();
            read_until(tty, received, "Preferences / Prompt theme");
            tty.write_all(b"/").unwrap();
            read_until(tty, received, "VALUE PICKER picker.preferences.theme");
            tty.write_all(b"\x1b").unwrap();
            read_until(tty, received, "Preferences / Prompt theme");
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);

            for apply in [false, true] {
                tty.write_all(b"\x0f").unwrap();
                read_until(tty, received, "Preferences · This terminal only");
                tty.write_all(b"/history.private\r").unwrap();
                read_until(tty, received, "Preferences / Private history");
                tty.write_all(b"/").unwrap();
                read_until(tty, received, "VALUE PICKER picker.preferences.enum");
                tty.write_all(b"\x14").unwrap();
                read_until(tty, received, "Preferences / Private history");
                read_until(tty, received, "> [x] On");
                if apply {
                    tty.write_all(b"\r").unwrap();
                    read_until(tty, received, "Applied · This terminal");
                }
                tty.write_all(b"\x03").unwrap();
                wait_for_keys_prompt(tty, received);
                tty.write_all(b"config show history.private |> :get effective |> :to json\r")
                    .unwrap();
                wait_for_keys_prompt(tty, received);
            }
        },
        "false\ntrue\n",
    );
}

#[test]
fn menu_frontend_preview_renders_the_proposed_route_and_preserves_the_shell_draft() {
    with_keys_prompt(
        |tty, received| {
            submit_setup(
                tty,
                received,
                "fn sample-render { if (~ **{:get preview $1} true) { yield {{rows: {{ {{ {{text: 'SAMPLE FRONTEND '}}, {{text: **{:get context $1} }} }} }} }} }; yield {{rows: {{ {{ {{text: 'LIVE FRONTEND'}} }} }} }} }; menu define zzpreview {{offer: query, render: sample-render}}; menu use completion.git.branch stock; bind completion ctrl-v echo UNEXPECTED; bind emacs ctrl-o editor preferences",
            );
            tty.write_all(b"echo original draft\x0f").unwrap();
            read_until(tty, received, "Preferences · This terminal only");
            tty.write_all(b"/menu.route.completion.git.branch\r")
                .unwrap();
            read_until(tty, received, "Preferences / completion.git.branch");
            tty.write_all(b"/zzpreview").unwrap();
            read_until(tty, received, "> zzpreview");
            tty.write_all(b"\x14").unwrap();
            read_until(
                tty,
                received,
                "Menu preview: zzpreview [completion.git.branch]",
            );
            read_until(tty, received, "SAMPLE FRONTEND completion.git.branch");
            // Ordinary shell-command bindings cannot run in the test menu.
            tty.write_all(b"\x16\r").unwrap();
            read_until(tty, received, "Sample selected · main · Preview only");
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(
                b"config show menu.route.completion.git.branch |> :get frontend |> :to json\r",
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "original draft\n\"stock\"\n",
    );
}

#[test]
fn failing_preference_value_frontend_returns_to_stock_search() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"menu define unavailable {{offer: query, render: missing-render}}; menu use picker.preferences.enum unavailable; bind emacs ctrl-o editor preferences\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"\x0f").unwrap();
            read_until(tty, received, "Preferences · This terminal only");
            tty.write_all(b"/history.private\r").unwrap();
            read_until(tty, received, "Preferences / Private history");
            tty.write_all(b"/").unwrap();
            read_until(tty, received, "unknown menu function missing-render");
            tty.write_all(b"on").unwrap();
            read_until(tty, received, "> [x] On");
            tty.write_all(b"\r").unwrap();
            read_until(tty, received, "Applied · This terminal");
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config show history.private |> :get effective |> :to json\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "true\n",
    );
}

#[test]
fn preference_value_completion_includes_registered_themes_and_typed_choices() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"config set appearance.theme \t").unwrap();
            read_until(tty, received, "agnoster");
            tty.write_all(b"\x03\x03").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"theme define zzpref -- segment primary text value 'keys> '\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config set appearance.theme zzpr\t")
                .unwrap();
            read_until(tty, received, "config set appearance.theme zzpref ");
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"config try appearance.theme zzpr\t\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config show appearance.theme |> :get effective |> :to json\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config try completion.matching sm\t\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config show completion.matching |> :get effective |> :to json\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config try history.private f\t\r").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo $rcrs_history_private\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "\"zzpref\"\n\"smart\"\n0\n",
    );
}

#[test]
fn config_apply_validates_and_applies_a_dictionary_in_the_parent_shell() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(
                b"config apply --local {{'completion.matching': smart, 'history.private': true}}\r",
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config show completion.matching |> :get effective |> :to json\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"echo $rcrs_history_private\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"config apply --local {{'history.private': false, 'editor.chord-timeout': invalid}}\r").unwrap();
            read_until(tty, received, "expects a positive integer");
            read_until(tty, received, "keys> ");
            tty.write_all(b"echo $rcrs_history_private\r").unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b":parse json '{\"history.private\":null}' |> config apply --local\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"config show history.private |> :get effective |> :to json\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "\"smart\"\n1\n1\nfalse\n",
    );
}

#[test]
fn config_completes_discovered_menu_routes_and_frontend_values() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(
                b"menu define zzroute {{offer: query}}; menu use completion.custom zzroute\r",
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"config try menu.route.completion.cust\tzzr\t\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(
                b"config show menu.route.completion.custom |> :get frontend |> :to json\r",
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);

            tty.write_all(b"config try menu.route.completion.custom inh\t\r")
                .unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(
                b"config show menu.route.completion.custom |> :get frontend |> :to json\r",
            )
            .unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "\"zzroute\"\n\"stock\"\n",
    );
}

#[test]
fn draft_analysis_recovers_help_and_explains_a_pending_heredoc() {
    with_keys_prompt(
        |tty, received| {
            tty.write_all(b"\x1b[200~fn cd { builtin cd $* }\necho )\ncd /tmp\x1b[201~\x1bh")
                .unwrap();
            read_until(tty, received, "Function defined in draft on line 1.");
            read_until(tty, received, "Usage  cd [DIRECTORY]");
            tty.write_all(b"q").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"\x03").unwrap();
            wait_for_keys_prompt(tty, received);
            tty.write_all(b"cat <<END\r").unwrap();
            read_until(tty, received, "expected heredoc delimiter END");
            tty.write_all(b"pending text\rEND\r").unwrap();
            wait_for_keys_prompt(tty, received);
        },
        "pending text\n",
    );
}

#[test]
fn tutorial_runs_at_the_foreground_prompt_and_returns_to_the_editor() {
    let (mut tty, slave) = editor_pty();
    let mut child = common::rcrs_command()
        .args(["--dialect=plan9port", "--structured-data", "-p", "-i"])
        .env("TERM", "xterm-256color")
        .env_remove("NO_COLOR")
        .env("RCRS_HISTORY_PERSIST", "0")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env_remove("RCRS_TUTORIAL_COACH")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"tutorial beginner\r").unwrap();
        read_until(
            &mut tty,
            &mut received,
            "\x1b[1;96mrcrs  ╱  Your first command",
        );
        read_until(&mut tty, &mut received, "rc  › ");
        tty.write_all(b":begin\necho hello\necho hello rcrs\n:cancel\n")
            .unwrap();
        read_until(&mut tty, &mut received, "Draft canceled");
        tty.write_all(b"echo hello rcrs\n").unwrap();
        read_until(&mut tty, &mut received, "Well done.");
        tty.write_all(b":quit\n").unwrap();
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"echo PARENT-OK\r").unwrap();
        read_until(&mut tty, &mut received, "PARENT-OK\r\n");
        read_until(&mut tty, &mut received, "% ");
        tty.write_all(b"\x04").unwrap();
        assert!(wait_for_pty_child(&mut child, &mut tty, &mut received).success());
    }));
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn parent_pipeline_restores_descriptors_and_jobs() {
    use std::os::unix::process::CommandExt;

    for dialect in ["plan9port", "rakitzis"] {
        let (mut tty, slave) = editor_pty();
        let mut command = common::rcrs_command();
        command
            .args(["--dialect", dialect, "--structured-data", "-p", "-i"])
            .env("NO_COLOR", "1")
            .env("RCRS_TERMINAL_INTEGRATION", "0")
            .env("RCRS_HISTORY_PERSIST", "0")
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave);
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1
                    || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().unwrap();
        let shell_group = child.id() as i32;
        let mut job_group = shell_group;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut received = Vec::new();
            read_until(&mut tty, &mut received, "\x1b[?2004h");
            tty.write_all(b"theme use rc; prompt=('pipe-test> ' '')\r")
                .unwrap();
            read_until(&mut tty, &mut received, "pipe-test> ");

            let group = |tty: &File| unsafe { libc::tcgetpgrp(tty.as_raw_fd()) };
            let assert_editor = |tty: &mut File, received: &mut Vec<u8>| {
                let output = read_until(tty, received, "\x1b[?2004h");
                assert!(!String::from_utf8_lossy(&output).contains("\r\nnever-"));
                read_until(tty, received, "pipe-test> ");
                assert_eq!(group(tty), shell_group);
            };
            tty.write_all(b"true | { marker=loop-live; whatis marker; while (true) { true } }; echo never-loop\r").unwrap();
            read_until(&mut tty, &mut received, "\x1b[?2004lmarker=loop-live\r\n");
            job_group = group(&tty);
            assert_ne!(job_group, shell_group);
            tty.write_all(b"\x03").unwrap();
            assert_editor(&mut tty, &mut received);
            assert_eq!(unsafe { libc::kill(-job_group, 0) }, -1);

            tty.write_all(b"/bin/sh -c 'trap \"\" INT; printf \"blocked-%s\\n\" read >&2; exec /bin/sleep 20' | :read json -\r")
                .unwrap();
            read_until(&mut tty, &mut received, "\x1b[?2004lblocked-read\r\n");
            job_group = group(&tty);
            tty.write_all(b"\x03").unwrap();
            assert_editor(&mut tty, &mut received);
            assert_eq!(unsafe { libc::kill(-job_group, 0) }, -1);

            tty.write_all(b"fn again { yield {{again}} }; fn begin { printf 'applying-%s\\n' recursively >[1=2]; yield {{again}} }; begin | /bin/cat; echo never-application\r").unwrap();
            read_until(
                &mut tty,
                &mut received,
                "\x1b[?2004lapplying-recursively\r\n",
            );
            job_group = group(&tty);
            tty.write_all(b"\x03").unwrap();
            assert_editor(&mut tty, &mut received);

            tty.write_all(b"/bin/sh -c 'printf \"tty-%s\\n\" ready >&2; exec /bin/cat' | { :read json - |> :to json }\r")
                .unwrap();
            read_until(&mut tty, &mut received, "\x1b[?2004ltty-ready\r\n");
            job_group = group(&tty);
            tty.write_all(b"{\"terminal\":true}\n\x04").unwrap();
            read_until(
                &mut tty,
                &mut received,
                "{\"terminal\":true}\r\n\x1b[?2004h",
            );
            read_until(&mut tty, &mut received, "pipe-test> ");
            assert_eq!(group(&tty), shell_group);

            let external = |tty: &mut File, received: &mut Vec<u8>| {
                tty.write_all(b"true | /bin/sh -c 'printf \"stage-%s:%s\\n\" right $$; exec /bin/sleep 20' || echo never-right\r").unwrap();
                read_until(tty, received, "\x1b[?2004lstage-right:");
                let line = read_until(tty, received, "\r\n");
                String::from_utf8_lossy(&line)
                    .trim()
                    .parse::<i32>()
                    .unwrap()
            };
            let pid = external(&mut tty, &mut received);
            job_group = group(&tty);
            assert_eq!(unsafe { libc::getpgid(pid) }, job_group);
            tty.write_all(b"\x03").unwrap();
            assert_editor(&mut tty, &mut received);
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);

            let pid = external(&mut tty, &mut received);
            job_group = group(&tty);
            tty.write_all(b"\x1a").unwrap();
            assert_editor(&mut tty, &mut received);
            tty.write_all(b"jobs\r").unwrap();
            read_until(&mut tty, &mut received, "Stopped");
            read_until(&mut tty, &mut received, "pipe-test> ");
            tty.write_all(b"fg\r").unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while group(&tty) != job_group {
                assert!(Instant::now() < deadline, "fg did not resume the pipeline");
                std::thread::sleep(Duration::from_millis(5));
            }
            tty.write_all(b"\x03").unwrap();
            assert_editor(&mut tty, &mut received);
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);

            tty.write_all(b"echo pipeline-recovered; exit 0\r").unwrap();
            let status = wait_for_pty_child(&mut child, &mut tty, &mut received);
            assert!(status.success(), "{status:?}");
        }));
        if let Err(error) = result {
            if job_group > 0 && job_group != shell_group {
                unsafe { libc::kill(-job_group, libc::SIGKILL) };
            }
            let _ = child.kill();
            let _ = child.wait();
            std::panic::resume_unwind(error);
        }
    }
}

#[test]
fn editor_draft_protocol_state_replace_and_meta_survive_push_line() {
    let dir = std::env::temp_dir().join(format!("rcrs-draft-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script_path = dir.join("setup.rc");
    std::fs::write(
        &script_path,
        concat!(
            "theme use rc\n",
            "prompt=('draft> ' '')\n",
            "fn dump_state {\n",
            "    s={editor state}\n",
            "    printf 'STATE:%s:%s:%s\\n' $s(revision) $s(stage_index) **{':count' $s(stages)}\n",
            "}\n",
            "fn try_replace {\n",
            "    s={editor state}\n",
            "    if (editor replace --if-revision 99999 'bad' >[2]/dev/null) {\n",
            "        echo BAD_ACCEPTED\n",
            "    } else {\n",
            "        echo STALE_REJECTED\n",
            "    }\n",
            "    editor replace --if-revision $s(revision) 'echo replaced-line\n' && echo REPLACE_OK\n",
            "}\n",
            "fn tag_meta {\n",
            "    editor meta set session {{provider: codex, id: 's-1'}}\n",
            "    echo META_SET\n",
            "}\n",
            "fn read_meta {\n",
            "    if (v={editor meta get session >[2]/dev/null}) {\n",
            "        printf 'META:%s:%s\\n' $v(provider) $v(id)\n",
            "    } else {\n",
            "        echo META_EMPTY\n",
            "    }\n",
            "}\n",
            "bind emacs 'ctrl-x s' dump_state\n",
            "bind emacs 'ctrl-x r' try_replace\n",
            "bind emacs 'ctrl-x t' tag_meta\n",
            "bind emacs 'ctrl-x g' read_meta\n",
            "echo SETUP_READY\n",
        ),
    )
    .unwrap();

    let (mut tty, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    let mut child = command.spawn().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        let cmd = format!(". '{}'\r", script_path.display());
        tty.write_all(cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "SETUP_READY\r\n");
        read_until(&mut tty, &mut received, "draft> ");

        // Type a 2-stage pipeline with a quoted pipe and nested lam{...} |> inside stage 1.
        tty.write_all(b"echo 'a | b' |> :map lam{ :get x $1 |> ':eq?' 1 }")
            .unwrap();
        // Inspect state via ctrl-x s -> 2 stages, stage_index 1.
        tty.write_all(b"\x18s").unwrap();
        let out = read_until(&mut tty, &mut received, "\x1b[?2004h");
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains(":1:2\r\n") || text.contains(":1:2\n"),
            "unexpected state output: {text:?}"
        );

        // Set structured draft metadata via ctrl-x t and verify with ctrl-x g.
        tty.write_all(b"\x18t").unwrap();
        read_until(&mut tty, &mut received, "META_SET");
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\x18g").unwrap();
        read_until(&mut tty, &mut received, "META:codex:s-1");
        read_until(&mut tty, &mut received, "\x1b[?2004h");

        // Stash draft via Alt-Q (push-line): fresh prompt must have isolated empty metadata.
        tty.write_all(b"\x1bq").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        tty.write_all(b"\x18g").unwrap();
        read_until(&mut tty, &mut received, "META_EMPTY");
        read_until(&mut tty, &mut received, "\x1b[?2004h");

        // Submit an unrelated command; next prompt restores stashed draft + its metadata.
        tty.write_all(b"echo unrelated-cmd\r").unwrap();
        read_until(&mut tty, &mut received, "unrelated-cmd");
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\x18g").unwrap();
        read_until(&mut tty, &mut received, "META:codex:s-1");
        read_until(&mut tty, &mut received, "\x1b[?2004h");

        // Replace with stale revision (fails) then matching revision with trailing newline
        // (succeeds WITHOUT auto-submitting!).
        tty.write_all(b"\x18r").unwrap();
        let out = read_until(&mut tty, &mut received, "\x1b[?2004h");
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("STALE_REJECTED"), "{text:?}");
        assert!(text.contains("REPLACE_OK"), "{text:?}");
        assert!(
            !text.contains("replaced-line\r\n"),
            "replace must never auto-submit: {text:?}"
        );

        // Undo (Ctrl-_) restores original draft in one step.
        tty.write_all(b"\x1f").unwrap();
        tty.write_all(b"\x18s").unwrap();
        let out = read_until(&mut tty, &mut received, "\x1b[?2004h");
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains(":1:2\r\n") || text.contains(":1:2\n"),
            "undo should restore 2-stage pipeline: {text:?}"
        );

        // Apply replace again and explicitly press Enter to execute.
        tty.write_all(b"\x18r").unwrap();
        read_until(&mut tty, &mut received, "REPLACE_OK");
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "replaced-line");
        read_until(&mut tty, &mut received, "draft> ");

        tty.write_all(b"exit 0\r").unwrap();
        let status = wait_for_pty_child(&mut child, &mut tty, &mut received);
        assert!(status.success(), "{status:?}");
    }));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn editor_watch_updates_multiline_prompt_isolates_cloexec_and_cleans_up_eof() {
    use std::os::unix::process::CommandExt;

    let dir = std::env::temp_dir().join(format!("rcrs-watch-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let eof_marker = dir.join("eof.log");
    let job_marker = dir.join("job.log");
    let script_path = dir.join("watch_setup.rc");
    std::fs::write(
        &script_path,
        format!(
            concat!(
                "theme use rc\n",
                "prompt=('ai:0> ' '.. ')\n",
                "fn on_watch {{\n",
                "    if (~ $2 'eof') {{\n",
                "        echo EOF:$1 >> '{eof}'\n",
                "        return 0\n",
                "    }}\n",
                "    line=`{{head -n 1 <[0=7]}}\n",
                "    prompt=('ai:'^$line^'> ' '.. ')\n",
                "    editor redraw\n",
                "}}\n",
                "fn on_job {{\n",
                "    echo JOB:$1 >> '{job}'\n",
                "}}\n",
                "editor watch add 7 on_watch\n",
                "editor watch job on_job\n",
                "echo WATCH_READY\n",
            ),
            eof = eof_marker.display(),
            job = job_marker.display(),
        ),
    )
    .unwrap();

    // Create a pipe; install read end on FD 7 in child (with FD_CLOEXEC cleared
    // before exec so child inherits FD 7, then `editor watch add 7` must set FD_CLOEXEC).
    let mut pipe_fds = [0 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(pipe_fds.as_mut_ptr()) }, 0);
    let read_raw = pipe_fds[0];
    // Ensure the child never inherits the parent's write end of the test pipe.
    let wflags = unsafe { libc::fcntl(pipe_fds[1], libc::F_GETFD) };
    assert!(wflags >= 0);
    assert_eq!(
        unsafe { libc::fcntl(pipe_fds[1], libc::F_SETFD, wflags | libc::FD_CLOEXEC) },
        0
    );
    let mut write_end = unsafe { File::from_raw_fd(pipe_fds[1]) };

    let (mut tty, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    unsafe {
        command.pre_exec(move || {
            if read_raw != 7 {
                if libc::dup2(read_raw, 7) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(read_raw);
            }
            let flags = libc::fcntl(7, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(7, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    unsafe { libc::close(read_raw) };

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        let cmd = format!(". '{}'\r", script_path.display());
        tty.write_all(cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "WATCH_READY\r\n");
        read_until(&mut tty, &mut received, "ai:0> ");

        // Verify FD_CLOEXEC: a spawned external command must NOT inherit FD 7.
        tty.write_all(
            b"/bin/sh -c 'if (exec <&7) 2>/dev/null; then echo LEAKED; else echo CLOEXEC_OK; fi'\r",
        )
        .unwrap();
        read_until(&mut tty, &mut received, "CLOEXEC_OK\r\n");
        read_until(&mut tty, &mut received, "ai:0> ");

        // Start a multiline draft (do not submit it).
        tty.write_all(b"fn demo {\r    echo keep-me").unwrap();
        read_until(&mut tty, &mut received, "echo keep-me");

        // Push an async event from outside while editing the multiline draft.
        write_end.write_all(b"3\n").unwrap();
        write_end.flush().unwrap();
        read_until(&mut tty, &mut received, "ai:3> ");

        // Close write end -> EOF must unregister FD 7 cleanly and fire callback once.
        drop(write_end);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !std::fs::read_to_string(&eof_marker).is_ok_and(|s| s.contains('\n'))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(eof_marker.exists(), "expected watch EOF callback to fire");
        std::thread::sleep(Duration::from_millis(120));
        let eof_log = std::fs::read_to_string(&eof_marker).unwrap();
        assert_eq!(
            eof_log.lines().count(),
            1,
            "EOF must fire exactly once (no spin): {eof_log:?}"
        );
        assert_eq!(eof_log.trim(), "EOF:7");

        // Finish and submit the multiline draft to verify buffer/cursor were never clobbered.
        tty.write_all(b"\r}\r").unwrap();
        read_until(&mut tty, &mut received, "ai:3> ");
        tty.write_all(b"demo\r").unwrap();
        read_until(&mut tty, &mut received, "keep-me\r\n");
        read_until(&mut tty, &mut received, "ai:3> ");

        // Confirm `editor watch list` is now empty.
        tty.write_all(b"w={editor watch list}; printf 'WATCHES=%s\\n' **{':count' $w}\r")
            .unwrap();
        read_until(&mut tty, &mut received, "WATCHES=0\r\n");
        read_until(&mut tty, &mut received, "ai:3> ");

        // Verify job-completion watch callback fires between keystrokes.
        tty.write_all(b"/bin/sleep 0.05 &\r").unwrap();
        read_until(&mut tty, &mut received, "ai:3> ");
        let deadline = Instant::now() + Duration::from_secs(3);
        while !std::fs::read_to_string(&job_marker).is_ok_and(|s| s.contains('\n'))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(job_marker.exists(), "expected job watch callback to fire");
        let job_log = std::fs::read_to_string(&job_marker).unwrap();
        assert!(job_log.contains("JOB:["), "unexpected job log: {job_log:?}");

        tty.write_all(b"exit 0\r").unwrap();
        let status = wait_for_pty_child(&mut child, &mut tty, &mut received);
        assert!(status.success(), "{status:?}");
    }));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn editor_inspect_through_cursor_captures_once_and_preserves_provenance() {
    let dir = std::env::temp_dir().join(format!("rcrs-inspect-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let count_file = dir.join("runs.log");
    let script_path = dir.join("inspect_setup.rc");
    std::fs::write(
        &script_path,
        format!(
            concat!(
                "theme use rc\n",
                "prompt=('insp> ' '')\n",
                "target_team=core\n",
                "fn gen_jobs {{\n",
                "    echo run >> '{runs}'\n",
                "    yield {{{{\n",
                "        {{{{name: alpha, team: core, status: error}}}},\n",
                "        {{{{name: beta, team: ops, status: ok}}}},\n",
                "        {{{{name: gamma, team: core, status: ok}}}}\n",
                "    }}}}\n",
                "}}\n",
                "fn check_insp {{\n",
                "    st={{editor state}}\n",
                "    if (obs={{editor inspection --draft >[2]/dev/null}}) {{\n",
                "        n={{:count $obs(value)}}\n",
                "        printf 'OBS:rev=%s:cur=%s:stage=%s:n=%s\\n' $obs(source_revision) $st(revision) $obs(stage_index) $n\n",
                "    }} else {{\n",
                "        echo OBS:NONE\n",
                "    }}\n",
                "}}\n",
                "bind emacs 'ctrl-x i' check_insp\n",
                "echo INSP_READY\n",
            ),
            runs = count_file.display(),
        ),
    )
    .unwrap();

    let (mut tty, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["--structured-data", "-p", "-i"])
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    let mut child = command.spawn().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        let cmd = format!(". '{}'\r", script_path.display());
        tty.write_all(cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "INSP_READY\r\n");
        read_until(&mut tty, &mut received, "insp> ");

        // Type a 3-stage pipeline whose trailing stage is incomplete; place cursor in stage 1.
        let stage01 = "gen_jobs |> :filter lam{ :get team $1 |> ':eq?' $target_team }";
        let tail = " |> :map lam{";
        tty.write_all(stage01.as_bytes()).unwrap();
        tty.write_all(tail.as_bytes()).unwrap();
        // Move cursor left past `tail` so cursor sits inside stage 1.
        for _ in 0..tail.len() {
            tty.write_all(b"\x02").unwrap();
        }
        // Trigger Alt-I (inspect-through-cursor).
        tty.write_all(b"\x1bi").unwrap();
        read_until(&mut tty, &mut received, "inspect stage 1");
        read_until(&mut tty, &mut received, "\x1b[?2004h");

        // Verify producer ran exactly once.
        let runs = std::fs::read_to_string(&count_file).unwrap();
        assert_eq!(runs.lines().count(), 1, "producer must run exactly once");

        // Bound command reads draft inspection: stage=1, n=2, rev == cur.
        tty.write_all(b"\x18i").unwrap();
        let out = read_until(&mut tty, &mut received, "\x1b[?2004h");
        let text = String::from_utf8_lossy(&out);
        let obs_line = text
            .lines()
            .find(|l| l.contains("OBS:rev="))
            .unwrap_or_else(|| panic!("missing OBS line in {text:?}"));
        assert!(obs_line.contains(":stage=1:n=2"), "{obs_line}");
        let rev_part = obs_line.split("OBS:rev=").nth(1).unwrap();
        let mut parts = rev_part.split(':');
        let obs_rev = parts.next().unwrap();
        let cur_rev = parts.next().unwrap().strip_prefix("cur=").unwrap();
        assert_eq!(obs_rev, cur_rev, "fresh inspection matches draft revision");

        // Edit the draft: revision advances while obs.source_revision stays pinned,
        // and producer is NOT re-run.
        tty.write_all(b" ").unwrap();
        tty.write_all(b"\x18i").unwrap();
        let out = read_until(&mut tty, &mut received, "\x1b[?2004h");
        let text = String::from_utf8_lossy(&out);
        let obs_line2 = text
            .lines()
            .find(|l| l.contains("OBS:rev="))
            .unwrap_or_else(|| panic!("missing OBS line after edit in {text:?}"));
        let rev_part2 = obs_line2.split("OBS:rev=").nth(1).unwrap();
        let mut parts2 = rev_part2.split(':');
        let obs_rev2 = parts2.next().unwrap();
        let cur_rev2 = parts2.next().unwrap().strip_prefix("cur=").unwrap();
        assert_eq!(obs_rev2, obs_rev, "source_revision must remain pinned");
        assert_ne!(cur_rev2, obs_rev2, "draft revision must advance after edit");
        assert_eq!(
            std::fs::read_to_string(&count_file)
                .unwrap()
                .lines()
                .count(),
            1,
            "producer must never re-run implicitly"
        );

        // Alt-Q stashes draft + its inspection; fresh prompt has empty --draft slot
        // while normal-prompt `editor inspection` falls back to last capture (Option A).
        tty.write_all(b"\x1bq").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        tty.write_all(b"\x18i").unwrap();
        read_until(&mut tty, &mut received, "OBS:NONE");
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"o={editor inspection}; printf 'PROMPT_OBS=%s\\n' **{':count' $o(value)}\r")
            .unwrap();
        read_until(&mut tty, &mut received, "PROMPT_OBS=2\r\n");
        read_until(&mut tty, &mut received, "\x1b[?2004h");

        // Stashed draft is restored with its draft-scoped inspection intact.
        tty.write_all(b"\x18i").unwrap();
        read_until(&mut tty, &mut received, ":stage=1:n=2");
        read_until(&mut tty, &mut received, "\x1b[?2004h");

        // Clear draft via Ctrl-C and verify byte pipe boundary rejection.
        tty.write_all(b"\x03").unwrap();
        read_until(&mut tty, &mut received, "insp> ");
        tty.write_all(b"echo hi | cat\x1bi").unwrap();
        read_until(&mut tty, &mut received, "finite native |> pipelines only");
        read_until(&mut tty, &mut received, "insp> ");
        tty.write_all(b"\x03").unwrap();
        read_until(&mut tty, &mut received, "insp> ");

        tty.write_all(b"exit 0\r").unwrap();
        let status = wait_for_pty_child(&mut child, &mut tty, &mut received);
        assert!(status.success(), "{status:?}");
    }));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn bundled_ai_default_loads_respects_clean_and_wires_panel_and_transport() {
    let dir = std::env::temp_dir().join(format!("rcrs-ai-p2-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ai_dir = dir.join("ai-store");
    let marker_file = dir.join("never-created.marker");
    let mock_responder = dir.join("mock_responder.py");
    let req_log = dir.join("requests.jsonl");
    std::fs::write(
        &mock_responder,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
prompt = sys.stdin.read()
sid = os.environ.get('RCRS_AI_SESSION_ID') or 'sess-turn-1'
with open({req_log:?}, 'a') as f:
    f.write(json.dumps({{'session_id': os.environ.get('RCRS_AI_SESSION_ID', ''), 'prompt': prompt}}) + '\n')
rev = 0
for line in prompt.splitlines():
    if line.startswith('revision: '):
        try:
            rev = int(line.split('revision: ', 1)[1].strip())
        except ValueError:
            pass
turn = {{
    'schema_version': 1,
    'comment': 'Proposed draft edit on ' + sid,
    'draft_edit': {{
        'base_revision': rev,
        'source': "echo 'a | b' > {marker}\n",
        'summary': 'Write marker only when user submits'
    }},
    'session': {{'provider': 'custom', 'id': sid}}
}}
print(json.dumps(turn))
"#,
            req_log = req_log.display().to_string(),
            marker = marker_file.display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_responder, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // 1. Verify `--clean` skips default-loading `namespace ai`.
    let clean_out = common::rcrs_command()
        .args(["--structured-data", "--clean", "-i"])
        .current_dir(&dir)
        .env("RCRS_AI_DIR", &ai_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"if (whatis ai:ask >/dev/null >[2]/dev/null) { echo LOADED } else { echo SKIPPED }\n")?;
            child.wait_with_output()
        })
        .unwrap();
    assert!(
        String::from_utf8_lossy(&clean_out.stdout).contains("SKIPPED"),
        "expected --clean to skip namespace ai, got stdout={:?} stderr={:?}",
        String::from_utf8_lossy(&clean_out.stdout),
        String::from_utf8_lossy(&clean_out.stderr)
    );

    // 2. Verify interactive PTY default-loads `namespace ai` from an unrelated cwd,
    //    `ai:panel` runs Turn 1 + Turn 2 --resume via `editor meta` and applies via
    //    `editor replace --if-revision` without executing, and `ai:transport-connect`
    //    receives an async ACP JSON-RPC permission event over `editor watch`.
    let mock_acp = dir.join("mock_acp.py");
    std::fs::write(
        &mock_acp,
        r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    if req.get('method') == 'session/ping':
        perm = {
            'jsonrpc': '2.0',
            'id': 'p99',
            'method': 'session/request_permission',
            'params': {'title': 'Drop legacy v1?', 'risk': 'high'}
        }
        sys.stdout.write(json.dumps(perm) + '\n')
        sys.stdout.flush()
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_acp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let (mut tty, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["--structured-data", "-i"])
        .current_dir(&dir)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("RCRS_AI_DIR", &ai_dir)
        .env("RCRS_AI_PROVIDER", "custom")
        .env("RCRS_AI_CUSTOM_CMD", mock_responder.as_os_str())
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    let mut child = command.spawn().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"theme use rc; prompt=('ai-p2> ' '')\r")
            .unwrap();
        read_until(&mut tty, &mut received, "ai-p2> ");

        // Confirm `ai:panel` and `ai:status` are default-loaded with zero manual sourcing.
        tty.write_all(b"printf 'STATUS=%s\\n' `{ai:status --short}\r")
            .unwrap();
        read_until(&mut tty, &mut received, "STATUS=custom\r\n");
        read_until(&mut tty, &mut received, "ai-p2> ");

        // Bind a panel helper that runs Turn 1 (--ask + --apply) and Turn 2 (--ask).
        tty.write_all(
            b"fn p1 { _t={ai:panel --ask 'draft turn 1' --apply} && echo P1_OK }; fn p2 { _t={ai:panel --ask 'draft turn 2'} && echo P2_OK }; bind emacs 'ctrl-x 1' p1; bind emacs 'ctrl-x 2' p2; echo BOUND\r",
        )
        .unwrap();
        read_until(&mut tty, &mut received, "BOUND\r\n");
        read_until(&mut tty, &mut received, "ai-p2> ");

        // Invoke Turn 1 on empty draft -> previews & applies via editor replace --if-revision
        // WITHOUT executing (marker file must NOT exist).
        tty.write_all(b"\x181").unwrap();
        read_until(&mut tty, &mut received, "P1_OK");
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        assert!(
            !marker_file.exists(),
            "ai:panel --apply must never execute the proposed command"
        );

        // Invoke Turn 2 on same draft -> must resume session from editor meta.
        tty.write_all(b"\x182").unwrap();
        read_until(&mut tty, &mut received, "P2_OK");
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        assert!(!marker_file.exists(), "Turn 2 must remain non-executing");

        let logged = std::fs::read_to_string(&req_log).unwrap();
        let lines: Vec<&str> = logged.lines().collect();
        assert_eq!(lines.len(), 2, "expected 2 panel turns: {logged}");
        assert!(
            lines[1].contains("sess-turn-1"),
            "Turn 2 must carry session handle from editor meta: {}",
            lines[1]
        );

        // Clear draft with Ctrl-C, connect stdio ACP transport over editor watch,
        // send a JSON-RPC request triggering a `session/request_permission` event,
        // and verify inbox badge updates asynchronously via editor watch.
        tty.write_all(b"\x03").unwrap();
        read_until(&mut tty, &mut received, "ai-p2> ");
        let connect_cmd = format!(
            "ai:transport-connect --cmd '{}' && ai:transport-send 'session/ping' {{{{ok: true}}}} && echo CONN_OK\r",
            mock_acp.display()
        );
        tty.write_all(connect_cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "CONN_OK\r\n");
        read_until(&mut tty, &mut received, "ai-p2> ");
        std::thread::sleep(Duration::from_millis(300));

        tty.write_all(
            b"b=`{ai:inbox-badge}; printf 'BADGE=%s\\n' $\"b; ai:transport-close; exit 0\r",
        )
        .unwrap();
        read_until(&mut tty, &mut received, "BADGE=ai: 1\r\n");
        let status = wait_for_pty_child(&mut child, &mut tty, &mut received);
        assert!(status.success(), "{status:?}");
    }));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn menu_pick_and_step_primitives_work_in_pty() {
    let dir = std::env::temp_dir().join(format!("rcrs-menu-p3-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out_pick = dir.join("pick.json");
    let out_key = dir.join("pick_key.json");
    let out_step = dir.join("step.json");
    let call_log = dir.join("call.log");

    let (mut tty, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["--structured-data", "--clean", "-i"])
        .current_dir(&dir)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    let mut child = command.spawn().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"theme use rc; prompt=('m3> ' '')\r")
            .unwrap();
        read_until(&mut tty, &mut received, "m3> ");

        // 1. Multi-select `menu pick` with Tab marks + lossless nested dict round-trip.
        let pick_cmd = format!(
            "items={{{{ {{{{id: 'a', label: 'Alpha', group: 'g1', extra: {{{{k: 1}}}}}}}}, {{{{id: 'b', label: 'Beta -odd''s file', group: 'g2', detail: 'Second detail'}}}}, {{{{id: 'c', label: 'Gamma', group: 'g1'}}}} }}}}; menu pick --title 'Pick Test' $items |> :to json > '{}' && echo PICK_OK\r",
            out_pick.display()
        );
        tty.write_all(pick_cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "Pick Test (3/3)");
        // Mark item 1 (Tab -> moves to 2), move to 3 (Down), mark item 3 (Tab), confirm (Enter).
        tty.write_all(b"\t\x1b[B\t\r").unwrap();
        read_until(&mut tty, &mut received, "PICK_OK\r\n");
        read_until(&mut tty, &mut received, "m3> ");

        let picked = std::fs::read_to_string(&out_pick).unwrap();
        assert!(picked.contains(r#""indices":[1,3]"#), "picked={picked}");
        assert!(
            picked.contains(r#""k":1"#),
            "lossless nested extra missing: {picked}"
        );
        assert!(picked.contains(r#""id":"c""#), "picked={picked}");

        // 2. Single-select filter + custom expected action key (`ctrl-o`).
        let key_cmd = format!(
            "menu pick --single --title 'Key Test' --keys ctrl-o $items |> :to json > '{}' && echo KEY_OK\r",
            out_key.display()
        );
        tty.write_all(key_cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "Key Test (3/3)");
        // Filter for "beta" then press Ctrl-O.
        tty.write_all(b"beta").unwrap();
        read_until(&mut tty, &mut received, "Key Test (1/3)");
        tty.write_all(b"\x0f").unwrap();
        read_until(&mut tty, &mut received, "KEY_OK\r\n");
        read_until(&mut tty, &mut received, "m3> ");

        let keyed = std::fs::read_to_string(&out_key).unwrap();
        assert!(keyed.contains(r#""key":"ctrl-o""#), "keyed={keyed}");
        assert!(keyed.contains(r#""indices":[2]"#), "keyed={keyed}");
        assert!(keyed.contains(r#""query":"beta""#), "keyed={keyed}");

        // 3. Escape cancels `menu pick` with nonzero status and short-circuits `|>`.
        tty.write_all(
            b"if (menu pick --title 'Cancel Test' $items) { echo BAD } else { echo CANCEL_OK }\r",
        )
        .unwrap();
        read_until(&mut tty, &mut received, "Cancel Test (3/3)");
        tty.write_all(b"\x1b").unwrap();
        read_until(&mut tty, &mut received, "CANCEL_OK\r\n");
        read_until(&mut tty, &mut received, "m3> ");

        // 4. `menu step` single-keystroke card stepper with inline note, detail toggle, and live callback.
        let step_cmd = format!(
            "fn on_open {{ _c=$1; _i=$2; printf '%s:%s\\n' **{{:get tag $_c}} **{{:to-string $_i}} >> '{}' }}; cards={{{{ {{{{header: '[1]', body: 'Card One?', detail: 'Extra detail one', tag: 'first'}}}}, {{{{header: '[2]', body: 'Card Two?', tag: 'second'}}}} }}}}; keys={{{{ a: {{{{label: 'Accept', kind: 'record'}}}}, b: {{{{label: 'Reject', kind: 'record'}}}}, c: {{{{label: 'Note', kind: 'note'}}}}, x: {{{{label: 'Open', kind: 'call', fn: 'on_open'}}}}, '?': {{{{label: 'Detail', kind: 'toggle-detail'}}}}, q: {{{{label: 'Quit', kind: 'quit'}}}} }}}}; menu step --title 'Step' --keys $keys $cards |> :to json > '{}' && echo STEP_OK\r",
            call_log.display(),
            out_step.display()
        );
        tty.write_all(step_cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "Step 1 of 2");
        // Toggle detail ('?'), open note ('c'), type note + Enter, call live callback ('x'), record 'b' (no Enter!).
        tty.write_all(b"?").unwrap();
        read_until(&mut tty, &mut received, "Extra detail one");
        tty.write_all(b"cneeds review\r").unwrap();
        read_until(&mut tty, &mut received, "Note: needs review");
        tty.write_all(b"x").unwrap();
        std::thread::sleep(Duration::from_millis(120));
        tty.write_all(b"b").unwrap();
        read_until(&mut tty, &mut received, "Step 2 of 2");
        // Single key 'a' completes card 2 immediately.
        tty.write_all(b"a").unwrap();
        read_until(&mut tty, &mut received, "STEP_OK\r\n");
        read_until(&mut tty, &mut received, "m3> ");

        let step_json = std::fs::read_to_string(&out_step).unwrap();
        assert!(
            step_json.contains(r#""completed":true"#),
            "step={step_json}"
        );
        assert!(step_json.contains(r#""key":"b""#), "step={step_json}");
        assert!(
            step_json.contains(r#""note":"needs review""#),
            "step={step_json}"
        );
        assert!(step_json.contains(r#""key":"a""#), "step={step_json}");
        assert_eq!(
            std::fs::read_to_string(&call_log).unwrap().trim(),
            "first:1"
        );

        tty.write_all(b"exit 0\r").unwrap();
        let status = wait_for_pty_child(&mut child, &mut tty, &mut received);
        assert!(status.success(), "{status:?}");
    }));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}

#[test]
fn ai_browse_and_decide_builtin_fallback_acceptance_experiment_1() {
    let dir = std::env::temp_dir().join(format!("rcrs-ai-p3-exp1-{}", std::process::id()));
    let work = dir.join("work");
    let mock_bin = dir.join("bin");
    let ai_dir = dir.join("ai-store");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&mock_bin).unwrap();

    let weird_name = "-odd's file *.txt";
    std::fs::write(work.join(weird_name), "line 1\nline 2\nline 3\n").unwrap();
    let editor_log = dir.join("editor.log");
    let yn_resolved = dir.join("yn_resolved.json");
    let browse_out = dir.join("browse_out.json");
    let forbidden_marker = dir.join("MUST_NOT_RUN");

    // Mock `code` editor to verify `o` / `ctrl-o` jump targets without launching an external GUI.
    let mock_code = mock_bin.join("code");
    std::fs::write(
        &mock_code,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\n",
            editor_log.display()
        ),
    )
    .unwrap();

    // Mock `mock-yn` external Yes/No orchestrator (4 cards across two agents, high-risk card with awkward path).
    let mock_yn = mock_bin.join("mock-yn");
    std::fs::write(
        &mock_yn,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
if sys.argv[1] == 'list':
    print(json.dumps({{
        'schema_version': 1,
        'title': 'Factory Decisions',
        'summary': '4 pending decisions',
        'kind': 'decisions',
        'cwd': {work:?},
        'source': 'mock-yn',
        'items': [
            {{'id': 'c1', 'label': 'Card 1', 'action': {{'op': 'command', 'argv': ['touch', {marker:?}]}}, 'decision': {{'prompt': 'Approve 1?', 'risk': 'low', 'agent': 'codex', 'task': 't-1'}}}},
            {{'id': 'c2', 'label': 'Card 2', 'decision': {{'prompt': 'Approve 2?', 'risk': 'medium', 'agent': 'claude', 'task': 't-2'}}}},
            {{'id': 'c3', 'label': 'Card 3', 'decision': {{'prompt': 'Defer 3?', 'risk': 'low', 'agent': 'codex', 'task': 't-3'}}}},
            {{'id': 'c4', 'label': 'Card 4', 'path': {weird:?}, 'line': 2, 'detail': 'High risk detail', 'decision': {{'prompt': 'Approve 4?', 'risk': 'high', 'agent': 'claude', 'task': 't-4'}}}}
        ]
    }}))
elif sys.argv[1] == 'resolve':
    with open({yn_out:?}, 'w') as f:
        f.write(sys.stdin.read())
"#,
            work = work.display().to_string(),
            marker = forbidden_marker.display().to_string(),
            weird = weird_name,
            yn_out = yn_resolved.display().to_string(),
        ),
    )
    .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_code, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&mock_yn, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Intentionally exclude `fzf` from PATH so automatic built-in MenuHost fallback triggers!
    let minimal_path = format!("{}:/usr/bin:/bin", mock_bin.display());

    let (mut tty, slave) = editor_pty();
    let mut command = common::rcrs_command();
    command
        .args(["--structured-data", "-i"])
        .current_dir(&work)
        .env("PATH", &minimal_path)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("RCRS_AI_DIR", &ai_dir)
        .env("RCRS_AI_EDITOR", mock_code.as_os_str())
        .env("NO_COLOR", "1")
        .env("RCRS_TERMINAL_INTEGRATION", "0")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    let mut child = command.spawn().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut received = Vec::new();
        read_until(&mut tty, &mut received, "\x1b[?2004h");
        tty.write_all(b"theme use rc; prompt=('exp1> ' '')\r")
            .unwrap();
        read_until(&mut tty, &mut received, "exp1> ");

        // 1. Automatic built-in `menu pick` fallback in `ai:browse` (no fzf in PATH):
        //    ctrl-o jumps to awkward filename, then Enter selects it losslessly.
        let browse_cmd = format!(
            "b={{{{schema_version: 1, title: 'Review Files', summary: 'Two files', kind: 'files', cwd: '{}', items: {{{{ {{{{id: 'f1', label: 'first', path: 'first.txt'}}}}, {{{{id: 'f2', label: 'weird', path: '-odd''s file *.txt', line: 2, extra: {{{{nested: 'ok'}}}}}}}} }}}} }}}}; ai:browse $b |> :to json > '{}' && echo BROWSE_OK\r",
            work.display(),
            browse_out.display()
        );
        tty.write_all(browse_cmd.as_bytes()).unwrap();
        read_until(&mut tty, &mut received, "Review Files (2/2)");
        // Move to item 2, press Ctrl-O (invokes ai:jump -> mock code), wait for redraw, Enter to accept.
        tty.write_all(b"\x1b[B\x0f").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        tty.write_all(b"\r").unwrap();
        read_until(&mut tty, &mut received, "BROWSE_OK\r\n");
        read_until(&mut tty, &mut received, "exp1> ");

        let b_json = std::fs::read_to_string(&browse_out).unwrap();
        assert!(b_json.contains(r#""id":"f2""#), "browse={b_json}");
        assert!(
            b_json.contains(r#""nested":"ok""#),
            "lossless extra field lost: {b_json}"
        );
        let ed_after_browse = std::fs::read_to_string(&editor_log).unwrap();
        assert!(
            ed_after_browse.contains(&format!("{}/{}:2", work.display(), weird_name)),
            "ctrl-o jump did not pass exact path:line: {ed_after_browse}"
        );

        // 2. Acceptance Experiment #1 pipeline through real `|` + `|>` using `/dev/tty` `menu step`!
        //    Approve c1 (y), reject c2 with note (c + "needs tests\r" + n), defer c3 (d),
        //    expand & jump c4 (? + o) then approve (y).
        tty.write_all(
            b"mock-yn list --json | :read json - |> ai:decide |> :to json | mock-yn resolve && echo EXP1_OK\r",
        )
        .unwrap();
        read_until(&mut tty, &mut received, "Decision 1 of 4");
        tty.write_all(b"y").unwrap();
        read_until(&mut tty, &mut received, "Decision 2 of 4");
        tty.write_all(b"cneeds tests\r").unwrap();
        read_until(&mut tty, &mut received, "Note: needs tests");
        tty.write_all(b"n").unwrap();
        read_until(&mut tty, &mut received, "Decision 3 of 4");
        tty.write_all(b"d").unwrap();
        read_until(&mut tty, &mut received, "Decision 4 of 4");
        tty.write_all(b"?").unwrap();
        read_until(&mut tty, &mut received, "High risk detail");
        tty.write_all(b"o").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        tty.write_all(b"y").unwrap();
        read_until(&mut tty, &mut received, "EXP1_OK\r\n");
        read_until(&mut tty, &mut received, "exp1> ");

        assert!(
            !forbidden_marker.exists(),
            "approving a decision card MUST NOT execute its passive action"
        );
        let resolved = std::fs::read_to_string(&yn_resolved).unwrap();
        assert!(
            resolved.contains(r#""id":"c1","verdict":"yes""#),
            "{resolved}"
        );
        assert!(
            resolved.contains(r#""id":"c2","verdict":"no","note":"needs tests""#),
            "{resolved}"
        );
        assert!(
            resolved.contains(r#""id":"c3","verdict":"defer""#),
            "{resolved}"
        );
        assert!(
            resolved.contains(r#""id":"c4","verdict":"yes""#),
            "{resolved}"
        );
        let ed_contents = std::fs::read_to_string(&editor_log).unwrap();
        let ed_lines: Vec<&str> = ed_contents
            .lines()
            .filter(|line| line.contains(weird_name))
            .collect();
        assert_eq!(ed_lines.len(), 2, "expected 2 jump calls: {ed_lines:?}");

        tty.write_all(b"exit 0\r").unwrap();
        let status = wait_for_pty_child(&mut child, &mut tty, &mut received);
        assert!(status.success(), "{status:?}");
    }));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(error);
    }
}
