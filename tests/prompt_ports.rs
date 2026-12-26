use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("rcrs-prompt-ports-{name}-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        Self(directory.canonicalize().unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn preview(directory: &Path, dialect: &str, source: &str) -> String {
    let mut shell = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["-i", "--structured-data", "--dialect", dialect])
        .current_dir(directory)
        .env(
            "PATH",
            std::env::join_paths([directory, Path::new("/usr/bin"), Path::new("/bin")]).unwrap(),
        )
        .env("HOME", directory)
        .env("USER", "lea")
        .env("XDG_CONFIG_HOME", directory)
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    shell
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let output = shell.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\x1b[0m", "")
}

#[test]
fn bundled_ports_restore_clock_git_layout_and_vi_badges() {
    let fixture = Fixture::new("bundled");
    fs::create_dir(fixture.0.join(".git")).unwrap();
    fs::write(
        fixture.0.join(".git/HEAD"),
        "ref: refs/heads/shared-git-branch\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let git = fixture.0.join("git");
    fs::write(&git, "#!/bin/sh\nprintf invoked > lookups\n").unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
    let scenario = "
        ifs=':'
        fn git {
            printf x >> lookups
            echo '# branch.head shared-git-branch'
            echo '1 M. staged-change'
            echo '? untracked-change'
        }
        # Keep the right-hand clock visible in the fixed-width preview.
        fn _rcrs-theme-host { /usr/bin/printf %s ci }
        false
        theme preview atomic || exit 1
        theme preview avit || exit 1
        rcrs_keymap=vi
        theme preview bobthefish || exit 1
        theme preview workbench || exit 1
        echo $ifs
    ";
    for dialect in ["plan9port", "rakitzis"] {
        let output = preview(&fixture.0, dialect, scenario);
        let mut lines = output.lines();
        let atomic = lines.next().unwrap();
        assert!(atomic.starts_with("primary: ┌─[✗]─"), "{output}");
        let (_, clock) = atomic
            .rsplit_once(" - ")
            .unwrap_or_else(|| panic!("missing clock: {atomic}"));
        let (hour, minute) = clock.split_once(':').unwrap();
        assert!(
            [hour, minute]
                .into_iter()
                .all(|part| { part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_digit()) })
        );
        let avit = lines
            .find(|line| line.contains("shared-git-branch"))
            .unwrap();
        assert!(avit.contains("shared-git-branch"), "{output}");
        assert!(!avit.contains("shared-git-branch ✗"), "{output}");
        assert!(!avit.contains("shared-git-branch ✔"), "{output}");
        assert!(!avit.contains("✚1 ◒1"), "{output}");
        let bobthefish = lines.find(|line| line.contains(" I ")).unwrap();
        assert!(bobthefish.contains(" I >"), "{output}");
        assert!(bobthefish.contains(" ± shared-git-branch "), "{output}");
        assert!(output.contains("git:shared-git-branch"), "{output}");
        assert_eq!(lines.last(), Some(":"), "{output}");
        assert!(!fixture.0.join("lookups").exists(), "theme invoked Git");
    }
}

#[test]
fn starship_theme_renders_external_prompt_and_falls_back_on_failure() {
    let fixture = Fixture::new("starship");
    let renderer = fixture.0.join("starship");
    fs::write(&renderer, "#!/bin/sh\ncase \"$2\" in\n--right) printf 'right' ;;\n--continuation) printf 'more> ' ;;\n*) printf '\\033[38;2;10;20;30mRust \\033[0m\\nnext> ' ;;\nesac\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&renderer, fs::Permissions::from_mode(0o755)).unwrap();
    let source = format!(
        "path=({0} /usr/bin /bin)\ntheme use starship\ntheme preview starship\n",
        fixture.0.display(),
    );
    let output = preview(&fixture.0, "plan9port", &source);
    assert!(output.contains("primary: Rust \nnext> "), "{output}");
    assert!(output.contains("right"), "{output}");
    assert!(output.contains("continuation: more> "), "{output}");

    fs::remove_file(renderer).unwrap();
    let output = preview(&fixture.0, "plan9port", &source);
    assert!(output.contains("primary: "), "{output}");
    assert!(!output.contains("Rust "), "{output}");
}

#[test]
fn starship_tracks_directory_changes_and_preserves_valid_logical_paths() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let fixture = Fixture::new("starship-cwd");
    let subdir = fixture.0.join("subdir");
    let alias = fixture.0.join("alias");
    fs::create_dir(&subdir).unwrap();
    symlink(&subdir, &alias).unwrap();
    let renderer = fixture.0.join("starship");
    fs::write(
        &renderer,
        r#"#!/bin/sh
[ "$2" = --right ] && exit 0
[ "$2" = --continuation ] && exit 0
while [ "$#" -gt 1 ]; do
    if [ "$1" = --logical-path ]; then basename "$2"; exit; fi
    shift
done
printf missing-path
"#,
    )
    .unwrap();
    fs::set_permissions(renderer, fs::Permissions::from_mode(0o755)).unwrap();
    let output = preview(
        &fixture.0,
        "plan9port",
        "PWD=$HOME\ncd subdir\ntheme preview starship\nPWD=$HOME^/alias\ntheme preview starship\n",
    );
    let primary: Vec<_> = output
        .lines()
        .filter_map(|s| s.strip_prefix("primary: "))
        .collect();
    assert_eq!(primary, ["subdir", "alias"]);
}
