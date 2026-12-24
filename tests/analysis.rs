use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

fn analyze(args: &[&str], source: &[u8]) -> (i32, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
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
