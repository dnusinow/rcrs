use rcrs::completion::{Candidate, Environment, Position, Registry, context, quote};
use std::ffi::OsString;

#[test]
fn finds_pipeline_redirect_and_variable_contexts() {
    let env = Environment::default();
    let source = "echo first | git chxyz >out";
    let ctx = context(source, 19, env.dialect).unwrap();
    assert_eq!(ctx.position, Position::Argument);
    assert_eq!(ctx.command.as_deref(), Some("git"));
    assert_eq!(ctx.prefix, "ch");
    assert_eq!(&source[ctx.replace], "chxyz");
    assert_eq!(
        context("git >o", 6, env.dialect).unwrap().position,
        Position::Redirect
    );
    assert_eq!(
        context("echo $H", 7, env.dialect).unwrap().position,
        Position::Variable
    );
}

#[test]
fn completes_after_data_pipes_and_escaped_variable_prefixes() {
    let env = Environment {
        variables: vec!["files".into(), "_hidden".into()],
        ..Default::default()
    };
    let ctx = context("parse json 1 |> em", 18, env.dialect).unwrap();
    assert_eq!(ctx.position, Position::Command);
    assert_eq!(ctx.prefix, "em");

    let registry = Registry::default();
    for (line, completed) in [
        ("echo $_fi", "echo $_files "),
        ("echo $__hi", "echo $'_hidden' "),
        ("echo $___hi", "echo $_'_hidden' "),
    ] {
        let result = registry.complete(line, line.len(), &env).unwrap();
        let mut source = line.to_owned();
        source.replace_range(result.replace, &result.choices[0].value);
        assert_eq!(source, completed);
    }
}

#[test]
fn quotes_literal_rc_words_and_completes_open_quote() {
    let env = Environment::default();
    assert_eq!(quote("safe-A.txt"), "safe-A.txt");
    assert_eq!(quote("can't *\n"), "'can''t *\n'");
    let ctx = context("echo 'can''t", 12, env.dialect).unwrap();
    assert_eq!(ctx.prefix, "can't");
    assert_eq!(ctx.replace, 5..12);
}

#[test]
fn static_command_and_dynamic_variable_fallback() {
    let env = Environment {
        variables: vec![OsString::from("HOME"), OsString::from("HOST")],
        ..Default::default()
    };
    let registry = Registry::default();
    let choices = registry.complete("git che", 7, &env).unwrap().choices;
    assert!(
        choices
            .iter()
            .any(|candidate| candidate.value == "checkout ")
    );
    let choices = registry.complete("echo $H", 7, &env).unwrap().choices;
    assert_eq!(
        choices
            .iter()
            .map(|candidate| candidate.display.as_str())
            .collect::<Vec<_>>(),
        ["HOME", "HOST"]
    );
}

#[test]
fn bounded_argument_choices_use_shared_matching_without_unrelated_fallback() {
    let env = Environment::default();
    let mut registry = Registry::default();
    registry.register(["config", "set"], vec![Candidate::word("appearance.theme")]);
    let themes = [Candidate::word("workbench"), Candidate::word("starship")];
    let complete = |registry: &Registry, line: &str, choices: &[Candidate]| {
        registry.complete_categorized_with_argument_choices(
            line,
            line.len(),
            &env,
            true,
            Some(choices),
        )
    };
    let result = complete(&registry, "config set appearance.theme st", &themes).unwrap();
    assert_eq!(result.context, "completion.argument");
    assert_eq!(result.completion.choices[0].value, "starship ");
    assert!(complete(&registry, "config set appearance.theme appearance", &themes).is_none());
    assert!(complete(&registry, "config set editor.chord-timeout ", &[]).is_none());

    registry.set_smart_matching(true);
    let result = complete(&registry, "config set appearance.theme bench", &themes).unwrap();
    assert_eq!(result.completion.choices[0].value, "workbench ");
    assert_eq!(result.completion.common, None);

    registry.register(
        ["config", "set", "appearance.theme"],
        vec![Candidate::word("custom")],
    );
    let result = complete(&registry, "config set appearance.theme ", &themes).unwrap();
    assert_eq!(result.completion.choices[0].value, "custom ");
}

#[test]
fn separates_short_and_long_options_unless_mixed_completion_is_enabled() {
    let env = Environment::default();
    let mut registry = Registry::default();
    registry
        .command(&["static", "demo", "--", "-a", "-b", "--all", "--brief"].map(OsString::from))
        .unwrap();
    let choices = |registry: &Registry, line: &str| {
        registry
            .complete(line, line.len(), &env)
            .unwrap()
            .choices
            .into_iter()
            .map(|choice| choice.display)
            .collect::<Vec<_>>()
    };

    assert_eq!(choices(&registry, "demo -"), ["-a", "-b"]);
    assert_eq!(choices(&registry, "demo --"), ["--all", "--brief"]);
    assert!(
        choices(&registry, "git -")
            .iter()
            .all(|option| !option.starts_with("--"))
    );
    assert!(choices(&registry, "git --").contains(&"--help".into()));

    registry
        .command(&["option-prefix", "mixed"].map(OsString::from))
        .unwrap();
    assert_eq!(
        choices(&registry, "demo -"),
        ["--all", "--brief", "-a", "-b"]
    );
    registry
        .command(&["option-prefix", "strict"].map(OsString::from))
        .unwrap();
    assert_eq!(choices(&registry, "demo -"), ["-a", "-b"]);
}

#[test]
fn composes_prefixes_and_accepts_a_custom_subcommand_definition() {
    let env = Environment::default();
    let mut registry = Registry::default();
    registry
        .command(&["static", "demo", "get", "--", "test case", "test case two"].map(OsString::from))
        .unwrap();
    let result = registry.complete("demo get t", 10, &env).unwrap();
    assert_eq!(result.common.as_deref(), Some("'test case'"));
    assert_eq!(result.choices[1].value, "'test case two' ");
}

#[test]
fn external_frames_are_literal_and_invalid_responses_fall_back() {
    use rcrs::completion::Provider;
    let env = environment();
    let mut registry = Registry::default();
    registry.register_external(["demo"], Provider::Executable {
        program: "/bin/sh".into(),
        arguments: ["-c", "cat >/dev/null; printf '%s\\0%s\\0%s\\0space\\0' 'a; echo executed' description group"]
            .map(OsString::from).into(),
    });
    let result = registry.complete("demo a", 6, &env).unwrap();
    assert_eq!(result.choices[0].value, "'a; echo executed' ");
    assert_eq!(
        result.choices[0].description.as_deref(),
        Some("description")
    );
    registry.register_external(
        ["git"],
        Provider::Executable {
            program: "/bin/sh".into(),
            arguments: ["-c", "cat >/dev/null; printf malformed"]
                .map(OsString::from)
                .into(),
        },
    );
    let result = registry.complete("git che", 7, &env).unwrap();
    assert_eq!(result.choices[0].value, "checkout ");
}

#[test]
fn provider_timeout_uses_native_fallback() {
    use rcrs::completion::Provider;
    let env = environment();
    let mut registry = Registry::default();
    registry.register_external(
        ["git"],
        Provider::Executable {
            program: "/bin/sh".into(),
            arguments: ["-c", "cat >/dev/null; exec sleep 5"]
                .map(OsString::from)
                .into(),
        },
    );
    let start = std::time::Instant::now();
    let result = registry.complete("git che", 7, &env).unwrap();
    assert_eq!(result.choices[0].value, "checkout ");
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

fn environment() -> Environment {
    Environment {
        cwd: std::env::current_dir().unwrap(),
        ..Environment::default()
    }
}

#[test]
fn adapters_preserve_literal_candidates() {
    use rcrs::completion::Provider;
    use std::fs;
    let env = environment();
    let dir = std::env::temp_dir().join(format!("rcrs-adapter-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let bash = dir.join("bash.sh");
    fs::write(&bash, "demo_complete() { [[ ${COMP_WORDS[0]} == demo && $COMP_CWORD == 1 ]] && COMPREPLY=('two words'); }").unwrap();
    let zsh = dir.join("zsh.sh");
    fs::write(&zsh, "demo_complete() { [[ ${words[1]} == demo && $CURRENT == 2 ]] && compadd -J files -- 'two words'; }").unwrap();
    let mut registry = Registry::default();
    registry.register_external(
        ["demo"],
        Provider::Bash {
            shell: "/bin/bash".into(),
            script: bash,
            function: "demo_complete".into(),
        },
    );
    let result = registry.complete("demo t", 6, &env).unwrap();
    assert_eq!(result.choices[0].value, "'two words' ");
    if std::process::Command::new("zsh")
        .arg("--version")
        .output()
        .is_ok()
    {
        registry.register_external(
            ["demo"],
            Provider::Zsh {
                shell: "zsh".into(),
                script: zsh,
                function: "demo_complete".into(),
            },
        );
        let result = registry.complete("demo t", 6, &env).unwrap();
        assert_eq!(result.choices[0].value, "'two words' ");
        assert_eq!(result.choices[0].group.as_deref(), Some("files"));
    }
}

#[test]
fn variable_completion_preserves_suffix_and_quotes_the_name() {
    let environment = Environment {
        variables: vec!["FOO".into(), "foo-bar".into()],
        ..Environment::default()
    };
    let registry = Registry::default();
    let with_suffix = registry
        .complete("echo $FO-suffix", 8, &environment)
        .unwrap();
    assert_eq!(with_suffix.replace, 6..8);
    assert_eq!(with_suffix.choices[0].value, "FOO");
    let quoted = registry.complete("echo $foo", 9, &environment).unwrap();
    assert_eq!(quoted.choices[0].value, "'foo-bar' ");
}

#[test]
fn pinned_git_bash_definition_matches_native_candidates() {
    use rcrs::completion::Provider;
    use std::{fs, process::Command, time::Instant};

    // Git v2.47.0 contrib/completion/git-completion.bash, supplied locally.
    // SHA-256: ef6c3af2a0ab17a775a5028e93c455e918a87b79060070540a915dcd85cddc80
    let Some(script) = std::env::var_os("RCRS_TEST_GIT_COMPLETION") else {
        return;
    };
    let script = fs::canonicalize(script).unwrap();
    let mut env = environment();
    let dir = std::env::temp_dir().join(format!("rcrs-git-completion-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    assert!(
        Command::new("git")
            .arg("init")
            .arg("-q")
            .current_dir(&dir)
            .status()
            .unwrap()
            .success()
    );
    fs::write(dir.join("two words"), "").unwrap();
    env.cwd = dir;
    let mut registry = Registry::default();
    let provider = Provider::Bash {
        shell: "/bin/bash".into(),
        script: script.clone(),
        function: "__git_wrap__git_main".into(),
    };
    registry.register_external(["git"], provider.clone());
    registry.register_external(["git", "status"], provider);
    for (input, args, expected) in [
        (
            "git st",
            &["git", "st"][..],
            &["stage ", "stash ", "status "][..],
        ),
        (
            "git status --show-s",
            &["git", "status", "--show-s"][..],
            &["--show-stash "][..],
        ),
        (
            "git add 'two",
            &["git", "add", "two"][..],
            &["'two words' "][..],
        ),
    ] {
        let start = Instant::now();
        let actual = registry.complete(input, input.len(), &env).unwrap();
        let elapsed = start.elapsed();
        assert_eq!(
            actual
                .choices
                .iter()
                .map(|choice| choice.value.as_str())
                .collect::<Vec<_>>(),
            expected,
            "{input}"
        );
        let native = Command::new("/bin/bash")
            .args([
                "--noprofile",
                "--norc",
                "-c",
                r#"
            source "$1" || exit
            COMP_LINE=$2
            COMP_POINT=${#COMP_LINE}
            shift 2
            COMP_WORDS=("$@")
            COMP_CWORD=$(($#-1))
            COMPREPLY=()
            __git_wrap__git_main
            for item in "${COMPREPLY[@]}"; do printf '%s\0' "$item"; done
        "#,
                "compare",
            ])
            .arg(&script)
            .arg(input)
            .args(args)
            .current_dir(&env.cwd)
            .output()
            .unwrap();
        assert!(native.status.success(), "{:?}", native.stderr);
        let mut native_values = native
            .stdout
            .split(|byte| *byte == 0)
            .filter(|word| !word.is_empty())
            .map(|word| std::str::from_utf8(word).unwrap().trim_end())
            .collect::<Vec<_>>();
        native_values.sort_unstable();
        let displayed = actual
            .choices
            .iter()
            .map(|choice| choice.display.as_str())
            .collect::<Vec<_>>();
        assert_eq!(displayed, native_values);
        eprintln!("{input}: adapter elapsed {elapsed:?}");
    }
}

#[test]
fn completes_home_paths_without_quoting_the_tilde() {
    let env = Environment {
        home: Some(std::env::current_dir().unwrap()),
        ..Environment::default()
    };
    let registry = Registry::default();
    let line = "echo ~/Cargo.to";
    let completion = registry.complete(line, line.len(), &env).unwrap();
    assert_eq!(completion.replace, 5..line.len());
    assert_eq!(completion.choices[0].value, "~/Cargo.toml ");
}

#[test]
fn picker_spans_cover_tilde_words_and_resume_after_a_heredoc() {
    let dialect = Environment::default().dialect;
    for word in ["~", "~^'/Notes'", "~/with' space'"] {
        let source = format!("echo {word}");
        let range = rcrs::completion::picker_replacement(&source, source.len(), dialect, true);
        assert_eq!(range, Some(5..source.len()), "{source}");
    }
    let source = "cat <<DONE\n# body\nDONE\necho old";
    let range = rcrs::completion::picker_replacement(source, source.len(), dialect, true).unwrap();
    assert_eq!(&source[range], "old");
    assert!(rcrs::completion::picker_replacement(source, 14, dialect, true).is_none());
}

#[test]
fn completion_context_identifies_the_command_in_a_condition() {
    let source = "if (cd /tmp) { true }";
    let ctx = context(source, 10, Environment::default().dialect).unwrap();
    assert_eq!(ctx.command.as_deref(), Some("cd"));
}

#[test]
fn smart_matching_falls_back_to_case_folded_prefix_then_substring() {
    let env = Environment::default();
    let mut registry = Registry::default();
    registry
        .command(&["static", "demo", "--", "Alpha", "beta-gamma", "betamax"].map(OsString::from))
        .unwrap();
    let complete = |registry: &Registry, line: &str| -> Option<Vec<String>> {
        registry.complete(line, line.len(), &env).map(|result| {
            result
                .choices
                .into_iter()
                .map(|choice| choice.display)
                .collect()
        })
    };
    assert_eq!(complete(&registry, "demo alp"), None);
    assert_eq!(complete(&registry, "demo gam"), None);

    registry
        .command(&["matching", "smart"].map(OsString::from))
        .unwrap();
    assert_eq!(complete(&registry, "demo alp"), Some(vec!["Alpha".into()]));
    assert_eq!(
        complete(&registry, "demo gam"),
        Some(vec!["beta-gamma".into()])
    );
    // An exact prefix match wins over looser matches, and shares its prefix.
    let result = registry.complete("demo bet", 8, &env).unwrap();
    assert_eq!(result.common.as_deref(), Some("beta"));
    assert_eq!(result.choices.len(), 2);
    // A looser match never offers a common prefix that would erase typed text.
    registry
        .command(&["static", "other", "--", "xFOO-bar", "yfoo-baz"].map(OsString::from))
        .unwrap();
    assert_eq!(
        registry.complete("other foo", 9, &env).unwrap().common,
        None
    );
}
