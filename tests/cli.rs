mod common;

use std::process::Command;

#[test]
fn reports_its_version() {
    let output = common::rcrs_command().arg("--version").output().unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        concat!("rcrs ", env!("CARGO_PKG_VERSION"), "\n")
    );
}

#[test]
fn initializes_an_rc_file_and_preserves_user_edits() {
    let root = std::env::temp_dir().join(format!("rcrs-init-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let result = std::panic::catch_unwind(|| {
        let config_root = root.join("custom config");
        let rc = config_root.join("rcrs/rc");
        let init = || {
            common::rcrs_command()
                .arg("--init")
                .env("XDG_CONFIG_HOME", &config_root)
                .env("HOME", &root)
                .output()
                .unwrap()
        };
        let output = init();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(rc.to_str().unwrap()));
        let starter = std::fs::read_to_string(&rc).unwrap();
        assert_eq!(starter, include_str!("../examples/rcrc"));
        assert!(
            starter
                .lines()
                .all(|line| line.is_empty() || line.starts_with('#'))
        );
        let check = common::rcrs_command()
            .arg("--check")
            .arg(&rc)
            .output()
            .unwrap();
        assert!(check.status.success(), "{check:?}");

        std::fs::write(&rc, b"fn hello { echo hello }\n").unwrap();
        let output = init();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(std::fs::read(&rc).unwrap(), b"fn hello { echo hello }\n");
        assert!(!root.join(".config").exists());
    });
    std::fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn migrate_profile_writes_a_passive_copy_and_preserves_original_bytes() {
    let root = std::env::temp_dir().join(format!("rcrs-migrate-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let original = root.join("rc");
    let before = b"# keep invalid UTF-8: \xff\r\nv={{x old}}\r\necho executed >marker\r\n";
    let after = b"\r\nfn old { echo {{x old}} |> get x }\r\necho finish # keep\xff\r\n";
    let legacy = b"config preferences {{ version 1 unknown ({{}} () '`{touch marker}') }}";
    let bytes = [before.as_slice(), legacy, after].concat();
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(&original, &bytes).unwrap();
    std::fs::set_permissions(&original, std::fs::Permissions::from_mode(0o640)).unwrap();
    for dialect in ["plan9port", "rakitzis"] {
        let run = |path: &std::path::Path| {
            common::rcrs_command()
                .current_dir(&root)
                .args(["--dialect", dialect, "--migrate-profile"])
                .arg(path)
                .output()
                .unwrap()
        };
        let migrated = run(&original);
        assert!(migrated.status.success(), "{dialect}: {migrated:?}");
        assert!(migrated.stderr.is_empty(), "{migrated:?}");
        assert_eq!(migrated.stdout, [before.as_slice(), b"config preferences {{ version: 2, unknown: {{{{:}}, {{}}, '`{touch marker}',}}, }}", after].concat());
        assert_eq!(std::fs::read(&original).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(&original).unwrap().permissions().mode() & 0o777,
            0o640,
        );
        assert!(!root.join("marker").exists());
        let copy = root.join("copy");
        std::fs::write(&copy, &migrated.stdout).unwrap();
        let repeated = run(&copy);
        assert!(repeated.status.success(), "{repeated:?}");
        assert_eq!(repeated.stdout, migrated.stdout);
        let check = common::rcrs_command()
            .current_dir(&root)
            .args(["--dialect", dialect, "--structured-data", "--check"])
            .arg(&copy)
            .output()
            .unwrap();
        assert!(
            !check.status.success(),
            "obsolete executable syntax must not become runnable: {check:?}"
        );
        assert!(!root.join("marker").exists());
        let invalid = root.join("invalid");
        for declaration in [
            b"config preferences {{ version: 2, value: `{touch marker} }}".as_slice(),
            b"config preferences {{ version 1 value `{touch marker} }}",
            b"config preferences {{ version: 2 unknown true }}",
            b"config preferences {{'x': version, 1 : val, version: 2}}",
            b"config preferences {{ version 8 }}",
            b"config preferences {{ name: Alice }}",
            b"if (true)\nconfig preferences {{ version 1 unknown yes }}",
            b"config preferences {{ version 1 unknown yes }} && echo unexpected",
            b"config preferences {{ version 1 }}\nconfig preferences {{ version 1 }}",
        ] {
            std::fs::write(&invalid, [before.as_slice(), declaration, after].concat()).unwrap();
            let failed = run(&invalid);
            assert!(!failed.status.success(), "{failed:?}");
            assert!(failed.stdout.is_empty(), "{failed:?}");
            assert!(!failed.stderr.is_empty(), "{failed:?}");
            assert!(!root.join("marker").exists());
        }
    }
}

#[test]
fn clean_invocation_ignores_environment_functions_in_both_dialects() {
    for (dialect, function) in [("plan9port", "fn#sigexit"), ("rakitzis", "fn_sigexit")] {
        let run = |clean: bool| {
            let mut command = common::rcrs_command();
            command
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env(function, "{ echo EXIT-HOOK }");
            command.args(["--dialect", dialect, "--structured-data"]);
            if clean {
                command.arg("--clean");
            }
            command.args(["-p", "-c", "echo body"]).output().unwrap()
        };
        let inherited = run(false);
        assert!(inherited.status.success(), "{inherited:?}");
        assert_eq!(inherited.stdout, b"body\nEXIT-HOOK\n");
        let clean = run(true);
        assert!(clean.status.success(), "{clean:?}");
        assert_eq!(clean.stdout, b"body\n");
    }
}

#[test]
fn relative_xdg_configuration_uses_the_absolute_home_fallback() {
    let root = std::env::temp_dir().join(format!("rcrs-relative-config-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    let output = common::rcrs_command()
        .current_dir(&root)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", "relative-config")
        .arg("--init")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(home.join(".config/rcrs/rc").is_file());
    assert!(!root.join("relative-config").exists());
}

#[test]
fn shell_owned_lookup_and_redirection_diagnostics_escape_control_bytes() {
    let output = common::rcrs_command()
        .args([
            "--clean",
            "-c",
            "'/nonexistent-rcrs-diagnostic-\x1b'; echo hello >'/nonexistent-rcrs-dir/\x1b'",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(!output.stderr.contains(&27));
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(
        diagnostic.contains("nonexistent-rcrs-diagnostic-\\x1b"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("nonexistent-rcrs-dir/\\x1b"),
        "{diagnostic}"
    );
}

#[test]
fn checks_source_without_running_it() {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = common::rcrs_command()
        .args(["--check", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"echo must-not-run\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    let mut invalid = common::rcrs_command()
        .args(["--check", "-"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    invalid
        .stdin
        .take()
        .unwrap()
        .write_all(b"echo 'unterminated")
        .unwrap();
    let result = invalid.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(!result.stderr.is_empty());
}

#[test]
fn strict_syntax_checks_limit_deep_nesting() {
    let source = format!("{} echo okay {}", "{ ".repeat(160), " }".repeat(160));
    let output = common::rcrs_command()
        .args(["--clean", "-n", "-c", &source])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("nesting limit"),
        "{output:?}"
    );
}

#[test]
fn runs_command_strings_with_positional_arguments() {
    let output = common::rcrs_command()
        .args(["-c", "echo $1", "two words"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"two words\n");
}

#[test]
fn rejects_invalid_dialect() {
    let output = common::rcrs_command()
        .args(["--dialect=unknown", "-c", "echo hello"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("dialect"));
}

#[test]
fn preview_retains_fast_callback_when_another_times_out() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = common::rcrs_command()
        .args(["--dialect=plan9port", "-i"])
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
            b"fn slow { /bin/sleep 2; echo slow }; fn fast { echo fast }; theme define demo (-- segment primary function name slow -- segment primary function name fast); theme preview demo\n",
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("primary: fast\n"));
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("\"slow\": prompt function timed out"));
    assert!(!diagnostics.contains("\"fast\""));
}

#[test]
fn interactive_shell_exports_its_executable_as_shell() {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::process::Stdio;

    let executable = env!("CARGO_BIN_EXE_rcrs");
    let mut child = common::rcrs_command()
        .args(["-p", "-i"])
        .env("SHELL", "/bin/zsh")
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
            b"echo $SHELL\n/usr/bin/printenv SHELL\nSHELL=/bin/sh\n/usr/bin/printenv SHELL\n",
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let values: Vec<_> = output
        .stdout
        .strip_suffix(b"\n")
        .unwrap()
        .split(|&byte| byte == b'\n')
        .collect();
    let path = std::fs::canonicalize(executable).unwrap();
    assert_eq!(
        values,
        [
            path.as_os_str().as_bytes(),
            path.as_os_str().as_bytes(),
            b"/bin/sh"
        ]
    );

    let script = Command::new(executable)
        .args(["-c", "/usr/bin/printenv SHELL"])
        .env("SHELL", "/bin/zsh")
        .output()
        .unwrap();
    assert!(script.status.success(), "{script:?}");
    assert_eq!(script.stdout, b"/bin/zsh\n");
}

#[test]
fn interactive_prompt_displays_only_final_successful_structured_results() {
    use std::io::Write;
    use std::process::Stdio;
    for dialect in ["plan9port", "rakitzis"] {
        let mut child = common::rcrs_command()
            .args(["--dialect", dialect, "--structured-data", "-p", "-i"])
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
                b":parse json true; :parse json false\n:parse json null\n:parse json bad\nprintf ok\n",
            )
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"ok");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("false\n") && stderr.contains("null\n"),
            "{stderr}"
        );
        assert!(!stderr.contains("true\n"), "{stderr}");
        assert_eq!(stderr.matches("json:").count(), 1, "{stderr}");
    }
}

#[test]
fn native_child_record_is_mode_checked_passively_and_ignored_in_classic() {
    use serde_json::json;

    for (dialect, other) in [("plan9port", "rakitzis"), ("rakitzis", "plan9port")] {
        let bytes = |value: &str| value.as_bytes().to_vec();
        let payload = |version, mode, tag, source: &str, value| {
            json!({
            "version": version, "mode": mode, "dialect": tag,
            "state": {
                "namespaces": [], "function_imports": [], "variable_imports": [],
                "functions": [{"name": bytes("sigexit"), "namespace": [], "body": {"source": bytes(source)}}],
                "exports": [{"name": bytes("cfg"), "value": value}]
            }
        }).to_string()
        };
        let run = |transport: &str, mode: &str, clean: bool| {
            let mut command = common::rcrs_command();
            command
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("rcrs#child", transport)
                .args(["--dialect", dialect, mode]);
            if clean {
                command.arg("--clean");
            }
            command
                .args(["-c", "printf '%s\\n' body $#cfg"])
                .output()
                .unwrap()
        };
        let valid = payload(
            1,
            "native",
            dialect,
            "{ printf '%s\\n' hook }",
            "{{port: 3}}",
        );
        let compact_valid = json!({
            "version": 1, "mode": "native", "dialect": dialect,
            "state": {
                "namespaces": [], "function_imports": [], "variable_imports": [],
                "functions": [{"name": "sigexit", "namespace": "", "body": {"source": "{ printf '%s\\n' hook }"}}],
                "exports": [{"name": "cfg", "value": "{{port: 3}}"}]
            }
        })
        .to_string();
        for record in [&valid, &compact_valid] {
            let normal = run(record, "--structured-data", false);
            assert!(normal.status.success(), "{normal:?}");
            assert_eq!(normal.stdout, b"body\n1\nhook\n");
            assert!(normal.stderr.is_empty(), "{normal:?}");
            for (output, expected) in [
                (run(record, "--structured-data", true), b"body\n1\n"),
                (run(record, "--rc-compat", false), b"body\n0\n"),
            ] {
                assert!(output.status.success(), "{output:?}");
                assert_eq!(&output.stdout, expected);
                assert!(output.stderr.is_empty(), "{output:?}");
            }
        }
        for record in [
            payload(2, "native", dialect, "{ true }", "{{port: 3}}"),
            payload(1, "classic", dialect, "{ true }", "{{port: 3}}"),
            payload(1, "native", other, "{ true }", "{{port: 3}}"),
            payload(
                1,
                "native",
                dialect,
                "{ true }; printf unexpected",
                "{{port: 3}}",
            ),
            payload(
                1,
                "native",
                dialect,
                "{ true }",
                "{{port: `{printf unexpected}}}",
            ),
            "{broken".into(),
        ] {
            let rejected = run(&record, "--structured-data", false);
            assert!(!rejected.status.success(), "{rejected:?}");
            assert!(rejected.stdout.is_empty(), "{rejected:?}");
            assert!(
                String::from_utf8_lossy(&rejected.stderr).contains("native child environment"),
                "{rejected:?}"
            );
        }
        let invalid_body = payload(1, "native", dialect, "{", "{{port: 3}}");
        let mut invalid_fields: serde_json::Value = serde_json::from_str(&valid).unwrap();
        invalid_fields["state"]["functions"] = json!({"unexpected": "callable shape"});
        invalid_fields["state"]["function_imports"] = json!([false]);
        let invalid_fields = invalid_fields.to_string();
        assert!(
            !run(&invalid_fields, "--structured-data", false)
                .status
                .success()
        );
        for record in [invalid_body, invalid_fields] {
            let clean = run(&record, "--structured-data", true);
            assert!(clean.status.success(), "{clean:?}");
            assert_eq!(clean.stdout, b"body\n1\n");
            assert!(clean.stderr.is_empty(), "{clean:?}");
        }
    }
}

#[test]
fn classic_environment_keeps_transport_like_word_keys() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = common::rcrs_command()
            .env_clear()
            .env("rcrs#child", "root")
            .env("rcrs#child.0", "chunk")
            .env("rcrs#child#rcrs#child", "escape")
            .args([
                "--dialect", dialect, "--rc-compat", "-c",
                "$0 -c 'printf ''%s\n'' $''rcrs#child'' $''rcrs#child.0'' $''rcrs#child#rcrs#child'''",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"root\nchunk\nescape\n", "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}
