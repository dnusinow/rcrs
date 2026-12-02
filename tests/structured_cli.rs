use std::process::{Command, Output};

fn shell(source: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "--dialect=plan9port", "-c", source])
        .output()
        .unwrap()
}

#[test]
fn filters_projects_and_emits_native_data() {
    let output = shell(
        "tree := parse json '{\"items\":[{\"name\":\"two words\",\"active\":true},{\"name\":\"skip\",\"active\":false}]}'
items := get :[items] $tree
selected := filter :fn { get :[active] $1 } $items
first := get :[1] $selected
printf '<%s>\\n' words{get :[name] $first}
data emit rcrs $selected",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("<two words>\n:["));
    assert!(!stdout.contains("skip"));
}

#[test]
fn successful_typed_calls_still_require_a_destination_in_scripts() {
    let output = shell("parse json 'null'");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unconsumed structured value"));

    let piped = shell("parse json '[1]' | cat");
    assert!(piped.stdout.is_empty());
    assert!(String::from_utf8_lossy(&piped.stderr).contains("unconsumed structured value"));
}

#[test]
fn emit_defaults_to_native_format_and_supports_stdout_capture() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--dialect", dialect, "-c"])
            .arg(
                "foo := :[a b c]\n\
                 foostring=`{emit $foo}\n\
                 printf '<%s>\\n' $foostring\n\
                 emit json $foo | cat\n\
                 phrase := :['two words']\n\
                 foostring=``''{emit $phrase}\n\
                 printf '<%s>\\n' $foostring",
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            b"<:['a','b','c']>\n[\"a\",\"b\",\"c\"]\n<:['two words']\n>\n"
        );
    }
}

#[test]
fn both_dialects_keep_ordinary_substitution_and_literal_projection() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--structured-data", "--dialect", dialect, "-c"])
            .arg("captured=`{printf '%s\\n' before after}; printf '<%s>\\n' $captured words{vector '' 'two words' '*'}")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"<before>\n<after>\n<>\n<two words>\n<*>\n");
    }
}

#[test]
fn a_bare_value_feeds_native_text_to_a_byte_pipe() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--dialect", dialect, "-c"])
            .arg(
                "foo := :[a b]\n\
                 $foo | cat\n\
                 :{answer 42} | cat\n\
                 printf '' | $foo | cat\n\
                 fn say { echo hello }\n\
                 $say | cat",
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            b":[\x27a\x27,\x27b\x27]\n:{\x27answer\x27 42}\n:[\x27a\x27,\x27b\x27]\nhello\n"
        );
    }
}

#[test]
fn structured_and_flat_theme_layouts_render_identically() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "--dialect=plan9port", "-i"])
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
            br#"
fn banner { printf '%s|%s' $1 $2 }
theme define flat (
    -- segment primary text value 'shell '
    -- segment primary function name banner arg 'two words' arg ''
    -- segment continuation text value 'continue> '
)
layout := :[
    {kind text, value 'shell '},
    {kind function, name banner, args ['two words', '']},
    {slot continuation, kind text, value 'continue> '},
]
theme define nested $layout
theme preview flat
theme preview nested
"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let expected = "primary: shell two words|\ncontinuation: continue> \nright: \n";
    assert_eq!(stdout, expected.repeat(2));
}

#[test]
fn higher_order_operations_use_named_and_anonymous_callables() {
    let output = shell(
        r#"fn score { get :[score] $1 }
items := :[{team b, score 1e27}, {team a, score -2}, {team a, score 1.25}]
ordered := sort-by $score $items
grouped := group-by :fn { get :[team] $1 } $ordered
teams := keys $grouped
data test 'eq?' $teams :[a b] || exit 1
scores := map $score $ordered
data test 'eq?' $scores :[-2, 1.25, 1e27] || exit 2
copies := reduce :fn { conj $1 $2 } :[] $ordered
data test 'eq?' $copies $ordered || exit 3
revised := update $items :[1 team] :fn { yield z }
name := get :[1 team] $revised
data test 'eq?' $name z"#,
    );
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn invalid_interactive_data_syntax_sets_failure_status() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "--dialect=plan9port", "-i"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"value := :{x}\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing value"));
}

#[test]
fn structured_data_is_enabled_without_a_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .env_remove("RCRS_COMPAT")
        .args(["-c", "foo := :[a b c]; echo words{get :[] $foo}"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"a b c\n");
}

#[test]
fn classic_mode_keeps_separate_namespaces_in_nested_shells() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--rc-compat",
            "-c",
            "$0 -c 'fn example { echo function }; example=word; echo $example; example'",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"word\nfunction\n");
}

#[test]
fn single_selectors_and_vector_membership_need_no_path_wrapper() {
    let output = shell(
        r#"foo := :[a b c]
data test 'has?' a $foo || exit 1
data test 'has?' d $foo && exit 2
data test 'has?' :[2] $foo || exit 3
item := :{name sam, nullable null}
data test 'has?' nullable $item || exit 4
index := parse rcrs 2
name := get name $item
letter := get $index $foo
changed := assoc name lee $item
updated := update $changed name :fn { yield 'two words' }
removed := dissoc nullable $updated
data test 'has?' nullable $removed && exit 5
data test 'has?' nullable $updated || exit 6
printf '<%s>\n' words{get name $updated} words{get :[] $name} words{get :[] $letter}"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"<two words>\n<sam>\n<b>\n");
}

#[test]
fn get_takes_the_value_last_even_with_a_default() {
    let output = shell(
        r#"cfg := :{server {port 443}, cert null}
port := get :[server port] $cfg
fallback := get absent 'backup' $cfg
cert := get cert 'backup' $cfg
emit $port
emit $fallback
emit $cert"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"443\n'backup'\nnull\n");
}
