use std::process::{Command, Output};

fn shell(source: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "--dialect=plan9port", "-c", source])
        .output()
        .unwrap()
}

#[test]
fn nesting_preserves_lists_and_dictionaries_with_ordinary_assignment() {
    let output = shell(
        r#"files=('one file' 'two files')
args=(-v $files)
cfg={{args: {{$args}}, outer: {{items: {{a, {{b, c}}, d}}}}}}
copy=$cfg
emit json $copy"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        br#"{"args":["-v","one file","two files"],"outer":{"items":["a",["b","c"],"d"]}}
"#,
    );
}

#[test]
fn filters_projects_and_emits_native_data() {
    let output = shell(
        r#"fn show {
    printf '<%s>\n' words{get {{1, name}} $1}
    emit $1
}
parse json '{"items":[{"name":"two words","active":true},{"name":"skip","active":false}]}' |> get items |> filter lam{ get active $1 } |> show"#,
    );
    assert!(output.status.success(), "{output:?}");
    let split = output
        .stdout
        .iter()
        .position(|&byte| byte == b'\n')
        .unwrap();
    let (shown, document) = output.stdout.split_at(split);
    assert_eq!(shown, b"<two words>");
    let selected = rcrs::data::parse("rcrs", document).unwrap();
    assert_eq!(
        selected,
        rcrs::data::parse("json", br#"[{"name":"two words","active":true}]"#).unwrap()
    );
}

#[test]
fn successful_typed_calls_may_be_unused_in_scripts() {
    let output = shell("parse json 'null'");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());

    let output = shell("parse json false; parse json null; printf ok");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"ok");
    assert!(output.stderr.is_empty());
}

#[test]
fn emit_defaults_to_native_format_and_supports_stdout_capture() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--dialect", dialect, "-c"])
            .arg(
                "foo={{a, b, c}}\n\
                 foostring=`{emit $foo}\n\
                 printf '<%s>\\n' $foostring\n\
                 emit json $foo | cat\n\
                 phrase={{'two words'}}\n\
                 ifs='' { foostring=`{emit $phrase} }\n\
                 printf '<%s>\\n' $foostring",
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            b"<#>\n<rcrs-data-format:>\n<2>\n<{{'a',>\n<'b',>\n<'c'}}>\n[\"a\",\"b\",\"c\"]\n<# rcrs-data-format: 2\n{{'two words'}}\n>\n"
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
fn flat_word_lists_and_callables_run_as_commands_in_byte_pipes() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--dialect", dialect, "-c"])
            .arg(
                r#"command=(printf '%s\n' hello)
$command there | cat
(printf '%s\n' inline) | cat
fn say { echo callable }
$say | cat
doc={{answer: '42'}}
emit $doc | cat"#,
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            b"hello\nthere\ninline\ncallable\n# rcrs-data-format: 2\n{{'answer': '42'}}\n"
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
base=(-- segment primary text value 'shell ')
extras=(
    -- segment primary function name banner arg 'two words' arg ''
    -- segment continuation text value 'continue> '
)
theme define composed $base $extras
layout={{
    {{kind: text, value: 'shell '}},
    {{kind: function, name: banner, args: {{'two words', ''}}}},
    {{slot: continuation, kind: text, value: 'continue> '}}
}}
theme define nested $layout
theme preview flat
theme preview composed
theme preview nested
"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let expected = "primary: shell two words|\ncontinuation: continue> \nright: \n";
    assert_eq!(stdout, expected.repeat(3));
}

#[test]
fn higher_order_operations_use_named_and_anonymous_callables() {
    let output = shell(
        r#"fn score { get score $1 }
fn scores { map $score $1 |> emit json }
fn group { group-by lam{ get team $1 } $1 |> keys |> emit json }
fn copies { reduce lam{ conj $1 $2 } {{}} $1 |> emit json }
fn revise { update $1 {{1, team}} lam{ yield z } |> get {{1, team}} |> emit json }
fn items { parse json '[{"team":"b","score":1e27},{"team":"a","score":-2},{"team":"a","score":1.25}]' }
items |> sort-by $score |> group
items |> sort-by $score |> scores
items |> sort-by $score |> copies
items |> revise"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        br#"["a","b"]
[-2,1.25,1e27]
[{"team":"a","score":-2},{"team":"a","score":1.25},{"team":"b","score":1e27}]
"z"
"#,
    );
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
        .write_all(b"value={{x:}}\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("expected word"),
        "{output:?}"
    );
}

#[test]
fn structured_data_is_enabled_without_a_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .env_remove("RCRS_COMPAT")
        .args([
            "-c",
            "cfg={{files: {{a, b, c}}}}; echo words{get files $cfg}",
        ])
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
        r#"foo={{a, b, c}}
data test 'has?' a $foo || exit 1
data test 'has?' d $foo && exit 2
data test 'has?' {{2}} $foo || exit 3
fn has-nullable { 'has?' nullable $1 }
fn check-null { parse json '{"nullable":null}' |> has-nullable }
data test check-null || exit 4
item={{name: sam, nullable: word}}
fn updated { assoc name lee $item |> update-name }
fn update-name { update $1 name lam{ yield 'two words' } }
updated |> dissoc nullable |> emit json
printf '<%s>\n' words{get name $item} words{get {{2}} $foo}
get {{2}} $foo |> emit json
get 2 {{2: 'key, not an index'}} |> emit json"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        br#"{"name":"two words"}
<sam>
<b>
"b"
"key, not an index"
"#,
    );
}

#[test]
fn get_takes_the_value_last_even_with_a_default() {
    let output = shell(
        r#"fn cfg { parse json '{"server":{"port":443},"cert":null}' }
cfg |> get {{server, port}} |> emit
cfg |> get absent 'backup' |> emit
cfg |> get cert 'backup' |> emit"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"# rcrs-data-format: 2\n443\n# rcrs-data-format: 2\n'backup'\n# rcrs-data-format: 2\nnull\n");
}

#[test]
fn preserves_empty_and_singleton_shapes() {
    let output = shell(
        r#"word=hello
singleton=(hello)
empty=''
none=()
doc={{word: $word, singleton: $singleton, empty: $empty, none: {{$none}}, mapping: {{:}}}}
emit json $doc"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        br#"{"word":"hello","singleton":"hello","empty":"","none":[],"mapping":{}}
"#,
    );
}

#[test]
fn nested_values_reach_functions_and_loop_bindings_whole() {
    let output = shell(
        r#"fn show { emit json $1 }
rows={{{{a}}, {{b, c}}}}
show $rows
show $rows(1)
show {{$rows(1-2)}}
for (row in $rows) show $row
echo $#rows"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        br#"[["a"],["b","c"]]
["a"]
[["a"],["b","c"]]
["a"]
["b","c"]
2
"#,
    );
}

#[test]
fn ordinary_sequences_project_at_external_argv_boundary() {
    let output = shell("files=(one two); args=(-v $files); /usr/bin/printf '<%s>\\n' $args");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"<-v>\n<one>\n<two>\n");

    let output = shell("args=(first {{inside: yes}}); /usr/bin/printf 'unexpected\\n' $_args");
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn flat_lists_still_expand_in_here_documents() {
    let output = shell(
        "names=(alpha beta)\n_hidden=(yes (no))\ncat <<EOF\nnames=$names\nhidden=$___hidden\nEOF",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"names=alpha beta\nhidden=yes no\n");
}

#[test]
fn recursive_splicing_preserves_empty_literal_and_non_utf8_words() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let filename = OsString::from_vec(b"non-utf8-\xff file".to_vec());
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "-c"])
        .arg(
            r#"files=('two words' $1 ())
args=(-v $files ('' '*' (last)))
flat=$_args
/usr/bin/printf '<%s>\n' $flat
placed=(before $_files after)
/usr/bin/printf '[%s]\n' $placed"#,
        )
        .arg(filename)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        b"<-v>\n<two words>\n<non-utf8-\xff file>\n<>\n<*>\n<last>\n[before]\n[two words]\n[non-utf8-\xff file]\n[after]\n",
    );
}

#[test]
fn leading_underscore_parity_matches_quoted_variable_names() {
    let output = shell(
        r#"_hiddenvar={{a, {{b, c}}}}
__hiddenvar={{d, {{e, f}}}}
emit json $__hiddenvar
emit json $'_hiddenvar'
emit json $____hiddenvar
/usr/bin/printf '<%s>\n' $___hiddenvar
/usr/bin/printf '<%s>\n' $_'_hiddenvar'
/usr/bin/printf '<%s>\n' $_____hiddenvar
/usr/bin/printf '<%s>\n' $"_hiddenvar"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        br#"["a",["b","c"]]
["a",["b","c"]]
["d",["e","f"]]
<a>
<b>
<c>
<a>
<b>
<c>
<d>
<e>
<f>
<a b c>
"#,
    );

    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args([
                "--rc-compat",
                "--dialect",
                dialect,
                "-c",
                "_files=(a (b c)); __files=two; echo $_files; echo $__files; {{echo groups}}",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"a b c\ntwo\ngroups\n");
    }
}

#[test]
fn native_output_uses_new_delimiters_and_keeps_scalar_types() {
    let output = shell(
        r#"parse json '[{"name":"80","value":80,"active":true,"none":null}]' |> emit
parse rcrs '{{{{name: "a", value: 80, active: true, none: null}},}}' |> emit json"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        br#"# rcrs-data-format: 2
{{{{'name': '80', 'value': 80, 'active': true, 'none': null}}}}
[{"name":"\"a\"","value":80,"active":true,"none":null}]
"#,
    );
}

#[test]
fn data_pipe_stops_when_a_stage_fails_or_returns_no_value() {
    let failed = shell("false |> echo unexpected");
    assert!(!failed.status.success(), "{failed:?}");
    assert!(failed.stdout.is_empty(), "{failed:?}");

    let no_value = shell("echo ordinary-stdout |> echo unexpected");
    assert!(!no_value.status.success(), "{no_value:?}");
    assert_eq!(no_value.stdout, b"ordinary-stdout\n");
    assert!(
        String::from_utf8_lossy(&no_value.stderr).contains("no structured value"),
        "{no_value:?}"
    );

    let typed = shell("{ parse json false |> emit json } | cat");
    assert!(typed.status.success(), "{typed:?}");
    assert_eq!(typed.stdout, b"false\n");
}

#[test]
fn an_empty_data_pipe_stage_does_not_run_its_incoming_value() {
    for variable in ["missing", "empty"] {
        let output = shell(&format!(
            "fn marker {{ echo unexpected }}; empty=(); parse json '\"marker\"' |> ${variable}"
        ));
        assert!(!output.status.success(), "{variable}: {output:?}");
        assert!(output.stdout.is_empty(), "{variable}: {output:?}");
    }
}

#[test]
fn structured_dialects_accept_else_loop_control_and_status_return() {
    let source = r#"
        if (false) { echo wrong } else { echo 'else' }
        if (false) { echo wrong }; if not { echo if-not }
        fn find {
            for (item in skip found wrong) {
                if (~ $item skip) continue
                echo $item
                break
            }
            return 7
            echo wrong
        }
        find || echo $status
        fn forward { false | true; return $status; echo wrong }
        forward || echo forwarded
        output=`{exit 9}
        echo $bqstatus
    "#;
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--structured-data", "--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout, b"else\nif-not\nfound\n7\nforwarded\n9\n",
            "{dialect}"
        );
    }
}

#[test]
fn retired_substitution_and_redirection_are_available_in_classic_rakitzis() {
    for source in ["value=`pwd", "cat <<< hi"] {
        for dialect in ["plan9port", "rakitzis"] {
            let native = Command::new(env!("CARGO_BIN_EXE_rcrs"))
                .args(["--structured-data", "--dialect", dialect, "-c", source])
                .output()
                .unwrap();
            assert!(!native.status.success(), "{dialect}: {source}");
        }
        let classic = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--rc-compat", "--dialect=rakitzis", "-c", source])
            .output()
            .unwrap();
        assert!(classic.status.success(), "{source}: {classic:?}");
    }
}

#[test]
fn explicit_backquotes_preserve_nul_records_and_scoped_separators() {
    let source = r#"
printf '<%s>' ``$nul{printf 'a b\000x\ny\000*\000a b\000'}
printf '[%s]' `{printf 'a\r\nb'}
ifs=$nl {
    printf '{%s}' ``$defaultifs{printf 'c d\r\ne'}
    printf '(%s)' `{printf 'f g\nh'}
}
sep=$nul
ifs=$sep printf '<%s>' `{/usr/bin/printf 'external\000record'}
"#;
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("ifs")
            .env_remove("RCRS_COMPAT")
            .args(["--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            b"<a b><x\ny><*><a b>[a][b]{c}{d}{e}(f g)(h)<external><record>"
        );
    }
}

#[test]
fn checked_backquotes_skip_consumers_and_recover() {
    let source = r#"
root=previous
root=`{echo plausible; exit 7} || echo $bqstatus
echo $root
echo words{vector `{exit 7}} || echo $status
echo `{exit 7} `{echo unexpected >[1=2]} || echo $status
vector `{exit 7} |> emit json || echo $status
echo `{printf 'a\000b'} || echo $status
set -o rc-substitution
echo `{echo legacy; exit 7}
set +o rc-substitution
echo `{echo unexpected; exit 7} || echo $status
"#;
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"7\nprevious\n7\n7\n7\n2\nlegacy\n7\n");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("NUL") && !stderr.contains("unexpected\n"),
            "{stderr}"
        );
    }
}

#[test]
fn substitution_compatibility_keeps_classic_defaults_and_preserves_native_ifs() {
    let binary = env!("CARGO_BIN_EXE_rcrs");
    for dialect in ["plan9port", "rakitzis"] {
        let classic = Command::new(binary)
            .env_remove("ifs")
            .args([
                "--rc-compat",
                "--dialect",
                dialect,
                "-c",
                "printf '<%s>' `{printf 'a\\r\\nb'}; echo `{echo classic; exit 7}",
            ])
            .output()
            .unwrap();
        assert!(classic.status.success(), "{dialect}: {classic:?}");
        assert_eq!(classic.stdout, b"<a\r><b>classic\n");
        let native = Command::new(binary)
            .env("ifs", ":")
            .env("defaultifs", ":")
            .args([
                "--structured-data",
                "--dialect",
                dialect,
                "-c",
                "printf '<%s>' `{printf 'a b:c'}; printf '<%s>' ``$defaultifs{printf 'a b:c'}",
            ])
            .output()
            .unwrap();
        assert!(native.status.success(), "{dialect}: {native:?}");
        assert_eq!(native.stdout, b"<a b><c><a><b:c>");
        for source in [
            "nl=x",
            "for (cr in x) true",
            "fn tab { true }",
            "printf %s $nul",
        ] {
            let rejected = Command::new(binary)
                .args(["--structured-data", "--dialect", dialect, "-c", source])
                .output()
                .unwrap();
            assert!(
                !rejected.status.success(),
                "{dialect}: {source}: {rejected:?}"
            );
        }
    }
}

#[test]
fn checked_backquotes_honor_errexit_and_nested_recovery() {
    let source = r#"
flag e +
fn lookup_value { vector `{exit 7} }
echo words{lookup_value} || echo $status
if (echo `{exit 7}) echo unexpected
! echo `{exit 7}
echo `` ({{invalid: selector}}) {echo unexpected >[1=2]} || echo $status
echo `{exit 9}
echo unexpected
"#;
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--structured-data", "--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(9), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"7\n2\n");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("separator") && !stderr.contains("unexpected"),
            "{stderr}"
        );
    }
}

#[test]
fn prompt_runs_automatically_only_in_classic_rakitzis() {
    use std::io::Write;
    use std::process::Stdio;

    for (mode, expected) in [
        ("--structured-data", b"manually\nran\n".as_slice()),
        ("--rc-compat", b"ran\nmanually\nran\nran\n"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args([mode, "--dialect=rakitzis", "-i"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"fn prompt { echo ran }\necho manually; prompt\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{mode}: {output:?}");
        assert_eq!(output.stdout, expected, "{mode}");
    }
}

#[test]
fn emit_pretty_formats_native_data_and_can_be_read_back() {
    let output =
        shell("parse rcrs '{{list: {{1, true, ''a''''b''}}, empty: {{:}}}}' |> emit --pretty");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        b"# rcrs-data-format: 2\n{{\n  'list': {{\n    1,\n    true,\n    'a''b'\n  }},\n  'empty': {{:}}\n}}\n"
    );
    let data = rcrs::data::parse("rcrs", &output.stdout).unwrap();
    assert_eq!(
        rcrs::data::encode("rcrs", &data).unwrap(),
        "{{'list': {{1, true, 'a''b'}}, 'empty': {{:}}}}"
    );
}

#[test]
fn ordinary_slots_and_structured_identity() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--structured-data", "--dialect", dialect, "-c"])
            .arg(
                r#"
fn show { printf '%s %s\n' $#* $#1 }
files=('one file' 'two files')
show $files
show (-v $files)
show (a (b c) d)
show {{one, {{two, three}}}}
show {{}}
show {{:}}
fn forward { show $* }
forward -v {{key: value}}
v={{one, {{two, three}}}}
args=($v)
show $args
show ()
show ''
fn dump { /usr/bin/printf '<%s>\n' $* }
fn relay { dump (-v $* (last)) }
relay $1 'two words' '' '*'
"#,
            )
            .arg(OsString::from_vec(b"non-utf8-\xff file".to_vec()))
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"2 1\n3 1\n4 1\n1 2\n1 0\n1 0\n2 1\n1 2\n0 0\n1 1\n<-v>\n<non-utf8-\xff file>\n<two words>\n<>\n<*>\n<last>\n");
    }
}

#[test]
fn scalar_context_and_key_validation() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--structured-data", "--dialect", dialect, "-c"])
            .arg(
                r#"
port=443
emit json {{443, $port, '443', 4^43, true, null}}
emit json {{(443 true), 17}}
wrapped='a,b'
emit json {{$wrapped, `{printf '%s' a:b,c}}}
files=(a b)
emit json {{paths: {{$files}}}}
emit json {{1: value, 'a,b': 'https://example.org:443'}}
existing={{key: original}}
existing={{paths: $files}} || emit json $existing
a=key
existing={{key: replacement, $a: other}} || emit json $existing
existing={{paths: ()}} || emit json $existing
"#,
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"[443,\"443\",\"443\",\"443\",true,null]\n[\"443\",\"true\",17]\n[\"a,b\",\"a:b,c\"]\n{\"paths\":[\"a\",\"b\"]}\n{\"1\":\"value\",\"a,b\":\"https://example.org:443\"}\n{\"key\":\"original\"}\n{\"key\":\"original\"}\n{\"key\":\"original\"}\n");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("dictionary value must produce exactly one argument"),
            "{stderr}"
        );
        assert!(stderr.contains("duplicate dictionary key"), "{stderr}");
    }
}

#[test]
fn native_conditional_spelling_by_logical_line() {
    use std::io::Write;
    use std::process::Stdio;

    let source = "if (false) { printf wrong } else { printf a }\nif (false) { printf wrong } \\\nelse { printf b }\nif (false) { printf wrong }\nif not { printf c }\n";
    let script = std::env::temp_dir().join(format!("rcrs-conditional-{}.rc", std::process::id()));
    std::fs::write(&script, source).unwrap();
    for dialect in ["plan9port", "rakitzis"] {
        let command = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_rcrs"));
            command
                .env_remove("RCRS_COMPAT")
                .args(["--structured-data", "--dialect", dialect]);
            command
        };
        let checked = command().arg("--check").arg(&script).output().unwrap();
        assert!(checked.status.success(), "{dialect}: {checked:?}");
        assert!(checked.stdout.is_empty());
        let direct = command().args(["-c", source]).output().unwrap();
        let file = command().arg(&script).output().unwrap();
        let mut child = command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let stdin = child.wait_with_output().unwrap();
        for output in [direct, file, stdin] {
            assert!(output.status.success(), "{dialect}: {output:?}");
            assert_eq!(output.stdout, b"abc");
            assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        }
        let separate_script = script.with_extension("invalid.rc");
        std::fs::write(
            &separate_script,
            "if (false) { printf wrong }\nelse { printf incorrect }",
        )
        .unwrap();
        let separate = command()
            .arg("--check")
            .arg(&separate_script)
            .output()
            .unwrap();
        std::fs::remove_file(separate_script).unwrap();
        assert!(!separate.status.success(), "{dialect}: {separate:?}");
    }
    std::fs::remove_file(script).unwrap();
}

#[test]
fn collection_punctuation_starts_new_rc_expressions() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .env("HOME", "/task3-home")
            .args(["--structured-data", "--dialect", dialect, "-c"])
            .arg(
                r#"
emit json {{one,~}}
emit json {{one, ~}}
emit json {{k:~}}
emit json {{k: ~}}
emit json {{a,words{get label {{label:x}}}}}
emit json {{a, words{get label {{label: x}}}}}
emit json {{k:words{get label {{label:x}}}}}
emit json {{a,# ignore ' unmatched quote and }
 b}}
emit json {{a, # ignore ' unmatched quote and }
 b}}
emit json {{k:# ignore ' unmatched quote and }
 b}}
{{printf '%s\n' a,b a:b a,#}}
emit json {{``,{printf 'a,b'},one}}
emit json {{``:{printf 'a:b'},one}}
emit json {{``, {printf 'a,b'}, one}}
emit json {{``: {printf 'a:b'}, one}}
emit json {{``,{{printf a}},one}}
emit json {{``:{{printf a}},one}}
emit json {{k:``,{{printf a}},other:b}}
printf '%s\n' else else^where
if (false) { printf wrong } else { printf '%s\n' else }
if (false) printf wrong else printf '%s\n' else^where
"#,
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"[\"one\",\"/task3-home\"]\n[\"one\",\"/task3-home\"]\n{\"k\":\"/task3-home\"}\n{\"k\":\"/task3-home\"}\n[\"a\",\"x\"]\n[\"a\",\"x\"]\n{\"k\":\"x\"}\n[\"a\",\"b\"]\n[\"a\",\"b\"]\n{\"k\":\"b\"}\na,b\na:b\na,#\n[\"a\",\"b\",\"one\"]\n[\"a\",\"b\",\"one\"]\n[\"a\",\"b\",\"one\"]\n[\"a\",\"b\",\"one\"]\n[\"a\",\"one\"]\n[\"a\",\"one\"]\n{\"k\":\"a\",\"other\":\"b\"}\nelse\nelsewhere\nelse\nelsewhere\n");
    }
}
