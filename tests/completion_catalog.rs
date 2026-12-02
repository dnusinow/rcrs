use rcrs::completion::{Environment, Registry};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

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
            ..Environment::default()
        }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn choices(registry: &Registry, line: &str, env: &Environment) -> Vec<String> {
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
    let registry = Registry::default();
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
