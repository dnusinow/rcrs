use rcrs::core::{Dialect, syntax::check_with_data};
use std::process::Command;

#[test]
fn native_examples_in_the_readme_and_migration_guide() {
    for (path, document) in [
        ("README.md", include_str!("../README.md")),
        (
            "docs/native-language-migration.md",
            include_str!("../docs/native-language-migration.md"),
        ),
    ] {
        let mut lines = document.lines().enumerate().peekable();
        let mut checked = 0;
        while let Some((opening, line)) = lines.next() {
            if line != "```rc" {
                continue;
            }
            let location = format!("{path}:{}", opening + 2);
            let source = fenced_body(&mut lines, &location);
            check_with_data(source.as_bytes(), Dialect::Plan9Port, true)
                .unwrap_or_else(|error| panic!("{location}: {error}"));
            checked += 1;

            // An adjacent expected-output block opts a self-contained example into execution.
            while lines.next_if(|(_, line)| line.is_empty()).is_some() {}
            if lines
                .next_if(|(_, line)| *line == "Expected output")
                .is_none()
            {
                continue;
            }
            assert_eq!(
                lines
                    .find(|(_, line)| !line.is_empty())
                    .map(|(_, line)| line),
                Some("```text"),
                "{location}"
            );
            let expected = fenced_body(&mut lines, &location);
            let result = Command::new(env!("CARGO_BIN_EXE_rcrs"))
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .args(["--clean", "-c", &source])
                .output()
                .unwrap();
            assert!(
                result.status.success() && result.stderr.is_empty(),
                "{location}: {result:?}"
            );
            assert_eq!(result.stdout, expected.as_bytes(), "{location}");
        }
        assert!(checked > 0, "no rc examples found in {path}");
    }
}

fn fenced_body<'a>(lines: &mut impl Iterator<Item = (usize, &'a str)>, location: &str) -> String {
    let mut body = String::new();
    for (_, line) in lines {
        if line == "```" {
            return body;
        }
        body.push_str(line);
        body.push('\n');
    }
    panic!("unclosed code fence near {location}");
}
