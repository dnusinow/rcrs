use rcrs::core::{Dialect, check, syntax::check_with_data};

const DIALECTS: [Dialect; 2] = [Dialect::Plan9Port, Dialect::Rakitzis];

#[test]
fn accepts_structured_literals_bindings_and_callable_arguments() {
    let source = br#"
ports := :[, 80,, 443,]
server := :{host 'localhost', ports [80 443,]}
callback := :fn { read json $1 }
cfg := $callback settings.json
host := get :[server host] $cfg
result=words{get :[server host] $cfg}
data emit rcrs :[{k 'a,''b'}, ['x,#' '$literal']]
filter :fn { 'has?' :[active] $1 } $cfg
named=':fn'
echo ':[ab]' [ab]* a,b >[2=1]
"#;
    for dialect in DIALECTS {
        check_with_data(source, dialect, true).unwrap();
    }
}

#[test]
fn rejects_invalid_bindings_and_preserves_legacy_grammar() {
    for dialect in DIALECTS {
        for source in [
            b"cfg := :{orphan,}".as_slice(),
            b"cfg := :[1 2} ",
            b"cfg := :[1] extra",
            b"cfg := read json settings.json | cat",
            b"cfg := read json settings.json &",
            b"printf '%s' words{get :[key] $cfg && false}",
        ] {
            let error = check_with_data(source, dialect, true).unwrap_err();
            assert!(!error.is_incomplete(), "{source:?}: {error}");
        }

        let legacy = b"glob=:[ab]; echo '{braces}' a,b [xy]* >[2=1]";
        assert_eq!(
            check_with_data(legacy, dialect, false),
            check(legacy, dialect)
        );
        check(legacy, dialect).unwrap();
    }
}

#[test]
fn incomplete_data_forms_can_continue_at_the_prompt() {
    for dialect in DIALECTS {
        for prefix in [
            b"cfg := :[1 [2".as_slice(),
            b"cfg := :{key 'partial",
            b"cfg := :fn {",
            b"target=words{get :[key] $cfg",
            b"cfg :=",
        ] {
            let error = check_with_data(prefix, dialect, true).unwrap_err();
            assert!(error.is_incomplete(), "{prefix:?}: {error}");
        }

        check_with_data(b"cfg :=\n:[1 2]", dialect, true).unwrap();
    }
}

#[test]
fn existing_plan9port_corpus_passes_without_the_extension() {
    check_with_data(
        include_bytes!("upstream/plan9port/test.rc"),
        Dialect::Plan9Port,
        false,
    )
    .unwrap();
}
