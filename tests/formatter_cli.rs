use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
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
fn formatting_leaves_startup_and_script_sentinels_untouched() {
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
        (&["--format", "--write", "script"], 0),
    ] {
        workspace.run(opts, b"", status);
    }
    for sentinel in ["startup-ran", "script-ran", "redirect-ran"] {
        assert!(!workspace.0.join(sentinel).exists(), "{sentinel}");
    }
}

#[test]
fn write_preserves_modes_and_skips_already_formatted_files() {
    let workspace = Workspace::new();
    workspace.file("clean", b"echo clean\n");
    workspace.file("-dirty", b"echo   dirty");
    let clean = workspace.0.join("clean");
    let dirty = workspace.0.join("-dirty");
    fs::set_permissions(&dirty, fs::Permissions::from_mode(0o751)).unwrap();
    let clean_file = fs::File::open(&clean).unwrap();
    clean_file
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    let before = clean_file.metadata().unwrap().modified().unwrap();

    let output = workspace.run(
        &["--format", "--write", "--", "clean", "-dirty", "-dirty"],
        b"",
        0,
    );
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read(dirty.clone()).unwrap(), b"echo dirty\n");
    assert_eq!(
        dirty.metadata().unwrap().permissions().mode() & 0o7777,
        0o751
    );
    assert_eq!(clean.metadata().unwrap().modified().unwrap(), before);
    assert_eq!(fs::read_dir(&workspace.0).unwrap().count(), 2);
}

#[test]
fn write_rejects_links_and_invalid_source_but_continues_the_batch() {
    let workspace = Workspace::new();
    let clean = b"echo clean\n";
    workspace.file("single", clean);
    workspace.file("shared", clean);
    workspace.file("bad", b"fn broken {\n");
    workspace.file("dirty", b"echo   dirty\n");
    symlink("single", workspace.0.join("sym")).unwrap();
    fs::hard_link(workspace.0.join("shared"), workspace.0.join("hard")).unwrap();

    let output = workspace.run(
        &["--format", "--write", "sym", "hard", "bad", ".", "dirty"],
        b"",
        2,
    );
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    for path in ["sym:", "hard:", "bad:", ".:"] {
        assert!(stderr.contains(path), "{stderr}");
    }
    assert_eq!(
        fs::read(workspace.0.join("dirty")).unwrap(),
        b"echo dirty\n"
    );
    assert_eq!(fs::read(workspace.0.join("bad")).unwrap(), b"fn broken {\n");
    assert!(
        workspace
            .0
            .join("sym")
            .symlink_metadata()
            .unwrap()
            .is_symlink()
    );
    assert_eq!(fs::read(workspace.0.join("shared")).unwrap(), clean);
    for mode in ["--check", "--diff"] {
        workspace.run(&["--format", mode, "sym", "hard"], b"", 0);
    }
    assert_eq!(workspace.run(&["--format", "sym"], b"", 0).stdout, clean);
}

#[test]
fn write_rejects_stdin_before_touching_any_operands() {
    let workspace = Workspace::new();
    workspace.file("dirty", b"echo   dirty\n");
    for paths in [&["-"][..], &["dirty", "-"][..]] {
        let mut args = vec!["--format", "--write"];
        args.extend_from_slice(paths);
        let output = workspace.run(&args, b"", 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains("stdin"));
        assert_eq!(
            fs::read(workspace.0.join("dirty")).unwrap(),
            b"echo   dirty\n"
        );
    }
}
