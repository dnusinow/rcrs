use rcrs::completion::{Environment, Registry};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static CATALOG_LOCK: Mutex<()> = Mutex::new(());

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rcrs-catalog-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn env(&self) -> Environment {
        Environment {
            cwd: self.0.clone(),
            home: Some(self.0.clone()),
            path: std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(PathBuf::into_os_string)
                .collect(),
            // On macOS, first-launch scanning of freshly written fixtures can
            // outlast the interactive deadline.
            provider_timeout: Some(Duration::from_secs(5)),
            ..Environment::default()
        }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn trusted_registry(temp: &Temp) -> Registry {
    let mut registry = Registry::default();
    registry.set_trusted_directories(vec![temp.0.canonicalize().unwrap()]);
    registry
}

fn choices(registry: &Registry, line: &str, env: &Environment) -> Vec<String> {
    let _guard = CATALOG_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    registry
        .complete(line, line.len(), env)
        .map(|result| {
            result
                .choices
                .into_iter()
                .map(|choice| choice.value)
                .collect()
        })
        .unwrap_or_default()
}

fn expect(registry: &Registry, env: &Environment, line: &str, expected: &str) {
    let result = choices(registry, line, env);
    assert!(
        result.iter().any(|choice| choice == expected),
        "{line:?}: {result:?}"
    );
}

#[test]
fn covers_local_git_branches_remotes_paths_and_options() {
    let temp = Temp::new();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&temp.0)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    if !Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
    {
        return;
    }
    git(&["init", "-q", "--template="]);
    fs::write(temp.0.join("tracked file"), "").unwrap();
    fs::write(temp.0.join("glob[example"), "").unwrap();
    fs::write(temp.0.join("-dash"), "").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=rcrs",
        "-c",
        "user.email=rcrs@example.test",
        "commit",
        "-qm",
        "fixture",
    ]);
    git(&["branch", "feature/daily"]);
    git(&["remote", "add", "origin", "https://example.test/repo.git"]);
    for file in ["tracked file", "glob[example", "-dash"] {
        fs::remove_file(temp.0.join(file)).unwrap();
    }
    // More output than the provider can buffer if the query ignores the prefix.
    for index in 0..320 {
        fs::write(
            temp.0.join(format!("bulk-{index:04}-{}", "x".repeat(220))),
            "",
        )
        .unwrap();
    }
    let registry = trusted_registry(&temp);
    let env = temp.env();
    expect(&registry, &env, "git switch fe", "feature/daily ");
    expect(&registry, &env, "git fetch ori", "origin ");
    expect(&registry, &env, "git status --por", "--porcelain ");
    expect(&registry, &env, "git add -- 'tracked f", "'tracked file' ");
    expect(&registry, &env, "git restore tra", "'tracked file' ");
    expect(&registry, &env, "git restore 'glob[", "'glob[example' ");
    expect(&registry, &env, "git add -- -d", "-dash ");
}

#[test]
fn completes_ssh_aliases_from_includes_and_local_scp_paths() {
    let temp = Temp::new();
    fs::create_dir_all(temp.0.join(".ssh/config.d")).unwrap();
    fs::write(
        temp.0.join(".ssh/config"),
        "Host web-01 *.example.test !web-denied\n  HostName example.test\nInclude config.d/*.conf\n",
    )
    .unwrap();
    fs::write(
        temp.0.join(".ssh/config.d/project.conf"),
        "HOST=web-02\nMatch exec \"no command should be executed\"\n  HostName match.example.test\n",
    )
    .unwrap();
    fs::write(temp.0.join("report's data.csv"), "").unwrap();
    let registry = Registry::default();
    let env = temp.env();
    expect(&registry, &env, "ssh web-", "web-01 ");
    expect(&registry, &env, "ssh dev@web-", "'dev@web-02' ");
    assert!(
        !choices(&registry, "ssh web-den", &env)
            .iter()
            .any(|value| value.contains("web-denied"))
    );
    expect(&registry, &env, "scp web-", "web-02:");
    expect(&registry, &env, "scp 'report''s d", "'report''s data.csv' ");
    expect(&registry, &env, "ssh -J web-", "web-02");
    expect(&registry, &env, "ssh -p 22 web-", "web-02 ");
}

#[test]
fn catalog_supplies_workflow_flags_and_subcommands_without_the_programs() {
    let temp = Temp::new();
    let env = Environment {
        cwd: temp.0.clone(),
        ..Environment::default()
    };
    let mut registry = Registry::default();
    for (line, candidate) in [
        ("bd sh", "show "),
        ("bd dep a", "add "),
        ("bd dolt remote l", "list "),
        ("gh pr che", "checkout "),
        ("brew inst", "install "),
        ("cargo test --all-f", "--all-features "),
        ("mkdir -", "-p "),
        ("docker compose u", "up "),
        ("kubectl get po", "pods "),
        ("npm inst", "install "),
        ("apt sea", "search "),
        ("ssh -", "-p "),
        ("scp -", "-P "),
    ] {
        expect(&registry, &env, line, candidate);
    }
    registry.register(
        ["git"],
        vec![rcrs::completion::Candidate::word("switch-custom")],
    );
    assert_eq!(choices(&registry, "git swi", &env), ["switch-custom "]);
}

fn install_fixture(temp: &Temp, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let path = temp.0.join(name);
    fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn bundled_external_providers_require_explicit_directory_trust() {
    let temp = Temp::new();
    let trusted = temp.0.join("trusted");
    let child = trusted.join("child");
    let outside = temp.0.join("outside");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, trusted.join("escape")).unwrap();
    install_fixture(
        &temp,
        "tmux",
        "printf invoked > invoked; printf 'project\\n'",
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    env.cwd = child.clone();
    let mut registry = Registry::default();
    expect(&registry, &env, "tmux at", "attach-session ");
    assert!(!choices(&registry, "tmux attach -t pro", &env).contains(&"project ".to_owned()));
    assert!(!child.join("invoked").exists());
    registry.set_trusted_directories(vec![trusted.canonicalize().unwrap()]);
    expect(&registry, &env, "tmux attach -t pro", "project ");
    assert!(child.join("invoked").exists());
    install_fixture(
        &temp,
        "git",
        "printf invoked > git-invoked; printf 'refs/heads/project\\n'",
    );
    expect(&registry, &env, "git switch pro", "project ");
    fs::remove_file(child.join("git-invoked")).unwrap();
    let line = format!("git -C '{}' switch pro", outside.display());
    assert!(!choices(&registry, &line, &env).contains(&"project ".to_owned()));
    assert!(!child.join("git-invoked").exists());
    assert!(!outside.join("git-invoked").exists());
    env.cwd = trusted.join("escape");
    assert!(!choices(&registry, "tmux attach -t pro", &env).contains(&"project ".to_owned()));
    assert!(!outside.join("invoked").exists());
    registry.set_trusted_directories(Vec::new());
    env.cwd = child.clone();
    fs::remove_file(child.join("invoked")).unwrap();
    assert!(!choices(&registry, "tmux attach -t pro", &env).contains(&"project ".to_owned()));
    assert!(!child.join("invoked").exists());
}

#[test]
fn completes_tmux_targets_on_the_selected_socket() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "tmux",
        r##"
case "$*" in
    '-L work list-sessions -F #{session_name}') printf '%s\n' "dev's workspace" ;;
    'list-windows -a -F #{session_name}:#{window_index}') printf '%s\n' dev:2 ;;
    'list-panes -a -F #{session_name}:#{window_index}.#{pane_index}') printf '%s\n' dev:2.1 ;;
    *) exit 1 ;;
esac
"##,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "tmux -L work a", "attach-session ");
    expect(
        &registry,
        &env,
        "tmux -L work attach -t dev",
        "'dev''s workspace' ",
    );
    expect(&registry, &env, "tmux select-window -t dev:", "dev:2 ");
    expect(&registry, &env, "tmux selectp -t dev:2.", "dev:2.1 ");
    assert!(choices(&registry, "tmux -L work attach dev", &env).is_empty());
}

#[test]
fn completes_rustup_values_from_local_state() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "rustup",
        r#"
test "$RUSTUP_AUTO_INSTALL" = 0 || exit 1
case "$*" in
    'toolchain list --quiet') printf '%s\n' stable-test-host nightly-test-host ;;
    'target list --installed --toolchain nightly-test-host') printf '%s\n' wasm32-unknown-unknown ;;
    'component list --installed') printf '%s\n' rust-src ;;
    *) exit 1 ;;
esac
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "rustup toolchain un", "uninstall ");
    expect(
        &registry,
        &env,
        "rustup toolchain uninstall ni",
        "nightly-test-host ",
    );
    expect(&registry, &env, "rustup default sta", "stable-test-host ");
    expect(
        &registry,
        &env,
        "rustup toolchain install '--profile=mi",
        "'--profile=minimal' ",
    );
    expect(
        &registry,
        &env,
        "rustup target remove --toolchain ni",
        "nightly-test-host ",
    );
    expect(
        &registry,
        &env,
        "rustup target remove --toolchain nightly-test-host wa",
        "wasm32-unknown-unknown ",
    );
    expect(
        &registry,
        &env,
        "rustup component remove rust-",
        "rust-src ",
    );
    assert!(choices(&registry, "rustup run stable-test-host ni", &env).is_empty());
}

#[test]
fn completes_flaws_instances_from_json_inventory() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "flaws",
        r#"
test "$*" = 'list --json' || exit 1
printf '%s\n' '[{"name":"work-running","state":"running"},{"name":"work-stopped","state":"stopped"},{"name":"work-running","state":"running"}]'
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "flaws start work-st", "work-stopped ");
    expect(&registry, &env, "flaws stop work-run", "work-running ");
    expect(&registry, &env, "flaws ssh work-run", "work-running ");
    expect(&registry, &env, "flaws terminate work-", "work-running ");
    expect(&registry, &env, "flaws terminate work-", "work-stopped ");
    expect(&registry, &env, "flaws web work-run", "work-running ");
    assert!(choices(&registry, "flaws start work-run", &env).is_empty());
    assert!(choices(&registry, "flaws stop work-st", &env).is_empty());
    expect(&registry, &env, "flaws scp work-run", "work-running:");
}

#[test]
fn completes_dynamic_github_operands() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "gh",
        r#"
case "$*" in
    'repo list --limit 100 --json nameWithOwner') printf '%s\n' '[{"nameWithOwner":"acme/rcrs"}]' ;;
    'pr list --limit 100 --json number') printf '%s\n' '[{"number":101}]' ;;
    'issue list --limit 100 --json number') printf '%s\n' '[{"number":23}]' ;;
    'run list --limit 100 --json databaseId') printf '%s\n' '[{"databaseId":42}]' ;;
    'workflow list --limit 100 --json name') printf '%s\n' '[{"name":"ci.yml"}]' ;;
    'release list --limit 100 --json tagName') printf '%s\n' '[{"tagName":"v1.2.3"}]' ;;
    *) exit 1 ;;
esac
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "gh pr che", "checkout ");
    expect(&registry, &env, "gh pr checkout ", "101 ");
    expect(&registry, &env, "gh issue view ", "23 ");
    expect(&registry, &env, "gh repo clone acme/", "acme/rcrs ");
    expect(&registry, &env, "gh run view ", "42 ");
    expect(&registry, &env, "gh workflow run ci", "ci.yml ");
    expect(&registry, &env, "gh release view v", "v1.2.3 ");
}

#[test]
fn completes_dynamic_terraform_operands() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "terraform",
        r#"
case "$*" in
    'workspace list') printf '%s\n' '* default' '  staging' ;;
    'state list') printf '%s\n' 'module.app.aws_instance.web[0]' ;;
    'output -json') printf '%s\n' '{"url":"https://example.test","count":1}' ;;
    *) exit 1 ;;
esac
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "terraform workspace se", "select ");
    expect(&registry, &env, "terraform workspace select st", "staging ");
    expect(
        &registry,
        &env,
        "terraform state show module.",
        "'module.app.aws_instance.web[0]' ",
    );
    expect(&registry, &env, "terraform output u", "url ");
}

#[test]
fn completes_dynamic_docker_objects_and_compose_services() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "docker",
        r#"
case "$*" in
    'context ls --format {{.Name}}') printf '%s\n' desktop work ;;
    'ps -a --format {{.Names}}') printf '%s\n' api worker ;;
    'images --format {{.Repository}}:{{.Tag}}') printf '%s\n' acme/api:latest ;;
    'volume ls --format {{.Name}}') printf '%s\n' cache ;;
    'network ls --format {{.Name}}') printf '%s\n' backend ;;
    'compose config --services') printf '%s\n' api web ;;
    *) exit 1 ;;
esac
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "docker context us", "use ");
    expect(&registry, &env, "docker context use wo", "work ");
    expect(&registry, &env, "docker run acme/", "acme/api:latest ");
    expect(&registry, &env, "docker stop w", "worker ");
    expect(&registry, &env, "docker compose up w", "web ");
    expect(&registry, &env, "docker volume rm c", "cache ");
    expect(&registry, &env, "docker network rm b", "backend ");
}

#[test]
fn completes_dynamic_cargo_and_homebrew_operands() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "cargo",
        r#"
test "$*" = 'metadata --no-deps --format-version 1' || exit 1
printf '%s\n' '{"packages":[{"name":"app","targets":[{"name":"rcrs"}]}]}'
"#,
    );
    install_fixture(
        &temp,
        "brew",
        r#"
case "$*" in
    'list --formula') printf '%s\n' ripgrep ;;
    'list --cask') printf '%s\n' ghostty ;;
    'services list --json') printf '%s\n' '[{"name":"postgresql@16"}]' ;;
    *) exit 1 ;;
esac
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "cargo build -p a", "app ");
    expect(&registry, &env, "cargo run --bin rc", "rcrs ");
    expect(&registry, &env, "brew install rip", "ripgrep ");
    expect(&registry, &env, "brew install --cask gho", "ghostty ");
    expect(
        &registry,
        &env,
        "brew services start post",
        "'postgresql@16' ",
    );
}

#[test]
fn completes_python_stack_commands_and_local_state() {
    let temp = Temp::new();
    install_fixture(
        &temp,
        "uv",
        r#"
case "$*" in
    'pip list --format json') printf '%s\n' '[{"name":"requests"},{"name":"rcrs"}]' ;;
    'python list --only-installed') printf '%s\n' 'cpython-3.12.7-macos-aarch64-none /usr/bin/python3' 'cpython-3.13.1-macos-aarch64-none /usr/bin/python3' ;;
    *) exit 1 ;;
esac
"#,
    );
    install_fixture(
        &temp,
        "pip",
        r#"
test "$*" = 'list --format=json' || exit 1
printf '%s\n' '[{"name":"requests"},{"name":"rcrs"}]'
"#,
    );
    install_fixture(
        &temp,
        "jupyter",
        r#"
test "$*" = 'kernelspec list --json' || exit 1
printf '%s\n' '{"kernelspecs":{"python3":{},"research":{}}}'
"#,
    );
    install_fixture(&temp, "pytest", "printf invoked > pytest-invoked");
    fs::write(
        temp.0.join("pytest.ini"),
        "[pytest]\nmarkers =\n    slow: slow tests\n    integration: integration tests\n",
    )
    .unwrap();
    install_fixture(
        &temp,
        "poetry",
        r#"
case "$*" in
    'env list --full-path') printf '%s\n' 'default /tmp/default' 'dev /tmp/dev' ;;
    'show --only main --no-ansi') printf '%s\n' 'requests 2.0.0' 'rich 13.0.0' ;;
    *) exit 1 ;;
esac
"#,
    );
    install_fixture(
        &temp,
        "pipx",
        r#"
test "$*" = 'list --short' || exit 1
printf '%s\n' 'black 24.0.0' 'ruff 0.8.0'
"#,
    );
    install_fixture(
        &temp,
        "conda",
        r#"
test "$*" = 'env list' || exit 1
printf '%s\n' '# conda environments:' 'base * /tmp/conda' 'work /tmp/conda/envs/work'
"#,
    );
    install_fixture(
        &temp,
        "pyenv",
        r#"
test "$*" = 'versions --bare' || exit 1
printf '%s\n' '3.12.7' '3.13.1'
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "python -m pi", "pip ");
    expect(&registry, &env, "uv pip un", "uninstall ");
    expect(&registry, &env, "uv pip uninstall re", "requests ");
    expect(
        &registry,
        &env,
        "uv python uninstall cpython-3.12",
        "cpython-3.12.7-macos-aarch64-none ",
    );
    expect(&registry, &env, "ipython pro", "profile ");
    expect(&registry, &env, "jupyter ker", "kernelspec ");
    expect(&registry, &env, "jupyter kernelspec remove re", "research ");
    expect(&registry, &env, "pip uninstall re", "requests ");
    expect(&registry, &env, "pytest -m sl", "slow ");
    assert!(!temp.0.join("pytest-invoked").exists());
    expect(&registry, &env, "poetry env remove de", "default ");
    expect(&registry, &env, "poetry remove req", "requests ");
    expect(&registry, &env, "pipx uninstall bl", "black ");
    expect(&registry, &env, "conda activate wo", "work ");
    expect(&registry, &env, "pyenv global 3.", "3.12.7 ");
    expect(&registry, &env, "ruff che", "check ");
    expect(&registry, &env, "pre-commit va", "validate-config ");
}

#[test]
fn pytest_marker_completion_reads_project_files_without_running_pytest() {
    let temp = Temp::new();
    install_fixture(&temp, "pytest", "printf invoked > pytest-invoked");
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let child = temp.0.join("tests");
    fs::create_dir(&child).unwrap();
    env.cwd = child.clone();
    let registry = Registry::default();
    for (name, source) in [
        (
            "pytest.ini",
            "[pytest]\nmarkers =\n    smoke: quick tests\n    slow(reason): long tests\naddopts = -q\n",
        ),
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\nmarkers = [\"smoke: quick tests\", \"slow(reason): long tests\"]\n",
        ),
        (
            "pytest.toml",
            "[pytest]\nmarkers = [\"smoke: quick tests\", \"slow(reason): long tests\"]\n",
        ),
        (
            "tox.ini",
            "[pytest]\nmarkers = smoke: quick tests\n    slow(reason): long tests\n",
        ),
        (
            "setup.cfg",
            "[tool:pytest]\nmarkers =\n    smoke: quick tests\n    slow(reason): long tests\n",
        ),
    ] {
        fs::write(temp.0.join(name), source).unwrap();
        expect(&registry, &env, "pytest -m sm", "smoke ");
        expect(&registry, &env, "py.test -m sl", "slow ");
        fs::remove_file(temp.0.join(name)).unwrap();
    }
    assert!(!child.join("pytest-invoked").exists());
    assert!(!temp.0.join("pytest-invoked").exists());
}

#[test]
fn completes_rcrs_cli_options_and_operands() {
    let temp = Temp::new();
    let env = temp.env();
    let registry = Registry::default();
    fs::write(temp.0.join("my script.rc"), "").unwrap();
    for (line, candidate) in [
        ("rcrs --ana", "--analyze "),
        ("rcrs --form", "--format "),
        ("rcrs --format --ch", "--check "),
        ("rcrs --format --di", "--diff "),
        ("rcrs --dialect ra", "rakitzis "),
        ("rcrs '--dialect=pl", "'--dialect=plan9port' "),
        ("rcrs --dialect rakitzis --rc", "--rc-compat "),
        ("rcrs --tutorial exp", "experienced "),
        ("rcrs --tutorial experienced --co", "--coach "),
        ("rcrs --tutorial --coach cl", "claude "),
        ("rcrs --check 'my s", "'my script.rc' "),
        ("rcrs --format --diff 'my s", "'my script.rc' "),
        ("rcrs --analyze 'my s", "'my script.rc' "),
        ("rcrs --import-zsh-history 'my s", "'my script.rc' "),
    ] {
        expect(&registry, &env, line, candidate);
    }
    for line in [
        "rcrs -c echo --ver",
        "rcrs script.rc --ver",
        "rcrs --rc-compat --tut",
    ] {
        assert!(choices(&registry, line, &env).is_empty(), "{line:?}");
    }
}

#[test]
fn unix_catalog_detects_the_selected_executable_instead_of_the_host_os() {
    let temp = Temp::new();
    install_fixture(&temp, "ls", "exit 1");
    install_fixture(
        &temp,
        "gls",
        r#"test "$#" = 1 && test "$1" = --version || exit 1
printf '%s\n' 'ls (GNU coreutils) 9.7'
"#,
    );
    install_fixture(
        &temp,
        "grep",
        r#"test "$1" = --version || exit 1
printf '%s\n' 'grep (BSD grep, GNU compatible) 2.6.0-FreeBSD'
"#,
    );
    install_fixture(
        &temp,
        "find",
        r#"test "$1" = -version || exit 1
printf '%s\n' 'find (GNU findutils) 4.10.0'
"#,
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "gls --sor", "--sort ");
    expect(&registry, &env, "./gls '--color=au", "'--color=auto' ");
    expect(&registry, &env, "find . -regext", "-regextype ");
    expect(&registry, &env, "find . -type d", "d ");
    expect(&registry, &env, "find . -name '-exec' -ty", "-type ");
    expect(&registry, &env, "find . -exec ls '{}' '+' -ty", "-type ");
    expect(&registry, &env, "grep --line-b", "--line-buffered ");
    for line in [
        "ls --sor",
        "grep --perl-r",
        "gls -- --sor",
        "find . -exec grep -type f -regext",
    ] {
        assert!(choices(&registry, line, &env).is_empty(), "{line:?}");
    }
    assert!(registry.needs_worker("gls --sor", 9, &env));
    assert!(!registry.needs_worker("gls path", 8, &env));
    fs::copy(temp.0.join("gls"), temp.0.join("ls")).unwrap();
    expect(&registry, &env, "ls --sor", "--sort ");

    env.functions.push("gls".into());
    expect(&registry, &env, "gls --sor", "--sort ");
}

#[test]
fn unix_catalog_has_portable_flags_and_path_fallback() {
    let temp = Temp::new();
    let env = Environment {
        cwd: temp.0.clone(),
        ..Environment::default()
    };
    fs::write(temp.0.join("log file"), "").unwrap();
    let registry = Registry::default();
    for (line, candidate) in [
        ("head -", "-n "),
        ("tail -", "-f "),
        ("sed -", "-e "),
        ("sort -", "-k "),
        ("wc -", "-l "),
        ("du -", "-s "),
        ("df -", "-k "),
        ("chmod -", "-R "),
        ("mkdir -", "-p "),
        ("cat 'log f", "'log file' "),
    ] {
        expect(&registry, &env, line, candidate);
    }
    assert!(choices(&registry, "ls --color", &env).is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn unix_catalog_uses_apple_options_for_system_binaries() {
    let temp = Temp::new();
    let env = Environment {
        cwd: temp.0.clone(),
        path: vec!["/bin".into(), "/usr/bin".into()],
        ..Environment::default()
    };
    let registry = Registry::default();
    expect(&registry, &env, "ls -", "-G ");
    expect(&registry, &env, "cp -", "-c ");
    expect(&registry, &env, "sed -", "-I ");
    expect(&registry, &env, "find . -maxd", "-maxdepth ");
    assert!(choices(&registry, "cp --archive", &env).is_empty());
}

#[test]
fn unix_zsh_port_completes_options_and_obeys_argument_context() {
    let temp = Temp::new();
    for (name, banner) in [
        ("ls", "ls (GNU coreutils) 9.7"),
        ("cp", "cp (GNU coreutils) 9.7"),
        ("grep", "grep (GNU grep) 3.12"),
        ("find", "find (GNU findutils) 4.10"),
        ("sort", "sort (GNU coreutils) 9.7"),
        ("wc", "wc (GNU coreutils) 9.7"),
    ] {
        install_fixture(&temp, name, &format!("printf '%s\\n' '{banner}'"));
    }
    fs::create_dir(temp.0.join("destination dir")).unwrap();
    fs::write(temp.0.join("destination file"), "").unwrap();
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    for (line, candidate) in [
        ("ls --full-t", "--full-time "),
        (
            "ls '--quoting-style=shell-al",
            "'--quoting-style=shell-always' ",
        ),
        ("ls --format lo", "long "),
        ("ls -lS", "-lSa "),
        ("cp --sparse au", "auto "),
        ("cp --target-directory 'dest", "'destination dir'/"),
        ("grep --binary-files with", "without-match "),
        ("sort --sort ver", "version "),
        ("wc --files0-f", "--files0-from "),
        ("find . -regextype posix-ext", "posix-extended "),
        ("find . -type f -o -ty", "-type "),
        ("find . -exec gr", "grep "),
        ("find . -exec grep --binary-files with", "without-match "),
    ] {
        expect(&registry, &env, line, candidate);
    }
    assert!(!choices(&registry, "ls -lS", &env).contains(&"-lSt ".into()));
    for line in [
        "ls -a --almost",
        "ls -lS --sort",
        "cp --target-directory 'destination f",
    ] {
        assert!(choices(&registry, line, &env).is_empty(), "{line:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn unix_zsh_port_exposes_apple_ls_extensions() {
    let temp = Temp::new();
    let env = Environment {
        cwd: temp.0.clone(),
        path: vec!["/bin".into(), "/usr/bin".into()],
        ..Environment::default()
    };
    let registry = Registry::default();
    expect(&registry, &env, "ls -", "-U ");
    expect(&registry, &env, "ls -", "-, ");
    expect(&registry, &env, "ls -D '%F", "%F ");
    assert!(choices(&registry, "ls -U -c", &env).is_empty());
}

#[test]
fn completes_perl_awk_and_jq_script_and_option_operands() {
    let temp = Temp::new();
    install_fixture(&temp, "gawk", "printf '%s\\n' 'GNU Awk 5.3.1'");
    for file in [
        "report.pl",
        "report.csv",
        "rules.awk",
        "filter.jq",
        "data file.json",
    ] {
        fs::write(temp.0.join(file), "").unwrap();
    }
    fs::create_dir(temp.0.join("local library")).unwrap();
    fs::write(temp.0.join("local file"), "").unwrap();
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    let registry = trusted_registry(&temp);
    for (line, candidate) in [
        ("perl -", "-M "),
        ("perl rep", "report.pl "),
        ("perl -I 'local l", "'local library'/"),
        ("perl -e 'print 1' rep", "report.csv "),
        ("awk -f ru", "rules.awk "),
        ("awk -f rules.awk rep", "report.csv "),
        ("gawk '--lint=fa", "'--lint=fatal' "),
        ("gawk --inc", "--include "),
        ("jq --sort", "--sort-keys "),
        ("jq --indent ", "4 "),
        ("jq --from-file fi", "filter.jq "),
        ("jq --slurpfile items 'data f", "'data file.json' "),
        ("jq --arg value null . 'data f", "'data file.json' "),
    ] {
        expect(&registry, &env, line, candidate);
    }
    for line in [
        "perl repor", // only the script is offered as Perl's first operand
        "perl -I 'local f",
        "awk --inc",
        "jq --arg value 'data f",
        "jq --args . 'data f",
        "jq -f filter.jq --args 'data f",
        "jq -ffi",
    ] {
        let result = choices(&registry, line, &env);
        assert!(
            !result.iter().any(|choice| {
                choice.contains(".csv")
                    || choice.contains("local file")
                    || choice.contains("--include")
                    || choice.contains("data file")
                    || choice.contains("filter.jq")
            }),
            "{line:?}: {result:?}"
        );
    }
}

#[test]
fn completes_xattr_operations_and_keeps_attribute_operands_out_of_path_completion() {
    let temp = Temp::new();
    let env = Environment {
        cwd: temp.0.clone(),
        ..Environment::default()
    };
    let registry = Registry::default();
    fs::write(temp.0.join("document.txt"), "").unwrap();

    expect(&registry, &env, "xattr -", "-p ");
    expect(&registry, &env, "xattr --", "--help ");
    expect(&registry, &env, "xattr -p -", "-r ");
    expect(&registry, &env, "xattr -w -", "-x ");
    assert!(choices(&registry, "xattr -w -- -", &env).is_empty());
    assert!(choices(&registry, "xattr -w doc", &env).is_empty());
    assert!(choices(&registry, "xattr -w example.flag doc", &env).is_empty());
    expect(
        &registry,
        &env,
        "xattr -w example.flag value doc",
        "document.txt ",
    );
    expect(
        &registry,
        &env,
        "xattr -rs -p example.flag doc",
        "document.txt ",
    );
    expect(
        &registry,
        &env,
        "xattr -p -r example.flag doc",
        "document.txt ",
    );
    expect(
        &registry,
        &env,
        "xattr -w -x example.flag value doc",
        "document.txt ",
    );
    expect(&registry, &env, "xattr -c -", "-s ");
    for disallowed in ["-d ", "-p ", "-w ", "-l ", "-x "] {
        assert!(
            !choices(&registry, "xattr -c -", &env)
                .iter()
                .any(|value| value == disallowed),
            "{disallowed:?} conflicts with -c"
        );
    }
    assert!(choices(&registry, "xattr document.txt -", &env).is_empty());
    assert!(!registry.needs_worker("xattr -p ", "xattr -p ".len(), &env));
}

#[test]
fn completes_installed_manuals_and_respects_section_and_manpath() {
    let temp = Temp::new();
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    install_fixture(&temp, "man", "printf 'man 2.13.1\\n'\n");
    install_fixture(&temp, "manpath", "printf 'manuals\\n'\n");
    for (dir, files) in [
        ("manuals/man1", &["widget.1.gz"][..]),
        ("manuals/man3", &["widget_api.3.xz", "widget.3"][..]),
        ("alternate/man8", &["widget_admin.8"][..]),
    ] {
        fs::create_dir_all(temp.0.join(dir)).unwrap();
        for file in files {
            fs::write(temp.0.join(dir).join(file), "").unwrap();
        }
    }
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "man --whe", "--where ");
    expect(&registry, &env, "man wi", "widget ");
    expect(&registry, &env, "man -s 1,", "1,3 ");
    expect(&registry, &env, "man 3 wi", "widget_api ");
    assert_eq!(choices(&registry, "man 1 wi", &env), ["widget "]);
    assert_eq!(
        choices(&registry, "man '--sections=1' wi", &env),
        ["widget "]
    );
    assert_eq!(choices(&registry, "man -s1 wi", &env), ["widget "]);
    assert_eq!(
        choices(&registry, "man -M alternate wi", &env),
        ["widget_admin "]
    );
    expect(&registry, &env, "man '--sections=3' wi", "widget_api ");
    expect(&registry, &env, "man wid", "widget ");
    assert!(registry.needs_worker("man wi", "man wi".len(), &env));
}

#[test]
fn completes_pager_options_startup_commands_and_file_operands() {
    let temp = Temp::new();
    let env = temp.env();
    for file in ["settings", "report.txt", "-report.txt", "+report.txt"] {
        fs::write(temp.0.join(file), "").unwrap();
    }
    let registry = Registry::default();
    expect(&registry, &env, "less --quit-if", "--quit-if-one-screen ");
    expect(
        &registry,
        &env,
        "less '--lesskey-src=se",
        "'--lesskey-src=settings' ",
    );
    expect(&registry, &env, "less -k se", "settings ");
    assert!(choices(&registry, "less -p re", &env).is_empty());
    expect(&registry, &env, "less +", "+G ");
    expect(&registry, &env, "less +G re", "report.txt ");
    expect(&registry, &env, "less -- -re", "-report.txt ");
    expect(&registry, &env, "less -- +re", "+report.txt ");
    expect(&registry, &env, "most -", "-w ");
    expect(&registry, &env, "most +", "+s ");
    expect(&registry, &env, "most +/needle re", "report.txt ");
}

#[test]
#[cfg(target_os = "macos")]
fn completes_native_macos_manual_options_and_topics() {
    let temp = Temp::new();
    let mut env = temp.env();
    env.path = vec!["/usr/bin".into(), "/bin".into()];
    let registry = trusted_registry(&temp);
    expect(&registry, &env, "/usr/bin/man -", "-o ");
    expect(&registry, &env, "/usr/bin/man -S 1 pri", "printf ");
    assert!(!choices(&registry, "/usr/bin/man --", &env).contains(&"--where ".to_owned()));
}

#[test]
fn completes_bd_static_commands_flags_and_enums_without_program() {
    let temp = Temp::new();
    let env = Environment {
        cwd: temp.0.clone(),
        ..Environment::default()
    };
    let mut registry = Registry::default();
    for (line, candidate) in [
        ("bd sh", "show "),
        ("bd --dolt-a", "--dolt-auto-commit "),
        ("bd --dolt-auto-commit b", "batch "),
        ("bd '--dolt-auto-commit=b", "'--dolt-auto-commit=batch' "),
        ("bd dep a", "add "),
        ("bd dep add rcrs-1 rcrs-2 --type par", "parent-child "),
        ("bd dep tree rcrs-1 --direction b", "both "),
        ("bd dep tree rcrs-1 --format m", "mermaid "),
        ("bd dolt r", "remote "),
        ("bd dolt remote r", "remove "),
        ("bd dolt set d", "database "),
        ("bd dolt set d", "data-dir "),
        ("bd dolt pull --strategy th", "theirs "),
        ("bd config g", "get "),
        ("bd label l", "list-all "),
        ("bd epic c", "close-eligible "),
        ("bd mol w", "wisp "),
        ("bd mol wisp c", "create "),
        ("bd mol bond a b --type par", "parallel "),
        ("bd formula s", "show "),
        ("bd formula list --type w", "workflow "),
        ("bd hooks i", "install "),
        ("bd hooks run pre-c", "pre-commit "),
        ("bd vc m", "merge "),
        ("bd vc merge feat --strategy o", "ours "),
        ("bd federation a", "add-peer "),
        ("bd federation add-peer p u --sovereignty T", "T1 "),
        ("bd worktree c", "create "),
        ("bd create --type f", "feature "),
        ("bd create '--type=sp", "'--type=spike' "),
        ("bd create -p P", "P2 "),
        ("bd update --cl", "--claim "),
        ("bd list --status in_", "in_progress "),
        ("bd list '--status=def", "'--status=deferred' "),
        ("bd list -r --sort up", "updated "),
        ("bd ready -s h", "hybrid "),
        ("bd priority rcrs-1 P", "P1 "),
        ("bd doctor --check conv", "conventions "),
        ("bd help work", "worktree "),
    ] {
        expect(&registry, &env, line, candidate);
    }
    assert!(registry.needs_worker("bd show ", "bd show ".len(), &env));
    registry.register(
        ["bd"],
        vec![rcrs::completion::Candidate::word("custom-cmd")],
    );
    assert_eq!(choices(&registry, "bd cus", &env), ["custom-cmd "]);
}

#[test]
fn completes_bd_dynamic_operands_and_enforces_trust_boundaries() {
    let temp = Temp::new();
    let trusted = temp.0.join("trusted");
    let outside = temp.0.join("outside");
    fs::create_dir(&trusted).unwrap();
    fs::create_dir(&outside).unwrap();
    let marker = temp.0.join("bd-invoked");
    install_fixture(
        &temp,
        "bd",
        &format!(
            r#"printf '%s\n' "$*" >> '{}'
if [ "$1" != "--readonly" ]; then
    exit 1
fi
shift
case "$1:$2:$3:$4:$5:$6:$7" in
list:--brief:--all:--limit:100:--json:)
    printf '[{{"id":"rcrs-19n","title":"Port beads completion"}},{{"id":"rcrs-001","title":"Closed item"}}]\n'
    ;;
list:--brief:--status:closed:--limit:100:--json)
    printf '[{{"id":"rcrs-001","title":"Closed item"}}]\n'
    ;;
list:--brief:--status:deferred:--limit:100:--json)
    printf '[{{"id":"rcrs-def","title":"Deferred item"}}]\n'
    ;;
list:--brief:--status:in_progress:--limit:100:--json)
    printf '[{{"id":"rcrs-wip","title":"In progress item"}}]\n'
    ;;
list:--brief:--limit:100:--json::)
    printf '[{{"id":"rcrs-19n","title":"Port beads completion"}},{{"id":"rcrs-20a","title":"Follow-up task"}}]\n'
    ;;
label:list-all:--json::::)
    printf '[{{"label":"completion","count":2}},{{"label":"team'\''s [ui]","count":1}}]\n'
    ;;
memories:--json:::::)
    printf '{{"dolt-phantoms":"Dolt phantom note","team note":"Shared note","schema_version":1}}\n'
    ;;
config:list:--json::::)
    printf '{{"issue_prefix":"rcrs","export.auto":"false","schema_version":1}}\n'
    ;;
kv:list:--json::::)
    printf '{{"build.rev":"42","schema_version":1}}\n'
    ;;
dolt:remote:list:--json:::)
    printf '[{{"name":"origin","url":"git+https://example.test/repo.git"}}]\n'
    ;;
federation:list-peers:--json::::)
    printf '[{{"Name":"peer-west","URL":"https://peer.example.test"}}]\n'
    ;;
worktree:list:--json::::)
    printf '[{{"name":"feat worktree","branch":"feat/bd"}}]\n'
    ;;
formula:list:--json::::)
    printf '[{{"name":"release-check","description":"Run release checklist"}}]\n'
    ;;
remote:list:--json::::)
    printf '[{{"name":"cloud-bd","url":"https://bd.example.test"}}]\n'
    ;;
*)
    exit 1
    ;;
esac
"#,
            marker.display()
        ),
    );
    let mut env = temp.env();
    env.path = vec![temp.0.clone().into_os_string()];
    env.cwd = trusted.clone();

    // Untrusted directory: static completions work, bd is never invoked.
    let mut registry = Registry::default();
    expect(&registry, &env, "bd sh", "show ");
    expect(&registry, &env, "bd create --type b", "bug ");
    assert!(choices(&registry, "bd show rcrs-", &env).is_empty());
    assert!(!marker.exists());

    // Trusted directory: dynamic operands complete with descriptions and rc quoting.
    registry.set_trusted_directories(vec![trusted.canonicalize().unwrap()]);
    for (line, candidate) in [
        ("bd show rcrs-0", "rcrs-001 "),
        ("bd update rcrs-1", "rcrs-19n "),
        ("bd close rcrs-2", "rcrs-20a "),
        ("bd reopen rcrs-", "rcrs-001 "),
        ("bd undefer rcrs-", "rcrs-def "),
        ("bd unclaim rcrs-", "rcrs-wip "),
        ("bd dep add rcrs-19n rcrs-2", "rcrs-20a "),
        ("bd dep rcrs-19n --blocks rcrs-2", "rcrs-20a "),
        ("bd comment rcrs-1", "rcrs-19n "),
        ("bd delete rcrs-0", "rcrs-001 "),
        ("bd create --parent rcrs-1", "rcrs-19n "),
        ("bd create '--parent=rcrs-1", "'--parent=rcrs-19n' "),
        ("bd list --label comp", "completion "),
        ("bd list --label 'team", "'team''s [ui]' "),
        ("bd label add rcrs-19n comp", "completion "),
        ("bd label rename comp", "completion "),
        ("bd recall dolt-", "dolt-phantoms "),
        ("bd forget 'team ", "'team note' "),
        ("bd remember --key dolt-", "dolt-phantoms "),
        ("bd config get issue_", "issue_prefix "),
        ("bd config set exp", "export.auto "),
        ("bd config unset exp", "export.auto "),
        ("bd kv get build.", "build.rev "),
        ("bd dolt remote remove ori", "origin "),
        ("bd dolt push --remote ori", "origin "),
        ("bd sync --remote ori", "origin "),
        ("bd federation sync --peer peer-", "peer-west "),
        ("bd worktree remove 'feat ", "'feat worktree' "),
        ("bd formula show rel", "release-check "),
        ("bd remote show cl", "cloud-bd "),
    ] {
        expect(&registry, &env, line, candidate);
    }

    // Verify descriptions from comp-json-items are attached to issue candidates.
    let show_completion = registry
        .complete("bd show rcrs-1", "bd show rcrs-1".len(), &env)
        .expect("show completion");
    let show_choice = show_completion
        .choices
        .iter()
        .find(|choice| choice.value == "rcrs-19n ")
        .expect("rcrs-19n choice");
    assert_eq!(
        show_choice.description.as_deref(),
        Some("Port beads completion")
    );
    assert_eq!(show_choice.group.as_deref(), Some("issues"));

    // Verify schema_version metadata key is excluded from dict-backed completions.
    for line in ["bd recall sch", "bd config get sch", "bd kv get sch"] {
        assert!(choices(&registry, line, &env).is_empty(), "{line:?}");
    }

    // Verify status-filtered commands don't leak mismatched statuses.
    assert_eq!(choices(&registry, "bd reopen rcrs-", &env), ["rcrs-001 "]);
    assert_eq!(choices(&registry, "bd unclaim rcrs-", &env), ["rcrs-wip "]);
    assert_eq!(choices(&registry, "bd undefer rcrs-", &env), ["rcrs-def "]);

    // Directory-trust override flags must never invoke bd, while static fallback works.
    let outside_str = outside.display().to_string();
    for override_line in [
        format!("bd -C '{outside_str}' show rcrs-"),
        format!("bd '-C{outside_str}' show rcrs-"),
        format!("bd --directory '{outside_str}' show rcrs-"),
        format!("bd '--directory={outside_str}' show rcrs-"),
        format!("bd show -C '{outside_str}' rcrs-"),
        format!("bd --db '{outside_str}/beads.db' show rcrs-"),
        format!("bd '--db={outside_str}/beads.db' show rcrs-"),
        "bd --database other show rcrs-".to_owned(),
        "bd '--database=other' show rcrs-".to_owned(),
        "bd --global show rcrs-".to_owned(),
        "bd show --global rcrs-".to_owned(),
        "bd --remote prod show rcrs-".to_owned(),
        "bd '--remote=prod' show rcrs-".to_owned(),
        "bd -R prod show rcrs-".to_owned(),
        "bd -Rprod show rcrs-".to_owned(),
        "bd --remote prod dolt push --remote ori".to_owned(),
        format!("bd -C '{outside_str}' config get issue_"),
        "bd --global recall dolt-".to_owned(),
    ] {
        let _ = fs::remove_file(&marker);
        assert!(
            choices(&registry, &override_line, &env).is_empty(),
            "{override_line:?}"
        );
        assert!(
            !marker.exists(),
            "{override_line:?} should not invoke bd across override boundary"
        );
    }
    // Static options and subcommands still complete even when an override flag is active.
    expect(
        &registry,
        &env,
        &format!("bd -C '{outside_str}' create --type f"),
        "feature ",
    );
    expect(&registry, &env, "bd --global dolt r", "remote ");
    assert!(!marker.exists());
}
