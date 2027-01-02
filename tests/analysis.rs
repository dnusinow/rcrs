mod common;

use serde_json::Value;
use std::io::Write;
use std::process::Stdio;

fn analyze(args: &[&str], source: &[u8]) -> (i32, Value) {
    let mut child = common::rcrs_command()
        .args(args)
        .args(["--analyze", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(source).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        !output.stdout.is_empty(),
        "expected analysis JSON, got {}",
        output.status
    );
    (
        output.status.code().unwrap(),
        serde_json::from_slice(&output.stdout).unwrap(),
    )
}

#[test]
fn batch_analysis_recovers_after_invalid_command_and_indexes_partial_functions() {
    let (status, result) = analyze(&[], b"fn first { echo ok }\n)\nfn next { echo ready\n");
    assert_eq!(status, 1);
    assert_eq!(
        result["diagnostics"][0]["range"],
        serde_json::json!({"start":21,"end":22})
    );
    assert_eq!(result["diagnostics"][1]["code"], "incomplete-syntax");
    let names: Vec<_> = result["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["first", "next"]);
}

#[test]
fn batch_analysis_uses_explicit_mode_and_preserves_raw_byte_spans() {
    let (status, result) = analyze(
        &["--dialect=rakitzis"],
        b"fn \xff { echo ok }; :to json hi |> :parse json\n",
    );
    assert_eq!(status, 0);
    assert_eq!(result["dialect"], "rakitzis");
    assert_eq!(result["rc_compat"], false);
    assert_eq!(result["symbols"][0]["name"], "\\xff");
    assert_eq!(result["symbols"][0]["definition"]["start"], 3);
    let (_, classic) = analyze(&["--rc-compat"], b"echo data |> cat\n");
    assert_eq!(classic["rc_compat"], true);
}

#[test]
fn analyzing_source_never_executes_it() {
    let marker = std::env::temp_dir().join(format!("rcrs-analyze-marker-{}", std::process::id()));
    let source = format!(
        "echo hi >'{0}'; touch '{0}'; echo `{{touch '{0}'}}\n",
        marker.display()
    );
    assert_eq!(analyze(&[], source.as_bytes()).0, 0);
    assert!(!marker.exists());
}

#[test]
fn batch_analysis_exposes_the_complete_function_extent() {
    let source = "echo '😀'\r\nfn outer {\r\n    fn inner { echo ok }\r\n}\r\n";
    let (status, result) = analyze(&[], source.as_bytes());
    assert_eq!(status, 0);
    let outer = &result["symbols"][0];
    let inner = &result["symbols"][1];
    let spelling = |symbol: &Value| {
        let extent = &symbol["extent"];
        &source
            [extent["start"].as_u64().unwrap() as usize..extent["end"].as_u64().unwrap() as usize]
    };
    assert_eq!(
        spelling(outer),
        "fn outer {\r\n    fn inner { echo ok }\r\n}"
    );
    assert_eq!(spelling(inner), "fn inner { echo ok }");
}

#[test]
fn analysis_walks_result_groups_and_chained_path_components() {
    let source = b"v={fn inner { echo okay }; inner; :parse json null}; fn another { echo $v(`{fn nested { echo hidden }; nested}, ports)(2) }";
    let (status, result) = analyze(&[], source);
    assert_eq!(status, 0, "{result:?}");
    let names: Vec<_> = result["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"v"), "{result:?}");
    assert!(names.contains(&"inner"), "{result:?}");
    assert!(names.contains(&"nested"), "{result:?}");
}

#[test]
fn analysis_indexes_callable_conversion_as_a_named_function() {
    let source = b"callback=lam{ echo body }; fn callback=$callback; callback";
    for dialect in ["--dialect=plan9port", "--dialect=rakitzis"] {
        let (status, result) = analyze(&[dialect], source);
        assert_eq!(status, 0, "{result:?}");
        let symbols = result["symbols"].as_array().unwrap();
        assert_eq!(symbols.len(), 2, "{result:?}");
        assert_eq!(symbols[0]["name"], "callback");
        assert_eq!(symbols[0]["kind"], "variable");
        assert_eq!(symbols[1]["name"], "callback");
        assert_eq!(symbols[1]["kind"], "function");
    }
}

#[test]
fn native_analysis_indexes_literal_namespace_members() {
    let source =
        b"namespace project { root=local; fn build { echo $root }; build }; fn root { echo root }";
    let (status, result) = analyze(&[], source);
    assert_eq!(status, 0, "{result:?}");
    let names: Vec<_> = result["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["project:root", "project:build", "root"]);
}

#[test]
fn structured_value_advisory_lints_are_passive() {
    let source = b"import rcrs read\nread json settings.json | wc -l\n        cfg={:read json settings.json}; $cfg >/dev/null\n        :parse json 42\nif (:has? key {{key: true}}) { echo yes }\n        :read json settings.json |> :to json | cat\n        :read json settings.json |[2] cat\n        if (~ **{:has? key {{key: true}}} true) { echo yes }\n        cmd=(printf '%s'); $cmd | cat\n";
    let (status, report) = analyze(&[], source);
    assert_eq!(status, 0, "{report:?}");
    let diagnostics = report["diagnostics"].as_array().unwrap();
    let found: Vec<_> = diagnostics
        .iter()
        .map(|item| {
            let start = item["range"]["start"].as_u64().unwrap() as usize;
            let end = item["range"]["end"].as_u64().unwrap() as usize;
            (
                item["code"].as_str().unwrap(),
                item["severity"].as_str().unwrap(),
                &source[start..end],
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                "structured-command-application",
                "warning",
                b"read".as_slice()
            ),
            ("structured-command-application", "warning", b"$cfg"),
            ("unused-structured-result", "information", b":parse"),
            ("structured-boolean-as-status", "warning", b":has?"),
        ]
    );
    let (status, report) = analyze(&["--rc-compat"], b":read json settings.json | wc -l");
    assert_eq!(status, 0);
    assert_eq!(report["diagnostics"], serde_json::json!([]));
}

#[test]
fn native_syntax_analysis_roundtrip() {
    let source = "namespace proj {\n data={{items: {{'é', '😀'}}}};\n        fn collect=lam{ :to json $data(items)(2) }\n}\n        import proj collect\n v={collect}; printf '%s' **{:get items $'proj:data'}\n        if (false) { echo no } else { echo yes }\n        if (false) echo no\n if not echo yes\n";
    for dialect in ["--dialect=plan9port", "--dialect=rakitzis"] {
        let (status, report) = analyze(&[dialect], source.as_bytes());
        assert_eq!(status, 0, "{report:?}");
        let names = report["symbols"].as_array().unwrap();
        let function = names
            .iter()
            .find(|entry| entry["name"] == "proj:collect")
            .unwrap();
        let range = &function["definition"];
        let start = range["start"].as_u64().unwrap() as usize;
        let end = range["end"].as_u64().unwrap() as usize;
        assert_eq!(&source[start..end], "collect");
    }
}

#[test]
fn unfinished_double_quotes_report_incomplete_source_only_in_native_mode() {
    let source = b"echo \"one two";
    let (status, result) = analyze(&[], source);
    assert_eq!(status, 1);
    assert_eq!(result["diagnostics"][0]["code"], "incomplete-syntax");
    let (status, _) = analyze(&["--rc-compat"], source);
    assert_eq!(status, 0);
}

#[test]
fn completion_context_preserves_an_open_double_quoted_argument() {
    let source = "git commit -m \"Phase 2";
    let context =
        rcrs::core::cursor::context(source, source.len(), rcrs::core::Dialect::Plan9Port).unwrap();
    assert_eq!(context.prefix, "Phase 2");
    assert_eq!(&source[context.replace], "\"Phase 2");
    assert!(context.quoted);
}

#[test]
fn path_component_edit_respects_quote_boundaries_at_the_cursor() {
    use rcrs::core::{Dialect, cursor::path_component_edit};

    for (before, after, native, expected) in [
        (r#"cat /a/"foo""#, "", false, "cat /a/"),
        (r#"cat "/a/foo""#, r#""tail""#, true, r#"cat "/a/tail""#),
        (
            r#"cat "/a/foo"bar"#,
            r#""tail""#,
            true,
            r#"cat "/a/"^"tail""#,
        ),
        (r#"cat "/a/"bar"#, r#""tail""#, true, r#"cat "/a/"^"tail""#),
    ] {
        let mut source = format!("{before}{after}");
        let (range, replacement) =
            path_component_edit(&source, before.len(), Dialect::Plan9Port, native).unwrap();
        source.replace_range(range, &replacement);
        assert_eq!(source, expected);
    }
}
