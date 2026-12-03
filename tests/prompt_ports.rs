use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("rcrs-prompt-ports-{}", std::process::id()));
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
    let fixture = Fixture::new();
    let scenario = "
        ifs=':'
        fn git {
            printf x >> lookups
            echo '# branch.head shared-git-branch'
            echo '1 M. staged-change'
            echo '? untracked-change'
        }
        false
        theme preview atomic
        theme preview avit
        rcrs_keymap=vi
        theme preview bobthefish
        echo $ifs
    ";
    for dialect in ["plan9port", "rakitzis"] {
        let output = preview(&fixture.0, dialect, scenario);
        let mut lines = output.lines();
        let atomic = lines.next().unwrap();
        assert!(atomic.starts_with("primary: ┌─[✗]─"), "{output}");
        let (_, clock) = atomic.rsplit_once(" - ").expect("Atomic's clock");
        let (hour, minute) = clock.split_once(':').unwrap();
        assert!(
            [hour, minute]
                .into_iter()
                .all(|part| { part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_digit()) })
        );
        let avit = lines
            .find(|line| line.contains("shared-git-branch"))
            .unwrap();
        assert!(avit.contains("shared-git-branch ✗"), "{output}");
        assert!(avit.contains("✚1 ◒1"), "{output}");
        let bobthefish = lines.find(|line| line.contains(" I ")).unwrap();
        assert!(bobthefish.contains(" I >"), "{output}");
        assert!(bobthefish.contains(" ± shared-git-branch "), "{output}");
        assert_eq!(lines.last(), Some(":"), "{output}");
        assert_eq!(
            fs::read(fixture.0.join("lookups")).unwrap(),
            b"xxx",
            "each programmable prompt queries Git once, including Avit's two slots"
        );
        fs::remove_file(fixture.0.join("lookups")).unwrap();
    }
}
