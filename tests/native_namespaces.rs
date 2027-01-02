//! Native callable and variable namespaces have independent lifetimes.

mod common;
use rcrs::core::{Argument, Dialect, Shell};
use rcrs::data::Value;

#[test]
fn pinned_and_namespace_independent_callables_remain_live() {
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut shell = Shell::new(dialect, "rcrs".into(), vec!["shell-arg".into()]);
        shell.set_structured_data(true);
        shell
            .run(
                br"
            name=first
            fn render { yield {{$name, $1}} }
            render=variable
            saved={:ref render}
            records={{nested: {{$saved}}}}
            closure=lam{
                selected={:get {{nested, 1}} $records}
                $selected $1
            }
            saved=(); records=()
            fn call-closure { $closure $1 }
        ",
            )
            .unwrap();
        let pin = shell.pin_function(b"render").unwrap();
        assert_eq!(shell.variable(b"render"), Some(vec!["variable".into()]));
        assert!(shell.functions().any(|name| name == b"render"));
        assert!(!shell.functions().any(|name| name == b"closure"));
        assert!(!shell.variables().any(|name| name == b"call-closure"));

        // The definition and the reference are retained across redefinition
        // and deletion, with active dynamic bindings for direct references.
        shell
            .run(b"name=second; fn render { yield replacement }; fn render")
            .unwrap();
        assert!(shell.pin_function(b"render").is_none());
        let argument = Argument::Word("two words".into());
        let pair = |name: &str| {
            Value::Vector(vec![
                Value::String(name.into()),
                Value::String("two words".into()),
            ])
        };
        assert_eq!(
            shell
                .run_pinned_function(&pin, b"render", vec![argument.clone()])
                .unwrap(),
            pair("second"),
        );
        drop(pin);
        assert_eq!(
            shell
                .run_function_value(b"call-closure", vec![argument.clone()])
                .unwrap(),
            pair("first")
        );

        // Host calls that produce a new callable must root that return value
        // during the entry's collection, so the host can bind it on return.
        shell.run(b"fn make { label=$1; yield lam{ yield {{$label, $1}} } }; fn invoke { $host_callback $1 }").unwrap();
        let returned = shell
            .run_function_value(b"make", vec![Argument::Word("retained".into())])
            .unwrap();
        shell.set_variable_arguments(b"host_callback", Some(vec![Argument::Value(returned)]));
        assert_eq!(
            shell
                .run_function_value(b"invoke", vec![argument.clone()])
                .unwrap(),
            pair("retained")
        );
        let pinned_factory = shell.pin_function(b"make").unwrap();
        shell.run(b"fn make").unwrap();
        let returned = shell
            .run_pinned_function(
                &pinned_factory,
                b"make",
                vec![Argument::Word("pinned".into())],
            )
            .unwrap();
        shell.set_variable_arguments(b"host_callback", Some(vec![Argument::Value(returned)]));
        assert_eq!(
            shell.run_function_value(b"invoke", vec![argument]).unwrap(),
            pair("pinned")
        );
        assert_eq!(shell.variable(b"1"), Some(vec!["shell-arg".into()]));
    }
}

#[test]
fn failed_callback_restores_arguments_variables_and_scope() {
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut shell = Shell::new(dialect, "rcrs".into(), vec!["original".into()]);
        shell.set_structured_data(true);
        shell.run(b"value=caller; callback=lam{ value=inner; eval ')' }; fn call { value=temporary $callback inner }").unwrap();
        let zero = shell.variable(b"0");
        assert!(
            shell
                .run_function_value(b"call", vec![Argument::Word("outer".into())])
                .is_err()
        );
        assert_eq!(shell.variable(b"0"), zero);
        assert_eq!(shell.variable(b"1"), Some(vec!["original".into()]));
        assert_eq!(shell.variable(b"value"), Some(vec!["caller".into()]));

        shell
            .run(b"fn assign { observed=$1 }; assign 'actual word'")
            .unwrap();
        assert_eq!(
            shell.variable(b"observed"),
            Some(vec!["actual word".into()])
        );
        shell
            .run(b"fn fail { return 4 }; callback=lam{ value=inner; fail }; fn call { $callback }")
            .unwrap();
        assert_eq!(shell.run(b"call").unwrap(), 4);
        assert_eq!(shell.variable(b"value"), Some(vec!["caller".into()]));
        assert_eq!(shell.variable(b"1"), Some(vec!["original".into()]));
    }
}

const DIALECTS: [Dialect; 2] = [Dialect::Plan9Port, Dialect::Rakitzis];

fn run_isolated_test(test_name: &str, sentinel: &str) -> bool {
    if std::env::var_os(sentinel).is_some() {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--test-threads=1", "--nocapture"])
        .env(sentinel, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "isolated test {test_name} failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    true
}

fn native_shell(dialect: Dialect) -> Shell {
    let mut shell = Shell::new(dialect, "rcrs".into(), vec!["outer".into()]);
    shell.set_structured_data(true);
    shell
}

fn value(shell: &Shell, name: &[u8]) -> Value {
    let slots = shell.variable_arguments(name).unwrap();
    let [slot] = slots.as_slice() else {
        panic!("expected one slot: {slots:?}")
    };
    slot.to_value()
}

#[test]
fn builtin_library_requires_import_or_qualification() {
    use std::os::unix::fs::PermissionsExt;

    let base = std::env::temp_dir().join(format!("rcrs-namespace-to-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let executable = base.join("to");
    std::fs::write(&executable, b"#!/bin/sh\nprintf 'external\n'\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |dialect, mode, script| {
        common::rcrs_command()
            .env("PATH", &base)
            .current_dir(&base)
            .args([mode, "--dialect", dialect, "-c", script])
            .output()
            .unwrap()
    };
    for dialect in ["plan9port", "rakitzis"] {
        let output = run(
            dialect,
            "--structured-data",
            r#"
            to
            rcrs:to json {{a, b}}
            :to json {{a, b}}
            import rcrs to
            get || :to json absent
            to json imported
            import rcrs
            get key {{key: installed}} |> to json
            fn to { rcrs:to json shadow }
            to json ignored
            builtin to json bypassed
            fn :to || rcrs:to json canonical
            ./to
            whatis :to
            namespace source { fn build { yield origin } }
            import source build
            whatis build
        "#,
        );
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"external\n[\"a\",\"b\"]\n[\"a\",\"b\"]\n\"absent\"\n\"imported\"\n\"installed\"\n\"shadow\"\n\"bypassed\"\n\"canonical\"\nexternal\nbuiltin :to\nfn source:build {yield origin}\n");
        let classic = run(
            dialect,
            "--rc-compat",
            r#"
            fn ordinary:command { /usr/bin/printf '%s\n' qualified }
            ordinary:command
            ordinary:variable=ordinary
            /usr/bin/printf '%s\n' $'ordinary:variable'
            to
        "#,
        );
        assert!(classic.status.success(), "{dialect}: {classic:?}");
        assert_eq!(classic.stdout, b"qualified\nordinary\nexternal\n");
    }
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn live_aliases_and_definition_context() {
    if run_isolated_test(
        "live_aliases_and_definition_context",
        "RCRS_ISOLATED_LIVE_ALIASES",
    ) {
        return;
    }
    let path = std::env::temp_dir().join(format!("rcrs-namespace-source-{}", std::process::id()));
    std::fs::write(&path, b"root=/srv/project; fn root { yield $root }; fn build { yield {{$root, $fallback, $1}} }\n").unwrap();
    for dialect in DIALECTS {
        let mut shell = native_shell(dialect);
        shell.set_variable_arguments(
            b"source",
            Some(vec![Argument::Word(path.as_os_str().to_owned())]),
        );
        let status = shell
            .run(
                br#"
            fallback=global
            namespace project { . $source }
            import project build root
            source_root=$root
            project:root=/srv/new
            alias_root=$root
            a={build argument}
            root=/tmp/local
            project:root=/srv/next
            b={root}
            c={project:root=/temporary project:build testing}
            final=$'project:root'
            local=$root
            namespace project { fallback=local; fn build { yield $fallback } }
            d={build}
            namespace another { fn build { yield wrong }; extra=no }
            import another extra build || atomic=yes
            untouched=$#extra
            import project root build
            fn project:build
            build || removed=yes
            fn new:qualified { yield $setting }
            new:setting=direct
            qualified={new:qualified}
        "#,
            )
            .unwrap();
        assert_eq!(status, 0);
        for (name, expected) in [
            ("source_root", "/srv/project"),
            ("alias_root", "/srv/new"),
            ("b", "/srv/next"),
            ("final", "/srv/next"),
            ("local", "/tmp/local"),
            ("d", "local"),
            ("atomic", "yes"),
            ("untouched", "0"),
            ("removed", "yes"),
            ("qualified", "direct"),
        ] {
            assert_eq!(
                value(&shell, name.as_bytes()),
                Value::String(expected.into()),
                "{name}"
            );
        }
        for (name, first, third) in [
            (b"a", "/srv/new", "argument"),
            (b"c", "/temporary", "testing"),
        ] {
            assert_eq!(
                value(&shell, name),
                Value::Vector(
                    [first, "global", third]
                        .map(|s| Value::String(s.into()))
                        .to_vec()
                )
            );
        }
        assert!(shell.variables().any(|name| name == b"project:root"));
        let scoped = shell
            .run(
                b"namespace tool { import rcrs type; seen={type 42} }; whatis type >[1=2] || scoped=yes; true",
            )
            .unwrap();
        assert_eq!(scoped, 0);
        assert_eq!(value(&shell, b"tool:seen"), Value::String("string".into()));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn namespace_object_is_live_and_local() {
    if run_isolated_test(
        "namespace_object_is_live_and_local",
        "RCRS_ISOLATED_NAMESPACE_OBJECT",
    ) {
        return;
    }
    for dialect in DIALECTS {
        let mut shell = native_shell(dialect);
        assert_eq!(
            shell
                .run(
                    br#"
            namespace project { root=/old; multi=(one 'two words'); fn build { yield $root } }
            ns={namespace project}
            import $ns build
            snap={:get variables $ns}
            previous=$ns(functions, build)
            wrapper={{nested: {{$ns}}}}
            f=lam{ yield $wrapper(nested, 1, variables, root) }
            namespace $ns { root=/new; fn build { yield replaced } }
            name=$ns(name)
            latest=$ns(variables, root)
            captured={ $f }
            old=$snap(root)
            words=$snap(multi)
            old_build={ $previous }
            new_build={ build }
            same={:eq? $ns *{{{$ns}}}}
            again={namespace project}
            same_reopened={:eq? $again $ns}
            namespace different {}
            other={namespace different}
            distinct={:eq? $other $ns}
            kind={:type $ns}
            fn return-handle { yield $ns }
            forwarded={return-handle |> :get {{variables, root}}}
            lib={namespace rcrs}
            getter=$lib(functions, get)
            builtin_result={ $getter name $ns }
            :encode json $wrapper || json_rejected=yes
            :encode rcrs $ns || native_rejected=yes
            :encode yaml $ns || yaml_rejected=yes
            :encode toml {{ns: $ns}} || toml_rejected=yes
            /usr/bin/printf '%s' $ns || projection_rejected=yes
            export_result=`{/usr/bin/printenv ns} || export_rejected=yes
            true
        "#
                )
                .unwrap(),
            0
        );
        for (name, expected) in [
            ("name", "project"),
            ("latest", "/new"),
            ("captured", "/new"),
            ("old", "/old"),
            ("old_build", "/new"),
            ("new_build", "replaced"),
            ("kind", "namespace"),
            ("forwarded", "/new"),
            ("builtin_result", "project"),
            ("json_rejected", "yes"),
            ("native_rejected", "yes"),
            ("yaml_rejected", "yes"),
            ("toml_rejected", "yes"),
            ("projection_rejected", "yes"),
            ("export_rejected", "yes"),
        ] {
            assert_eq!(
                value(&shell, name.as_bytes()),
                Value::String(expected.into()),
                "{name}"
            );
        }
        assert_eq!(value(&shell, b"same"), Value::Bool(true));
        assert_eq!(value(&shell, b"same_reopened"), Value::Bool(true));
        assert_eq!(value(&shell, b"distinct"), Value::Bool(false));
        assert_eq!(
            value(&shell, b"words"),
            Value::Vector(vec![
                Value::String("one".into()),
                Value::String("two words".into())
            ])
        );
        let mut other_shell = native_shell(dialect);
        other_shell.run(b"namespace project {}").unwrap();
        other_shell.set_variable_arguments(b"foreign", shell.variable_arguments(b"ns"));
        assert_ne!(other_shell.run(b"namespace $foreign").unwrap(), 0);
    }
}

#[test]
fn shell_control_bindings_survive_namespace_scope() {
    if run_isolated_test(
        "shell_control_bindings_survive_namespace_scope",
        "RCRS_ISOLATED_NAMESPACE_CONTROLS",
    ) {
        return;
    }
    for dialect in DIALECTS {
        let mut shell = native_shell(dialect);
        assert_eq!(
            shell
                .run(
                    br#"
            path=(/bin /usr/bin)
            ifs=' '
            namespace project {
                path=$path
                fn inspect {
                    status=7
                    yield {{$1, $status, $PATH, `{/usr/bin/printf a:b}}}
                }
                x=before
                fn current { yield $x }
                lambda=lam{ x=changed-in-call; current }
                reader=lam{ yield {{$x, $'project:x'}} }
            }
            import project inspect lambda reader
            project:path=/not-on-search-path
            project:ifs=:
            controls={ifs=: path=/usr/bin inspect argument}
            original_path=$PATH
            original_ifs=$ifs
            RCRS_NAMESPACE_ENV=before
            env_lambda=lam{ yield `{/usr/bin/printenv RCRS_NAMESPACE_ENV} }
            RCRS_NAMESPACE_ENV=after
            inherited={ $env_lambda }
            project:x=after
            fn project:current { yield {{$x, fresh}} }
            fn current { yield wrong }
            a={ $lambda }
            b={ $lambda }
            c={ $reader }
            project_value=$'project:x'
            namespace project { ifs=: :parse json bad }
            restored_ifs=$ifs
            outer=$1
            true
        "#
                )
                .unwrap(),
            0
        );
        assert_eq!(
            value(&shell, b"controls"),
            Value::Vector(
                ["argument", "7", "/usr/bin", "a", "b"]
                    .map(|s| Value::String(s.into()))
                    .to_vec()
            )
        );
        for name in [b"a", b"b"] {
            assert_eq!(
                value(&shell, name),
                Value::Vector(
                    ["changed-in-call", "fresh"]
                        .map(|s| Value::String(s.into()))
                        .to_vec()
                )
            );
        }
        assert_eq!(
            value(&shell, b"c"),
            Value::Vector(
                ["before", "after"]
                    .map(|s| Value::String(s.into()))
                    .to_vec()
            )
        );
        assert_eq!(
            value(&shell, b"original_path"),
            Value::String("/bin:/usr/bin".into())
        );
        assert_eq!(value(&shell, b"original_ifs"), Value::String(" ".into()));
        assert_eq!(value(&shell, b"restored_ifs"), Value::String(" ".into()));
        assert_eq!(value(&shell, b"outer"), Value::String("outer".into()));
        assert_eq!(
            value(&shell, b"project_value"),
            Value::String("after".into())
        );
        assert_eq!(
            value(&shell, b"project:path"),
            Value::String("/not-on-search-path".into())
        );
    }
}

#[test]
fn namespace_lambda_retains_root_fallback_across_named_calls() {
    for dialect in DIALECTS {
        let mut shell = native_shell(dialect);
        assert_eq!(shell.run(br#"
            x=first
            fn read-root { yield {{$x, $#introduced_later}} }
            fn write-root { x=invocation; yield $x }
            namespace m {
                x=local
                fn read-local { yield $x }
                fn read-fallback { yield {{$fallback, $#introduced_later}} }
            }
            fallback=captured
            namespace n {
                x=hidden-root
                import m read-local read-fallback
                run=lam{
                    root_before={read-root}
                    root_write={write-root}
                    root_after={read-root}
                    local={read-local}
                    fallback_view={read-fallback}
                    namespace m { explicit=$fallback; :get missing {{:}} } || recovered=yes
                    yield {{$root_before, $root_write, $root_after, $local, $fallback_view, $x, $'m:explicit', $recovered}}
                }
            }
            x=second
            fallback=live
            introduced_later=yes
            import n run
            first={ $run }
            second={ $run }
            x_after=$x
            true
        "#).unwrap(), 0, "{dialect:?}");
        let text = |text: &str| Value::String(text.into());
        let result = Value::Vector(vec![
            Value::Vector(vec![text("first"), text("0")]),
            text("invocation"),
            Value::Vector(vec![text("invocation"), text("0")]),
            text("local"),
            Value::Vector(vec![text("captured"), text("0")]),
            text("hidden-root"),
            text("live"),
            text("yes"),
        ]);
        assert_eq!(value(&shell, b"first"), result, "{dialect:?}");
        assert_eq!(value(&shell, b"second"), result, "{dialect:?}");
        assert_eq!(value(&shell, b"x_after"), text("second"), "{dialect:?}");
    }
}

#[test]
fn namespace_paths_select_only_the_requested_member() {
    for dialect in DIALECTS {
        let mut shell = native_shell(dialect);
        assert_eq!(shell.run(b"
            namespace n { '\xff'=bad; good=yes; nil={:parse json null}; fn get-good { yield $good } }
            handle={namespace n}
            namespace other {}
            unrelated={namespace other}
            name={:get name $handle}
            good={:get {{variables, good}} $handle}
            gotten_null={:get {{1, variables, nil}} backup {{$handle}}}
            gotten_missing={:get {{1, variables, missing}} backup {{$handle}}}
            has_value={:has? {{1, variables, good}} {{$handle}}}
            has_null={:has? {{1, variables, nil}} {{$handle}}}
            has_missing={:has? {{1, variables, missing}} {{$handle}}}
            exact_handle={:has? $handle {{$handle}}}
            other_handle={:has? $unrelated {{$handle}}}
            subscript=$handle(variables, good)
            getter={:get {{functions, get-good}} $handle}
            from_function={ $getter }
            mapping={:get variables $handle} || bad_mapping=unrepresentable
            true
        ").unwrap(), 0, "{dialect:?}");
        for (name, expected) in [
            ("name", "n"),
            ("good", "yes"),
            ("subscript", "yes"),
            ("from_function", "yes"),
            ("gotten_missing", "backup"),
            ("bad_mapping", "unrepresentable"),
        ] {
            assert_eq!(
                value(&shell, name.as_bytes()),
                Value::String(expected.into()),
                "{dialect:?}: {name}"
            );
        }
        assert_eq!(value(&shell, b"gotten_null"), Value::Null, "{dialect:?}");
        for (name, expected) in [
            ("has_value", true),
            ("has_null", true),
            ("has_missing", false),
            ("exact_handle", true),
            ("other_handle", false),
        ] {
            assert_eq!(
                value(&shell, name.as_bytes()),
                Value::Bool(expected),
                "{dialect:?}: {name}"
            );
        }
    }
}

fn inherited_child(dialect: &str, script: &str) -> std::process::Output {
    common::rcrs_command()
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["--dialect", dialect, "--structured-data", "-c", script])
        .output()
        .unwrap()
}

#[test]
fn native_children_inherit_definition_grammar_and_context() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = inherited_child(
            dialect,
            r#"
            dynamic=parent
            fn live { printf '%s\n' outer }
            namespace dep {
                word=imported
                fn show { printf '%s\n' $word }
            }
            namespace app {
                import dep show word
                import rcrs to
                fn run {
                    if (false) { exit 9 } else { to json {{$dynamic, $word}} }
                    if (false) { exit 9 }
                    if not { show }
                }
            }
            import app run
            callback=lam{ printf '%s\n' unexpected }
            fn converted=lam{ printf '%s\n' converted }
            dynamic=child $0 -c 'run; converted'
            dynamic=override $0 -c 'run; converted; if (~ $#callback 0) { printf ''%s\n'' local }'
            fn app:run { printf '%s\n' replaced }
            $0 -c run
            fn app:run
            $0 -c 'if (~ $#callback 0) { printf ''%s\n'' absent }; run || printf ''%s\n'' removed' >[2]/dev/null
        "#,
        );
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"[\"child\",\"imported\"]\nimported\nconverted\n[\"override\",\"imported\"]\nimported\nconverted\nlocal\nreplaced\nabsent\nremoved\n", "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn structured_exports_follow_current_binding() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = inherited_child(
            dialect,
            r#"
            local={{secret: true}}
            cfg={{port: 443}}
            export cfg
            $0 -c ':to json $cfg; if (~ $#local 0) { printf ''%s\n'' local }'
            cfg={{port: 8443}}
            $0 -c ':to json $cfg; cfg={{port: 80}}; $0 -c '':to json $cfg'''
            cfg=(ordinary 'two words')
            $0 -c 'printf ''<%s>\n'' $cfg; cfg={{port: 81}}; $0 -c '':to json $cfg'''
            cfg=()
            $0 -c 'printf ''%s\n'' $#cfg'
            cfg={{port: 8443}}
            export -n cfg
            $0 -c 'printf ''%s\n'' $#cfg'
            :to json $cfg
            namespace settings { cfg={{port: 90}} }
            import settings cfg
            export settings:cfg
            settings:cfg={{port: 91}} $0 -c ':to json $cfg'
            $0 -c ':to json $''settings:cfg'''
            export -n settings:cfg
            $0 -c 'printf ''%s\n'' $#''settings:cfg'''
            namespace settings { other={{port: 92}} }
            import settings other
            export other
            $0 -c ':to json $other'
            export -n other
            $0 -c 'printf ''%s\n'' $#''settings:other'''
        "#,
        );
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"{\"port\":443}\nlocal\n{\"port\":8443}\n{\"port\":80}\n<ordinary>\n<two words>\n{\"port\":81}\n0\n0\n{\"port\":8443}\n{\"port\":91}\n{\"port\":90}\n0\n{\"port\":92}\n0\n", "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn structured_exports_reject_local_values_before_marking_or_launching() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = inherited_child(
            dialect,
            r#"
            bad=lam{ true }
            export bad || printf '%s\n' rejected
            bad={{safe: true}}
            $0 -c 'printf ''%s\n'' $#bad'
            namespace project { value=1 }
            ns={namespace project}
            mixed=(-v {{nested: $ns}})
            export mixed || printf '%s\n' mixed
            cfg={{safe: true}}
            export cfg
            cfg={{nested: $ns}} /usr/bin/printf '%s\n' unexpected || printf '%s\n' blocked
            :to json $cfg
            cfg=$ns
            export -n cfg
            $0 -c 'printf ''%s\n'' $#cfg'
        "#,
        );
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout, b"rejected\n0\nmixed\nblocked\n{\"safe\":true}\n0\n",
            "{dialect}: {output:?}"
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).lines().count(),
            3,
            "{dialect}: {output:?}"
        );
    }
}

#[test]
fn child_environment_keeps_classic_word_bytes_and_reserves_only_the_wire_entry() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    for (dialect, encoded, original) in [
        (
            "plan9port",
            b"a\x01\xff\x02\x01".as_slice(),
            b"a\n\xff\x02\n\n".as_slice(),
        ),
        (
            "rakitzis",
            b"a\x01\xff\x02\x01\x02\x02\x01".as_slice(),
            b"a\n\xff\x01\x02\n\n".as_slice(),
        ),
    ] {
        let output = common::rcrs_command()
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("words", OsString::from_vec(encoded.to_vec()))
            .args(["--dialect", dialect, "--structured-data", "-c", r#"
                'rcrs#child'=word
                'rcrs#child#ordinary'=prefixed
                'fn#plain'=number-sign
                fn_plain=underscore
                'bad=key'=cannot-export
                NUL_WORD=$nul
                /usr/bin/printenv words
                $0 -c 'printf ''%s\n'' $words $''rcrs#child'' $''rcrs#child#ordinary'' $''fn#plain'' $fn_plain $#NUL_WORD'
            "#])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            [
                encoded,
                b"\n",
                original,
                b"word\nprefixed\nnumber-sign\nunderscore\n0\n"
            ]
            .concat(),
            "{dialect}: {output:?}"
        );
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn exported_root_values_follow_the_visible_capture_frame() {
    for dialect in ["plan9port", "rakitzis"] {
        let output = inherited_child(
            dialect,
            r#"
            child=$0
            cfg={{scope: captured}}
            callback=lam{ $child -c ':to json $cfg' }
            cfg={{scope: live}}
            export cfg
            $callback
            replace=lam{ cfg=(ordinary 'two words'); $child -c 'printf ''<%s>\n'' $cfg' }
            $replace
            $0 -c ':to json $cfg'
        "#,
        );
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            output.stdout,
            b"{\"scope\":\"captured\"}\n<ordinary>\n<two words>\n{\"scope\":\"live\"}\n",
            "{dialect}: {output:?}"
        );
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn native_child_state_round_trips_across_environment_chunks() {
    // Exceeds both the 32-KiB transport chunk threshold and Linux's 128-KiB
    // maximum for a single environment string, even with compact UTF-8 encoding.
    let body = "a".repeat(140_000);
    let script = format!("fn wide {{ value='{body}'; printf '%s\\n' $#value }}; $0 -c wide");
    for dialect in ["plan9port", "rakitzis"] {
        let output = inherited_child(dialect, &script);
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, b"1\n", "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}

#[test]
fn native_child_state_round_trips_non_utf8_function_bytes() {
    for dialect in ["plan9port", "rakitzis"] {
        let mut script = Vec::new();
        script.extend_from_slice(b"fn raw { printf '%s' '");
        script.extend_from_slice(&[0xff, 0xfe, b'Z']);
        script.extend_from_slice(b"' }; $0 -c raw");
        let output = common::rcrs_command()
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args(["--dialect", dialect, "--structured-data", "-s"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                child.stdin.take().unwrap().write_all(&script)?;
                child.wait_with_output()
            })
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(output.stdout, [0xff, 0xfe, b'Z'], "{dialect}: {output:?}");
        assert!(output.stderr.is_empty(), "{dialect}: {output:?}");
    }
}
