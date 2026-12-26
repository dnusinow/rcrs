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
:to json $copy"#,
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
    printf '<%s>\n' **{:get {{1, name}} $1}
    :to rcrs $1
}
:parse json '{"items":[{"name":"two words","active":true},{"name":"skip","active":false}]}' |> :get items |> :filter lam{ :get active $1 } |> show"#,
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
    let output = shell(":parse json 'null'");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());

    let output = shell(":parse json false; :parse json null; printf ok");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"ok");
    assert!(output.stderr.is_empty());
}

#[test]
fn explicit_native_format_supports_stdout_capture() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .env_remove("RCRS_COMPAT")
            .args(["--dialect", dialect, "-c"])
            .arg(
                "foo={{a, b, c}}\n\
                 foostring=`{:to rcrs $foo}\n\
                 printf '<%s>\\n' $foostring\n\
                 :to json $foo | cat\n\
                 phrase={{'two words'}}\n\
                 ifs='' { foostring=`{:to rcrs $phrase} }\n\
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
            .arg("captured=`{printf '%s\\n' before after}; printf '<%s>\\n' $captured **{:vector '' 'two words' '*'}")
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
say | cat
doc={{answer: '42'}}
:to rcrs $doc | cat"#,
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
        r#"fn score { :get score $1 }
score_ref={:ref score}
fn scores { :map $score_ref $1 |> :to json }
fn group { :group-by lam{ :get team $1 } $1 |> :keys |> :to json }
fn copies { :reduce lam{ :conj $2 $1 } {{}} $1 |> :to json }
fn revise { :update {{1, team}} lam{ yield z } $1 |> :get {{1, team}} |> :to json }
fn items { :parse json '[{"team":"b","score":1e27},{"team":"a","score":-2},{"team":"a","score":1.25}]' }
items |> :sort-by $score_ref |> group
items |> :sort-by $score_ref |> scores
items |> :sort-by $score_ref |> copies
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
        .args(["-c", "cfg={{files: {{a, b, c}}}}; echo **{:get files $cfg}"])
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
~ **{':has?' a $foo} true || exit 1
~ **{':has?' d $foo} true && exit 2
~ **{':has?' {{2}} $foo} true || exit 3
fn has-nullable { ':has?' nullable $1 }
fn check-null { :parse json '{"nullable":null}' |> has-nullable }
~ **{check-null} true || exit 4
item={{name: sam, nullable: word}}
fn updated { :assoc name lee $item |> update-name }
fn update-name { :update name lam{ yield 'two words' } $1 }
updated |> :dissoc nullable |> :to json
printf '<%s>\n' **{:get name $item} **{:get {{2}} $foo}
:get {{2}} $foo |> :to json
:get 2 {{2: 'key, not an index'}} |> :to json"#,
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
        r#"fn cfg { :parse json '{"server":{"port":443},"cert":null}' }
cfg |> :get {{server, port}} |> :to rcrs
cfg |> :get absent 'backup' |> :to rcrs
cfg |> :get cert 'backup' |> :to rcrs"#,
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
:to json $doc"#,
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
        r#"fn show { :to json $1 }
rows={{{{a}}, {{b, c}}}}
show $rows
show $rows(1)
show $rows(1-2)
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

    let output = shell("args=(first {{inside: yes}}); /usr/bin/printf '<%s>\\n' $args");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"<first>\n<inside>\n<yes>\n");
}

#[test]
fn flat_lists_still_expand_in_here_documents() {
    let output = shell(
        "names=(alpha beta)\n_hidden=(yes (no))\ncat <<EOF\nnames=$names\nhidden=$_hidden\nEOF",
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
flat=$args
/usr/bin/printf '<%s>\n' $flat
placed=(before $files after)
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
fn leading_underscores_match_quoted_variable_names() {
    let output = shell(
        r#"_hiddenvar={{a, {{b, c}}}}
__hiddenvar={{d, {{e, f}}}}
:to json $_hiddenvar
:to json $'_hiddenvar'
:to json $__hiddenvar
/usr/bin/printf '<%s>\n' **{$_hiddenvar}
/usr/bin/printf '<%s>\n' **{ $'_hiddenvar' }
/usr/bin/printf '<%s>\n' **{ $__hiddenvar }
/usr/bin/printf '<%s>\n' $"_hiddenvar"#,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"[\"a\",[\"b\",\"c\"]]\n[\"a\",[\"b\",\"c\"]]\n[\"d\",[\"e\",\"f\"]]\n<a>\n<b>\n<c>\n<a>\n<b>\n<c>\n<d>\n<e>\n<f>\n<a b c>\n");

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
        r#":parse json '[{"name":"80","value":80,"active":true,"none":null}]' |> :to rcrs
:parse rcrs '{{{{name: "a", value: 80, active: true, none: null}},}}' |> :to json"#,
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

    let typed = shell("{ :parse json false |> :to json } | cat");
    assert!(typed.status.success(), "{typed:?}");
    assert_eq!(typed.stdout, b"false\n");
}

#[test]
fn an_empty_data_pipe_stage_does_not_run_its_incoming_value() {
    for variable in ["missing", "empty"] {
        let output = shell(&format!(
            "fn marker {{ echo unexpected }}; empty=(); :parse json '\"marker\"' |> ${variable}"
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
fn native_double_backquotes_are_rejected_with_migration_diagnostic() {
    let binary = env!("CARGO_BIN_EXE_rcrs");
    for dialect in ["plan9port", "rakitzis"] {
        for source in [
            "echo ``$nl{echo hi}",
            "echo ``''{echo hi}",
            "echo ``$nul{printf 'a\\000b'}",
        ] {
            for args in [
                vec!["--dialect", dialect, "-c", source],
                vec!["--dialect", dialect, "--check", "-"],
                vec!["--dialect", dialect, "--analyze", "-"],
                vec!["--dialect", dialect, "--format", "-"],
            ] {
                let mut child = Command::new(binary)
                    .env_remove("RCRS_COMPAT")
                    .args(&args)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
                if args.last() == Some(&"-") {
                    use std::io::Write;
                    child
                        .stdin
                        .take()
                        .unwrap()
                        .write_all(source.as_bytes())
                        .unwrap();
                }
                let output = child.wait_with_output().unwrap();
                let combined = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if args.contains(&"--analyze") {
                    assert!(
                        combined.contains("--rc-compat") && combined.contains("ifs="),
                        "{dialect} {args:?} {source}: {combined}"
                    );
                } else {
                    assert!(
                        !output.status.success(),
                        "{dialect} {args:?} {source}: {output:?}"
                    );
                    assert!(
                        combined.contains("--rc-compat") && combined.contains("ifs="),
                        "{dialect} {args:?} {source}: {combined}"
                    );
                }
            }
        }

        let classic = Command::new(binary)
            .env_remove("ifs")
            .args([
                "--rc-compat",
                "--dialect",
                dialect,
                "-c",
                "nl='\n'; printf '<%s>' ``$nl{printf 'a b\\nc'}",
            ])
            .output()
            .unwrap();
        assert!(classic.status.success(), "{dialect}: {classic:?}");
        assert_eq!(classic.stdout, b"<a b><c>");
    }

    // Review Focus #1: legacy profile migration still parses surrounding
    // pre-v2 native executable code containing double backquotes.
    let dir = std::env::temp_dir().join(format!(
        "rcrs-migrate-double-bq-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let profile = dir.join("rc");
    std::fs::write(
        &profile,
        "config preferences {{ editor.keymap vi }}\nfn my_helper { x=``$nl{echo ok}; echo $x }\n",
    )
    .unwrap();
    let migrated = Command::new(binary)
        .args(["--migrate-profile", profile.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(migrated.status.success(), "{migrated:?}");
    let out = String::from_utf8_lossy(&migrated.stdout);
    assert!(out.contains("editor.keymap: vi"), "{out}");
    assert!(out.contains("x=``$nl{echo ok}"), "{out}");
}

#[test]
fn explicit_backquotes_preserve_nul_records_and_scoped_separators() {
    let source = r#"
ifs=$nul {
    printf '<%s>' `{printf 'a b\000x\ny\000*\000a b\000'}
}
printf '[%s]' `{printf 'a\r\nb'}
ifs=$nl {
    ifs=$defaultifs {
        printf '{%s}' `{printf 'c d\r\ne'}
    }
    printf '(%s)' `{printf 'f g\nh'}
}
ifs='' {
    whole=`{printf 'a b\n\n'}
    printf '|%s|' $whole
}
sep=$nul
ifs=$sep {
    printf '<%s>' `{/usr/bin/printf 'external\000record'}
}
ifs=$nl {
    bad=`{echo plausible; exit 7} || echo 'err:'^$bqstatus
}
printf 'after:%s' `{printf 'x y'}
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
            b"<a b><x\ny><*><a b>[a][b]{c}{d}{e}(f g)(h)|a b\n\n|<external><record>err:7\nafter:xafter:y"
        );
    }
}

#[test]
fn checked_backquotes_skip_consumers_and_recover() {
    let source = r#"
root=previous
root=`{echo plausible; exit 7} || echo $bqstatus
echo $root
echo **{:vector `{exit 7}} || echo $status
echo `{exit 7} `{echo unexpected >[1=2]} || echo $status
:vector `{exit 7} |> :to json || echo $status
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
            stderr.contains("NUL")
                && stderr.contains("ifs=$nul")
                && !stderr.contains("``$nul")
                && !stderr.contains("unexpected\n"),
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
                "printf '<%s>' `{printf 'a b:c'}; ifs=$defaultifs { printf '<%s>' `{printf 'a b:c'} }",
            ])
            .output()
            .unwrap();
        assert!(native.status.success(), "{dialect}: {native:?}");
        assert_eq!(native.stdout, b"<a b><c><a><b:c>");
        let independent = Command::new(binary)
            .args([
                "--structured-data",
                "--dialect",
                dialect,
                "-c",
                "fn tab { printf name }; tab; printf %s $tab",
            ])
            .output()
            .unwrap();
        assert!(independent.status.success(), "{dialect}: {independent:?}");
        assert_eq!(independent.stdout, b"name\t");
        for source in ["nl=x", "for (cr in x) true", "tab=x", "printf %s $nul"] {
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
fn lookup_value { :vector `{exit 7} }
echo **{lookup_value} || echo $status
if (echo `{exit 7}) echo unexpected
! echo `{exit 7}
ifs=$nl { echo `{printf 'a\000b'} } || echo $status
printf '[%s]' `{printf 'restored ifs'}
echo `{exit 9}
echo unexpected
"#;
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--structured-data", "--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(9), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"7\n2\n[restored][ifs]");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("ifs=$nul") && !stderr.contains("unexpected"),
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
fn to_pretty_formats_native_data_and_can_be_read_back() {
    let output =
        shell(":parse rcrs '{{list: {{1, true, ''a''''b''}}, empty: {{:}}}}' |> :to --pretty rcrs");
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
:to json {{443, $port, '443', 4^43, true, null}}
:to json {{(443 true), 17}}
wrapped='a,b'
:to json {{$wrapped, `{printf '%s' a:b,c}}}
files=(a b)
:to json {{paths: {{$files}}}}
:to json {{1: value, 'a,b': 'https://example.org:443'}}
existing={{key: original}}
existing={{paths: $files}} || :to json $existing
a=key
existing={{key: replacement, $a: other}} || :to json $existing
existing={{paths: ()}} || :to json $existing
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
:to json {{one,~}}
:to json {{one, ~}}
:to json {{k:~}}
:to json {{k: ~}}
:to json {{a,**{:get label {{label:x}}}}}
:to json {{a, **{:get label {{label: x}}}}}
:to json {{k:**{:get label {{label:x}}}}}
:to json {{a,# ignore ' unmatched quote and }
 b}}
:to json {{a, # ignore ' unmatched quote and }
 b}}
:to json {{k:# ignore ' unmatched quote and }
 b}}
{{printf '%s\n' a,b a:b a,#}}
ifs=, { :to json {{`{printf 'a,b'},one}} }
ifs=: { :to json {{`{printf 'a:b'},one}} }
printf '%s\n' else else^where
if (false) { printf wrong } else { printf '%s\n' else }
if (false) printf wrong else printf '%s\n' else^where
"#,
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"[\"one\",\"/task3-home\"]\n[\"one\",\"/task3-home\"]\n{\"k\":\"/task3-home\"}\n{\"k\":\"/task3-home\"}\n[\"a\",\"x\"]\n[\"a\",\"x\"]\n{\"k\":\"x\"}\n[\"a\",\"b\"]\n[\"a\",\"b\"]\n{\"k\":\"b\"}\na,b\na:b\na,#\n[\"a\",\"b\",\"one\"]\n[\"a\",\"b\",\"one\"]\nelse\nelsewhere\nelse\nelsewhere\n");
    }
}

#[test]
fn unpack_preserves_nested_slots_and_iteration_depth() {
    let source = r#"
fn f { echo $#*; :to json {{$*}} }
v={{one, {{two, three}}}}
f $v
f *{$v}
f **{$v}
fn show { :to json $1 }
for (i in *{ {{ {{x, y}} }} }) show $i
for (i in {{ {{x, y}} }}) show $i
for (i in (*{{{ {{x, y}} }}})) show $i
items=*{ {{ {{x, y}} }} }
copy=$items
for (i in $copy) show $i
fn walk { for (i in $*) show $i }
walk *{ {{ {{x, y}} }} }
for (i in {{}}) echo wrong
for (i in *{{{:}}}) echo wrong
d={{z: 1, a: {{nested}}}}
f *{$d}
for (i in $d) show $i
for (i in *{:entries $d}) { show $i; d={{:}} }
for (i in before {{x, y}} after) show $i
v={{a, b}}
for (i in $v) { show $i; v={{changed}} }
"#;
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--structured-data", "--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            br#"1
[["one",["two","three"]]]
2
["one",["two","three"]]
3
["one","two","three"]
["x","y"]
["x","y"]
["x","y"]
["x","y"]
["x","y"]
2
["z","a"]
"z"
"a"
["z",1]
["a",["nested"]]
"before"
["x","y"]
"after"
"a"
"b"
"#,
            "{dialect}"
        );
    }
}

#[test]
fn unpack_does_not_execute_a_value_expression() {
    let directory =
        std::env::temp_dir().join(format!("rcrs-unpack-no-exec-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    let source = r#"
fn f { echo $#*; :to json {{$*}} }
argv=(touch marker)
f *{$argv} || echo rejected
f **{$argv} || echo rejected
fn producer { printf producer; yield {{x, {{y}}}} }
f *{producer}
f **{producer |> :vector}
fn failure { printf failed; return 7 }
f *{failure} || echo $status
fn noresult { printf missing }
f *{noresult} || echo rejected
s=one
f *{$s} || echo rejected
f **{$s}
x=old
x=*{failure} || echo $status
echo $x
"#;
    for dialect in ["plan9port", "rakitzis"] {
        let run = |source: &str| {
            Command::new(env!("CARGO_BIN_EXE_rcrs"))
                .current_dir(&directory)
                .args(["--structured-data", "--dialect", dialect, "-c", source])
                .output()
                .unwrap()
        };
        let output = run(source);
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"rejected\nrejected\nproducer2\n[\"x\",[\"y\"]]\nproducer2\n[\"x\",\"y\"]\nfailed7\nmissingrejected\nrejected\n1\n[\"one\"]\nfailed7\nold\n", "{dialect}: {output:?}");
        assert!(!directory.join("marker").exists());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).lines().count(),
            4,
            "{output:?}"
        );
        for invalid in [
            "f *{touch marker; :vector x}",
            "f **{touch marker | cat}",
            "f *{touch marker && :vector x}",
        ] {
            let rejected = run(invalid);
            assert!(!rejected.status.success(), "{dialect}: {rejected:?}");
            assert!(rejected.stdout.is_empty());
            assert!(!directory.join("marker").exists());
        }
    }
}

#[test]
fn recursive_projection_preserves_bytes_and_keys() {
    use std::os::unix::ffi::OsStringExt;
    let source = r#"
d={{a: {{b: 2}}, c: {{}}}}
:to json {{**{$d}}}
v={{null, true, false, 1.234567890123456789e99, '', $1, '*', 'x
y'}}
fn inspect { echo $#*; :type $1 |> :to json }
inspect $v
inspect *{$v}
/usr/bin/printf '<%s>' $v
/usr/bin/printf '\n<%s>' **{$v}
~ $v true && echo match
~ 'abc' **{:vector '*'} || echo literal
for (i in $d) echo $i
/usr/bin/printf '<%s>\n' $d
printf '<%s>\n' **{:parse toml 'date = 2000-01-02T03:04:05Z
nan = nan
inf = inf
negative = -inf'}
empty={{}}
"#;
    for (dialect, join) in [("plan9port", "$\""), ("rakitzis", "$^")] {
        let source = format!(
            "{source}\n/usr/bin/printf '<%s>\\n' {join}d; /usr/bin/printf '<%s>\\n' {join}empty\n"
        );
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--structured-data", "--dialect", dialect, "-c", &source])
            .arg(std::ffi::OsString::from_vec(b"byte\xff word".to_vec()))
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        let expected = b"[\"a\",\"b\",\"2\",\"c\"]\n1\n\"vector\"\n8\n\"null\"\n<null><true><false><1.234567890123456789e99><><byte\xff word><*><x\ny>\n<null>\n<true>\n<false>\n<1.234567890123456789e99>\n<>\n<byte\xff word>\n<*>\n<x\ny>match\nliteral\na\nc\n<a>\n<b>\n<2>\n<c>\n<date>\n<2000-01-02T03:04:05Z>\n<nan>\n<nan>\n<inf>\n<inf>\n<negative>\n<-inf>\n<a b 2 c>\n<>\n";
        assert_eq!(
            output.stdout,
            expected,
            "{dialect}: {:?}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn projection_failures_launch_no_process_and_preserve_explicit_nul_words() {
    let directory =
        std::env::temp_dir().join(format!("rcrs-projection-no-exec-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    let source = r#"
fn f { yield callable }
f_ref={:ref f}
args={{safe, $f_ref}}
/usr/bin/touch closure-marker $args || echo rejected
words=**{:parse json '"a\u0000b"'}
:to json {{$words}}
/usr/bin/touch nul-marker $words || echo rejected
/usr/bin/touch typed-marker {{safe, $words}} || echo rejected
printf wrong >$words || echo bad-path
printf okay >{{target}}
cat target
:parse json '42' |> :to-string |> :to json
:to-string {{a, b}} || echo rejected
"#;
    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .current_dir(&directory)
            .args(["--structured-data", "--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            b"rejected\n[\"a\\u0000b\"]\nrejected\nrejected\nbad-path\nokay\"42\"\nrejected\n",
            "{dialect}: {output:?}"
        );
        assert!(!directory.join("closure-marker").exists());
        assert!(!directory.join("nul-marker").exists());
        assert!(!directory.join("typed-marker").exists());
    }
}

#[test]
fn projected_nul_is_allowed_by_internal_word_operations_only() {
    let source = r#"w=**{:parse json '"a\u0000b"'}
~ $w $w || exit 1
builtin echo $w"#;
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--clean",
            "--structured-data",
            "--dialect=rakitzis",
            "-c",
            source,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, b"a\x00b\n");

    for dialect in ["plan9port", "rakitzis"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args([
                "--clean",
                "--structured-data",
                "--dialect",
                dialect,
                "-c",
                r#"w=**{:parse json '"a\u0000b"'}; /usr/bin/printf '%s' $w"#,
            ])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("NUL in external argument"),
            "{output:?}"
        );
    }
}

fn native_dialects(source: &str) -> impl Iterator<Item = (&'static str, Output)> + '_ {
    ["plan9port", "rakitzis"].into_iter().map(move |dialect| {
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args(["--structured-data", "--dialect", dialect, "-c", source])
            .output()
            .unwrap();
        (dialect, output)
    })
}

#[test]
fn structured_subscripts_share_path_semantics() {
    let source = r#"
cfg={{server: {{hostname: example, ports: {{80, 443}}}}, active: true,
    'a,b': null, 'a-b': hyphen, '1': numeric, 'true': typed-key}}
selector={{server, ports, 2}}
paths={{ {{server, hostname}}, {{server, ports, 2}} }}
fn show { :to json $1 }
show $cfg({{server, ports, 2}})
show $cfg(server, ports, 2)
show $cfg(server)(ports)(2)
show $cfg($selector)
prefix=(server ports); show $cfg($prefix,2)
ifs=, { show $cfg(`{printf '%s' server,ports}, 2) }
show $cfg(server active)
show $cfg($paths)
:get $paths $cfg |> :to json
show $cfg({{ {{server, ports, 2}}, {{server, ports, 2}} }})
show $cfg({{}})(active)
show $cfg('a,b')
show $cfg(a-b)
show $cfg(1)
key=1
show $cfg($key)
show $cfg('true',)
key='a,b'
show $cfg($key,)
show $cfg(`{printf '%s' a,b},)
show $cfg(server)(ports)(1-2)(2)
show $cfg(server)(ports)(2-2)
show $cfg(server)(ports)(3-)
:get {{ {{missing}}, {{'a,b'}}, {{server, ports, 3}}, {{active}} }} fallback $cfg |> :to json
:get {{}} $cfg |> :get active |> :to json
old=old
old=$cfg({{ {{active}}, {{missing}} }}) || echo failed
show $old
old={:get {{ {{active}}, {{missing}} }} $cfg} || echo failed
show $old
old={{existing}}
old=$cfg(server)(ports)(1 4) || echo failed
show $old
"#;
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            concat!(
                "443\n443\n443\n443\n443\n443\n",
                "[{\"hostname\":\"example\",\"ports\":[80,443]},true]\n",
                "[\"example\",443]\n[\"example\",443]\n[443,443]\n",
                "true\nnull\n\"hyphen\"\n\"numeric\"\n\"numeric\"\n\"typed-key\"\nnull\nnull\n443\n[443]\n[]\n",
                "[\"fallback\",null,\"fallback\",true]\ntrue\n",
                "failed\n\"old\"\nfailed\n\"old\"\nfailed\n[\"existing\"]\n"
            ),
            "{dialect}: {output:?}"
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stderr)
                .matches("missing data path")
                .count(),
            3,
            "{dialect}: {output:?}"
        );
    }
}

#[test]
fn count_uses_slots_and_selected_positions() {
    let source = r#"
fn inspect { echo $#* $#1 $#*(1); :to json $*(1); :to json $*(1)(2) }
v={{one, {{two, three}}}}
inspect $v
echo $#v $#v(2) $#v(1-2) $#v(2-2) $#v(3-)
echo $#v({{2}}) $#v({{ {{1}}, {{2}} }})
empty=''; none=(); empty_vec={{}}; empty_dict={{:}}; null={:parse json null}; d={{key: null}}
echo $#empty $#none $#empty_vec $#empty_dict $#null $#d $#missing
x=(a b c); echo $#x $#x(1-2) $#x(99) $#x(1 3); echo $x(1) (tail)
for (item in $v(2-2)) :to json $item
fn iter { for (item in $*(1)) :to json $item }; iter $v
"#;
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            concat!(
                "1 2 1\n[\"one\",[\"two\",\"three\"]]\n[\"two\",\"three\"]\n",
                "2 1 2 1 0\n1 2\n1 0 0 0 1 1 0\n3 2 0 2\na tail\n[\"two\",\"three\"]\n[\"one\",[\"two\",\"three\"]]\n"
            ),
            "{dialect}: {output:?}"
        );
    }
}

#[test]
fn group_result_assignment_is_current_scope_and_atomic() {
    let source = r#"
x=old
n=()
fn p { x=new; n=($n run); printf log; :parse json null }
false
v={p} && printf '%s\n' $x
:to json $v
echo $#n
v={:parse json bad || :parse json '42'} && :to json $v
v={:parse json bad || :parse json nope} || echo failed
:to json $v
v={printf resultless} || echo failed
:to json $v
false
v=$v || echo literal_keeps_status
fn maker { text=$1; yield lam{ echo $text } }
v={maker captured}; text=changed; $v
out=`{printf stdout}; echo $out
v={:vector 8} echo $v
$v
"#;
    // Keep the last command resultless. Both dialects retain the group side
    // effects and restore the original binding after temporary assignment.
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "lognew\nnull\n1\n42\nfailed\n42\nresultlessfailed\n42\nliteral_keeps_status\ncaptured\nstdout\n8\ncaptured\n",
            "{dialect}: {output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("command returned no structured value"),
            "{dialect}: {output:?}"
        );
    }
}

#[test]
fn result_groups_preserve_nonlocal_control_flow() {
    let source = r#"
v=old
fn ret { v={return 0}; echo unexpected }
ret && echo $v
fn y { v={yield {{yes}}}; echo unexpected }
received={y} && :to json $received
echo $v
for (i in one two) { v={continue}; echo unexpected }
echo $v
for (i in one two) { v={break}; echo unexpected }
echo $i $v
v={exit 0}
echo unexpected
"#;
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout, b"old\n[\"yes\"]\nold\nold\none old\n",
            "{dialect}: {output:?}"
        );
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn chained_structured_subscripts_do_not_reinterpret_scalars_as_slots() {
    let source = r#"
d={{num: 42, str: text, 'null': null}}
vec={{42, text, null}}
v=old
v=$d(num)(1) || echo failed-number
:to json $v
v=$d(str)(1) || echo failed-string
:to json $v
v=$d('null')(1) || echo failed-null
:to json $v
v=$vec(1)(2) || echo failed-vector
:to json $v
echo $#d(num)(2) || echo failed-count
v=$d(num, 1) || echo failed-path-number
v=$d({{str, 1}}) || echo failed-path-string
v=$d({{'null', 1}}) || echo failed-path-null
v={:get {{num, 1}} $d} || echo failed-get-number
v={:get {{str, 1}} $d} || echo failed-get-string
v={:get {{'null', 1}} $d} || echo failed-get-null
:to json $v
:to json $d(num)({{}})
:to json $d(str)({{}})
:to json $d('null')({{}})
:to json $d(num str)(2)
x=(a b)
echo $x(1)(1)
echo $#x(1)(2)
fn inspect { :to json $*(1)(2) }
inspect {{a, b}}
"#;
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            concat!(
                "failed-number\n\"old\"\nfailed-string\n\"old\"\nfailed-null\n\"old\"\nfailed-vector\n\"old\"\nfailed-count\n",
                "failed-path-number\nfailed-path-string\nfailed-path-null\nfailed-get-number\nfailed-get-string\nfailed-get-null\n\"old\"\n",
                "42\n\"text\"\nnull\n\"text\"\na\n0\n\"b\"\n"
            ),
            "{dialect}: {output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stderr.matches("cannot traverse number").count(),
            5,
            "{dialect}: {output:?}"
        );
        assert_eq!(
            stderr.matches("cannot traverse string").count(),
            3,
            "{dialect}: {output:?}"
        );
        assert_eq!(
            stderr.matches("cannot traverse null").count(),
            3,
            "{dialect}: {output:?}"
        );
    }
}

#[test]
fn function_and_variable_names_coexist() {
    let source = r#"fn greet { printf 'Hello %s\n' $1 }
greet=Alice
greet Bob
printf '%s\n' $greet
greet=temporary greet Carol
fn greet
printf '%s\n' $greet
greet=lam{ printf 'lambda %s\n' $1 }
$greet Dave
greet nobody || printf 'missing named function\n'
fn greet { printf 'named %s\n' $1 }
greet Erin
$greet Frank"#;
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"Hello Bob\nAlice\nHello Carol\nAlice\nlambda Dave\nmissing named function\nnamed Erin\nlambda Frank\n", "{dialect}: {output:?}");
        assert!(!output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn closure_scope_and_reference_lifetime() {
    let source = r#"name=Alice
callback=lam{ printf '%s\n' $name; name=local }
name=Bob
fn greet=$callback
$callback
greet
name=Carol
$callback
r={:ref greet}
fn greet { printf 'new %s\n' $name }
name=David
$r
greet
fn greet
name=Eve
$r
fn greet=$r
greet
fn greet=(one two) || printf 'invalid\n'
greet
fn greet={:ref missing} || printf 'missing\n'
greet
name=outside
fn read-name { printf 'original %s\n' $name }
caller=lam{ read-name; name=inside; read-name }
fn read-name { printf 'updated %s\n' $name }
name=later
$caller
$caller
printf '%s\n' $name
factory=lam{ local=$1; yield lam{ printf '%s %s\n' $local $1 } }
nested={$factory captured}
$nested argument
fn positional {
    local=$1; $callback inner
    printf 'restored %s %s\n' $local $1
}
positional outer
"#;
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"Alice\nBob\nAlice\nDavid\nnew local\nEve\nlocal\ninvalid\nlocal\nmissing\nlocal\nupdated outside\nupdated inside\nupdated outside\nupdated inside\nlater\ncaptured argument\nAlice\nrestored outer outer\n", "{dialect}: {output:?}");
        assert!(!output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn callable_naming_exports_ordinary_body_with_dynamic_scope() {
    for (dialect, output) in native_dialects(
        r#"name=Alice
callback=lam{ printf '%s\n' $name }
name=Bob
fn greet=$callback
$callback
greet
name=Carol
$0 -c greet"#,
    ) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout, b"Alice\nBob\nCarol\n",
            "{dialect}: {output:?}"
        );
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn lambda_process_effects_reach_current_shell() {
    for dialect in ["plan9port", "rakitzis"] {
        let directory = std::env::temp_dir().canonicalize().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .args([
                "--structured-data",
                "--dialect",
                dialect,
                "-c",
                "changer=lam{ cd $1 }; $changer $1; /bin/pwd",
            ])
            .arg(&directory)
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        let path = directory.canonicalize().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim_end(),
            path.to_str().unwrap()
        );
    }
}

#[test]
fn data_last_direct_and_pipe_equivalence() {
    let source = r#"
fn show { :to json $1 }
fn replace { :vector $1 new }
v={{a, b}}
d={{a: 1, b: 2, c: 3}}
:conj x y $v |> show
$v |> :conj x y |> show
:conj $v |> show
:select-keys {{c, absent, a}} $d |> show
$d |> :select-keys {{c, absent, a}} |> show
:rename-keys {{a: x, c: z}} $d |> show
$d |> :rename-keys {{a: x, c: z}} |> show
f={:ref replace}
:update b $f $d |> show
$d |> :update b $f |> show
:merge {{a: initial, b: 2}} {{a: later}} |> show
:parse json '{"a":"later"}' |> :merge {{a: initial, b: 2}} |> show
:concat {{a, b}} {{c}} {{d, e}} |> show
:parse json '["d","e"]' |> :concat {{a, b}} {{c}} |> show
:conj || printf 'bad conj\n'
:select-keys {{a}} || printf 'bad select\n'
:rename-keys {{a: b}} || printf 'bad rename\n'
:update b $f || printf 'bad update\n'
:rename-keys {{a: b}} $d || printf 'collision\n'
"#;
    for (dialect, output) in native_dialects(source) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            br#"["a","b","x","y"]
["a","b","x","y"]
["a","b"]
{"a":1,"c":3}
{"a":1,"c":3}
{"x":1,"b":2,"z":3}
{"x":1,"b":2,"z":3}
{"a":1,"b":[2,"new"],"c":3}
{"a":1,"b":[2,"new"],"c":3}
{"a":"later","b":2}
{"a":"later","b":2}
["a","b","c","d","e"]
["a","b","c","d","e"]
bad conj
bad select
bad rename
bad update
collision
"#
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stderr)
                .matches("rcrs:")
                .count(),
            5
        );
    }
}

#[test]
fn explicit_documents_and_status_predicates() {
    for (dialect, output) in native_dialects(
        r#"
v={{port: 443}}
:to json $v
encoded={:encode json $v}
~ $encoded '{"port":443}' || exit 1
native={:encode rcrs $v}
:parse rcrs $native |> :to json
:encode json $v
fn eligible { :parse json false }
fn ready { :parse json true }
eligible || printf wrong
if (~ **{eligible} false) printf ok
if (~ **{eligible} true) printf wrong
if (~ **{ready} true) printf ok
if (~ **{ready} false) printf wrong
bool={eligible}
if (~ $bool false) printf ok
if (~ false $bool) printf ok
if (~ true **{ready}) printf ok
if (~ false false) printf ok
eligible |> :type |> :to json
:filter lam{ ':eq?' {{a}} $1 } {{{{a}}, {{b}}}} |> :to json
"#,
    ) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            b"{\"port\":443}\n{\"port\":443}\nokokokokokok\"boolean\"\n[[\"a\"]]\n"
        );
    }
    for (dialect, output) in native_dialects(":to --pretty rcrs {{port: 443}}") {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            rcrs::data::parse_document("rcrs", &output.stdout).unwrap(),
            rcrs::data::parse("json", b"{\"port\":443}").unwrap()
        );
        assert!(output.stdout.starts_with(b"# rcrs-data-format: 2\n{{\n"));
        assert!(output.stdout.ends_with(b"}}\n"));
    }
    for (dialect, output) in native_dialects(
        r#"
:to {{port: 443}} || printf 'missing format\n'
:to json || printf 'missing value\n'
:to unknown {{port: 443}} || printf 'unknown\n'
:to --pretty json {{port: 443}} || printf 'bad pretty\n'
:to json lam{ yield wrong } || printf 'bad operand\n'
:to {{json}} {{port: 443}} || printf 'bad format operand\n'
:to json hi |> :count || printf 'no result\n'
:to json hi >[1=0] || printf 'output failed\n'
"#,
    ) {
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"missing format\nmissing value\nunknown\nbad pretty\nbad operand\nbad format operand\n\"hi\"\nno result\noutput failed\n");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("command returned no structured value")
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stderr)
                .matches("rcrs:")
                .count(),
            8
        );
    }
}

#[test]
fn retired_commands_and_unimported_to_use_ordinary_dispatch() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let directory = std::env::temp_dir().join(format!("rcrs-retired-data-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    for name in ["data", "emit", "to"] {
        let path = directory.join(name);
        fs::write(&path, format!("#!/bin/sh\nprintf '{name} %s\\n' \"$*\"\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let outputs: Vec<_> = ["plan9port", "rakitzis"]
        .into_iter()
        .flat_map(|dialect| {
            ["--structured-data", "--rc-compat"].map(|mode| {
                let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
                    .env("PATH", &directory)
                    .args([mode, "--dialect", dialect, "-c", "data discard unused; data test predicate; data emit json value; emit value; to json value"])
                    .output()
                    .unwrap();
                (dialect, mode, output)
            })
        })
        .collect();
    fs::remove_dir_all(&directory).unwrap();
    for (dialect, mode, output) in outputs {
        assert!(output.status.success(), "{dialect}: {mode}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {mode}: {output:?}");
        let expected = b"data discard unused\ndata test predicate\ndata emit json value\nemit value\nto json value\n";
        assert_eq!(output.stdout, expected, "{dialect}: {mode}");
    }
}

#[test]
fn structured_byte_handoff_matches_rc_application() {
    for dialect in ["plan9port", "rakitzis"] {
        let mut source = String::from(
            "v=(seq 10); $v | wc -l; v={{seq, 10}}; $v | wc -l; :parse json '[\"seq\",10]' | wc -l\n             fn first { yield {{second}} }; fn second { yield {{seq, 3}} }; first | wc -l\n             fn failing { false; return 7 }; {{failing}} | wc -l || printf 'failed\n'; {{}} | wc -l\n",
        );
        for index in 0..300 {
            source.push_str(&format!(
                "fn step{index} {{ yield {{{{step{}}}}} }}\n",
                index + 1
            ));
        }
        source.push_str("fn step300 { yield {{seq, 2}} }; step0 | wc -l");
        let output = byte_composition(dialect, &source);
        assert!(output.status.success(), "{dialect}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout.split_whitespace().collect::<Vec<_>>(),
            ["10", "10", "10", "3", "0", "failed", "0", "2"]
        );
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn projected_lookup_error_is_contextual_and_escaped() {
    for dialect in ["plan9port", "rakitzis"] {
        let script = format!(
            "cmd=`{{printf 'missing\\033\\377'}}; v={{{{$cmd, '{}'}}}}; $v | wc -l",
            "x".repeat(2048)
        );
        let output = byte_composition(dialect, &script);
        assert!(!output.status.success(), "{dialect}: {output:?}");
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostic.contains("missing\\x1b\\xff"), "{diagnostic}");
        assert!(diagnostic.contains("argv"), "{diagnostic}");
        assert!(diagnostic.contains(":to json"), "{diagnostic}");
        assert!(!diagnostic.contains('\x1b'));
        assert!(diagnostic.len() < 500, "{diagnostic}");
    }
}

#[test]
fn mixed_pipelines_stream_and_route_results() {
    for dialect in ["plan9port", "rakitzis"] {
        let script = r#"
            fn report { printf 'starting\n'; yield {{port: 443}} }
            report |> :to json | cat
            { report |> :to json } | cat
            printf '%s' '{"port":8443}' | :read json - |> :get port |> :to json | cat
            printf '%s' '{"port":8443}' | { :read json - |> :get port |> :to json } | cat
            :parse json '["printf","applied\\n"]' | cat
            :parse json '["printf","applied\\n"]' |> :to json | cat
        "#;
        let output = byte_composition(dialect, script);
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            b"starting\n{\"port\":443}\nstarting\n{\"port\":443}\n8443\n8443\napplied\n[\"printf\",\"applied\\\\n\"]\n",
            "{dialect}: {output:?}",
        );
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn file_descriptor_routing_selects_application_boundary() {
    for dialect in ["plan9port", "rakitzis"] {
        let pipe = if dialect == "plan9port" {
            "|[4=1]"
        } else {
            "|[1=4]"
        };
        let script = format!(
            "fn p {{ printf 'diagnostic\\n' >[1=2]; yield {{{{seq, 3}}}} }}\n             v={{p >[2]/dev/null}}; :to json $v\n             p >[2]/dev/null |[2] wc -l\n             p >[2]/dev/null {pipe} {{ wc -l <[0=4] }}\n             v={{p >/dev/null >[2]/dev/null}}; :to json $v\n             v={{ :read json - < /dev/null }} || printf 'read failed\\n'\n             bad={{{{/dev/null, /dev/null}}}}; p >$bad || printf 'bad path\\n'\n             m={{{{missing_projected_command}}}}; $m >/dev/null || printf 'lookup failed\\n'; printf 'restored\\n'"
        );
        let output = byte_composition(dialect, &script);
        assert!(output.status.success(), "{dialect}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout.split_whitespace().collect::<Vec<_>>(),
            [
                "[\"seq\",3]",
                "0",
                "3",
                "[\"seq\",3]",
                "read",
                "failed",
                "bad",
                "path",
                "lookup",
                "failed",
                "restored"
            ],
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("stdout redirection"));
    }
}

fn byte_composition(dialect: &str, source: &str) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--dialect", dialect, "--structured-data", "-c", source])
        .output()
        .unwrap()
}
