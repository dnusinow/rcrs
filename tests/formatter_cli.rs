use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rcrs-formatter-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn file(&self, path: &str, bytes: &[u8]) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn run(&self, args: &[&str], stdin: &[u8], status: i32) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(args)
            .current_dir(&self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env_remove("RCRS_COMPAT")
            .env_remove("RCRS_DIALECT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(status), "{args:?}: {output:?}");
        if status < 2 {
            assert!(output.stderr.is_empty(), "{output:?}");
        }
        output
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn print_preserves_bytes_and_accepts_explicit_paths_and_stdin() {
    let workspace = Workspace::new();
    let source = b"echo    '\xff'\n";
    let expected = b"echo '\xff'\n";
    workspace.file("rcrc", source);
    workspace.file("-script", source);

    assert_eq!(
        workspace.run(&["--format", "rcrc"], b"", 0).stdout,
        expected
    );
    assert_eq!(
        workspace.run(&["--format", "-",], source, 0).stdout,
        expected
    );
    assert_eq!(
        workspace.run(&["--format", "--", "-script"], b"", 0).stdout,
        expected
    );
    assert_eq!(
        workspace
            .run(
                &["--rc-compat", "--dialect", "rakitzis", "--format", "rcrc"],
                b"",
                0
            )
            .stdout,
        expected
    );
}

#[test]
fn check_continues_after_parse_and_read_errors() {
    let workspace = Workspace::new();
    workspace.file("clean", b"echo clean\n");
    workspace.file("dirty", b"echo   dirty\n");
    workspace.file("bad", b"fn broken {\n");
    assert!(
        workspace
            .run(&["--format", "--check", "clean"], b"", 0)
            .stdout
            .is_empty()
    );
    assert_eq!(
        workspace
            .run(&["--format", "--check", "clean", "dirty"], b"", 1)
            .stdout,
        b"dirty\n"
    );
    assert_eq!(
        workspace
            .run(&["--format", "--check", "-"], b"echo dirty", 1)
            .stdout,
        b"-\n"
    );
    let output = workspace.run(
        &[
            "--format", "--check", "bad", ".", "missing", "clean", "dirty",
        ],
        b"",
        2,
    );
    assert_eq!(output.stdout, b"dirty\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("bad:"), "{stderr}");
    assert!(stderr.contains(".:"), "{stderr}");
    assert!(stderr.contains("missing:"), "{stderr}");
}

#[test]
fn diff_reports_unterminated_and_non_utf8_lines() {
    let workspace = Workspace::new();
    workspace.file("script", b"echo '\xff'");
    let output = workspace.run(&["--format", "--diff", "script"], b"", 1);
    assert_eq!(
        output.stdout,
        b"--- script\n+++ script\n@@ -1 +1 @@\n-echo '\xff'\n\\ No newline at end of file\n+echo '\xff'\n"
    );
    assert!(
        workspace
            .run(&["--format", "--diff", "-"], b"echo clean\n", 0)
            .stdout
            .is_empty()
    );
}

#[test]
fn diff_quotes_whitespace_and_control_bytes_in_path_headers() {
    let workspace = Workspace::new();
    let path = "a file\n+++ pretend\r\t\"\\λ";
    workspace.file(path, b"echo   dirty\n");
    let output = workspace.run(&["--format", "--diff", path], b"", 1);
    assert_eq!(
        output.stdout,
        concat!(
            "--- \"a file\\n+++ pretend\\r\\t\\\"\\\\\\316\\273\"\n",
            "+++ \"a file\\n+++ pretend\\r\\t\\\"\\\\\\316\\273\"\n",
            "@@ -1 +1 @@\n-echo   dirty\n+echo dirty\n",
        )
        .as_bytes()
    );
}

#[test]
fn reports_usage_errors_and_preserves_legacy_entry_points() {
    let workspace = Workspace::new();
    workspace.file("fmt", b"echo   executed\n");
    assert_eq!(workspace.run(&["fmt"], b"", 0).stdout, b"executed\n");
    assert!(workspace.run(&["--check", "fmt"], b"", 0).stdout.is_empty());
    for args in [
        &["--format"][..],
        &["--format", "a", "b"],
        &["--format", "--diff", "--check", "fmt"],
        &["--format", "--check", "-", "fmt"],
        &["--format", "--diff", "-", "-"],
        &["--format", "--unknown"],
    ] {
        let output = workspace.run(args, b"", 2);
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(!output.stderr.is_empty(), "{output:?}");
    }
}

#[test]
fn inspection_leaves_startup_and_script_sentinels_untouched() {
    let workspace = Workspace::new();
    workspace.file("config/rcrs/rc", b"echo startup >startup-ran\n");
    workspace.file(
        "script",
        b"echo   `{echo script >script-ran} >redirect-ran\n",
    );
    for (opts, status) in [
        (&["--format", "script"][..], 0),
        (&["--format", "--check", "script"], 1),
        (&["--format", "--diff", "script"], 1),
    ] {
        workspace.run(opts, b"", status);
    }
    for sentinel in ["startup-ran", "script-ran", "redirect-ran"] {
        assert!(!workspace.0.join(sentinel).exists(), "{sentinel}");
    }
}
