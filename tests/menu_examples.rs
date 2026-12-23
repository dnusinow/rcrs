use std::io::Write;
use std::process::{Command, Stdio};

fn run(example: &str, source: &str) -> String {
    let plan9port = run_in_dialect("plan9port", "% ", example, source);
    assert_eq!(run_in_dialect("rakitzis", "; ", example, source), plan9port);
    plan9port
}

fn run_in_dialect(dialect: &str, prompt: &str, example: &str, source: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([&format!("--dialect={dialect}"), "-p", "-i"])
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        child.stdin.take().unwrap(),
        ". ./examples/menus/{example}.rc\n{source}"
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .replace(prompt, "")
            .trim()
            .is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn palette_ranks_labels_and_supports_scoped_search() {
    let output = run(
        "palette",
        r#"
        items={{c0: {{label: other, description: 'line start', group: Help}}, c1: {{label: beginning-of-line, description: 'Move to the start', group: Edit}}, c2: {{label: line, description: '', group: Edit}}}}
        palette-match {{query: line, ids: {{c0, c1, c2}}, items: $items}} |> emit json
        palette-match {{query: 'start line', ids: {{c0, c1, c2}}, items: $items}} |> emit json
        palette-match {{query: bofl, ids: {{c0, c1, c2}}, items: $items}} |> emit json
        palette-match {{query: 'group:help line', ids: {{c0, c1, c2}}, items: $items}} |> emit json
    "#,
    );
    assert_eq!(
        output,
        "[\"c2\",\"c1\",\"c0\"]\n[\"c0\",\"c1\"]\n[\"c1\"]\n[\"c0\"]\n"
    );
}

#[test]
fn grid_shares_geometry_between_rendering_and_navigation() {
    let output = run(
        "grid",
        r#"
        items={{c0: {{label: Alpha}}, c1: {{label: Beta}}, c2: {{label: Gamma}}, c3: {{label: Delta}}, c4: {{label: Epsilon}}}}
        menu={{columns: 80, rows: 4, matches: {{c0, c1, c2, c3, c4}}, selected: c2, items: $items, query: '', filtering: false, event: {{kind: command, name: next}}, multiple: false}}
        grid-update $menu |> emit json
        grid-view $menu |> get {{rows, 2, 3, text}} |> emit json
        assoc columns 20 $menu |> grid-update |> emit json
        assoc {{items, c1, label}} 東京 $menu |> grid-update |> emit json
        query=words{parse json '"a\nb"'}
        assoc query $query $menu |> grid-view |> get {{rows, 1, 1, text}} |> emit json
    "#,
    );
    assert_eq!(
        output,
        "{\"action\":\"select\",\"id\":\"c4\"}\n\"> Gamma\"\n{\"action\":\"select\",\"id\":\"c3\"}\n{\"action\":\"select\",\"id\":\"c3\"}\n\"a\\nb  3/5\"\n"
    );
}

#[test]
fn details_show_the_selected_annotation_and_respect_small_terminal() {
    let output = run(
        "details",
        r#"
        menu={{rows: 3, visible: {{c0, c1}}, selected: c1, items: {{c0: {{label: --all, description: 'All files'}}, c1: {{label: --almost-all, description: 'Almost all files', annotation: 'Excludes dot and dot-dot'}}}}}}
        details-view $menu |> get {{rows, 3, 1, text}} |> emit json
        assoc rows 1 $menu |> details-view |> get {{rows, 1, 1, text}} |> emit json
    "#,
    );
    assert_eq!(output, "\"Excludes dot and dot-dot\"\n\"> --almost-all\"\n");
}

#[test]
fn finder_only_returns_an_id_from_the_supplied_matches() {
    let output = run(
        "finder",
        r#"
        fn fzf { cat >/dev/null; echo c1 }
        menu={{matches: {{c0, c1}}, query: '', items: {{c0: {{label: same}}, c1: {{label: same}}}}}}
        finder-select $menu |> emit json
        fn fzf { cat >/dev/null; echo unrelated }
        finder-select $menu |> emit json
    "#,
    );
    assert_eq!(
        output,
        "{\"action\":\"accept\",\"id\":\"c1\"}\n{\"action\":\"stay\"}\n"
    );
}
