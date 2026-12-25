use rcrs::data::{NonFinite, Value, encode, parse};

#[test]
fn native_documents_keep_nested_lists_commas_and_quote_boundaries() {
    let text =
        b"{{name: 'Bob''s, place', ports: {{80, 443,}}, flags: {{true, null, '', 'false',}},}}";
    let value = parse("rcrs", text).expect("valid native document");
    assert_eq!(
        encode("rcrs", &value).unwrap(),
        "{{'name': 'Bob''s, place', 'ports': {{80, 443}}, 'flags': {{true, null, '', 'false'}}}}"
    );
    let Value::Dict(fields) = &value else {
        panic!("expected dictionary");
    };
    assert_eq!(fields[0].1, Value::String("Bob's, place".into()));
    assert_eq!(
        fields[1].1,
        Value::Vector(vec![
            Value::Number("80".into()),
            Value::Number("443".into())
        ])
    );
    assert_eq!(
        fields[2].1,
        Value::Vector(vec![
            Value::Bool(true),
            Value::Null,
            Value::String(String::new()),
            Value::String("false".into())
        ])
    );
    assert_eq!(
        parse("rcrs", encode("rcrs", &value).unwrap().as_bytes()).unwrap(),
        value
    );
}

#[test]
fn native_reader_reports_malformed_collections_and_trailing_values() {
    for (input, message) in [
        ("{{a, {{b: 'missing", "unterminated quoted string"),
        ("{{a, } b}}", "adjacent closing braces"),
        ("{{a: 1, 'a': 2}}", "duplicate"),
        ("{{a:}}", "missing value"),
        ("{{a: 1}", "adjacent closing braces"),
        ("{{a}} {{b}}", "trailing content"),
    ] {
        let error = parse("rcrs", input.as_bytes()).unwrap_err();
        assert!(error.contains("byte") && error.contains(message), "{error}");
    }

    assert_eq!(
        parse("rcrs", b"# comment\n'42'").unwrap(),
        Value::String("42".into())
    );
}

#[test]
fn json_retains_order_precision_and_validates_keys() {
    let document = r#"{"z":123456789012345678901234567890.01234567890123456,"a":[null,true,"","💡"],"$serde_json::private::Number":"ordinary key"}"#.as_bytes();
    let value = parse("json", document).unwrap();
    assert_eq!(encode("json", &value).unwrap().as_bytes(), document);
    assert!(
        parse("json", br#"{"a":1,"\u0061":2}"#)
            .unwrap_err()
            .contains("duplicate")
    );
    assert!(parse("json", br#"["\uD800"]"#).is_err());
}

#[test]
fn yaml_core_resolves_scalars_and_expands_only_acyclic_aliases() {
    let document = b"name: &root {a: 0x13, b: .5, c: yes, d: null}\ncopy: *root\nnumber: 1e12345678901234567890";
    let value = parse("yaml", document).unwrap();
    assert_eq!(
        encode("json", &value).unwrap(),
        r#"{"name":{"a":19,"b":0.5,"c":"yes","d":null},"copy":{"a":19,"b":0.5,"c":"yes","d":null},"number":1e12345678901234567890}"#
    );
    assert_eq!(
        parse("yaml", encode("yaml", &value).unwrap().as_bytes()).unwrap(),
        value
    );
    assert!(parse("yaml", b"a: &a [*a]").is_err());
    assert!(parse("yaml", b"1: one").is_err());
    assert!(parse("yaml", b"a: 1\n'a': 2").is_err());
    assert!(parse("yaml", b"!custom abc").is_err());
    assert!(parse("yaml", b"---\na: 1\n---\nb: 2").is_err());
}

#[test]
fn toml_preserves_order_exact_decimals_and_date_time_kinds() {
    let doc = b"z = 1.234567890123456789\nlocal_date = 2026-11-30\nlocal_time = 23:45:11\nlocal_datetime = 2026-11-30T23:45:11\noffset_datetime = 2026-11-30T23:45:11+02:00\nnonfinite = -inf\n[dotted]\nthing = true";
    let value = parse("toml", doc).unwrap();
    let Value::Dict(fields) = &value else {
        panic!("expected table")
    };
    assert_eq!(
        fields[0],
        ("z".into(), Value::Number("1.234567890123456789".into()))
    );
    assert_eq!(fields[1].1, Value::DateTime("2026-11-30".into()));
    assert_eq!(fields[2].1, Value::DateTime("23:45:11".into()));
    assert_eq!(fields[3].1, Value::DateTime("2026-11-30T23:45:11".into()));
    assert_eq!(
        fields[4].1,
        Value::DateTime("2026-11-30T23:45:11+02:00".into())
    );
    assert_eq!(fields[5].1, Value::NonFinite(NonFinite::NegativeInfinity));
    assert_eq!(
        parse("toml", encode("toml", &value).unwrap().as_bytes()).unwrap(),
        value
    );
    assert!(encode("json", &value).unwrap_err().contains("local_date"));
    assert!(encode("rcrs", &value).unwrap_err().contains("local_date"));
}

#[test]
fn equality_is_exact_and_order_independent_only_for_dictionaries() {
    let left = parse("rcrs", b"{{a: 1.00, b: {{2, 3}}}}").unwrap();
    let right = parse("rcrs", b"{{b: {{2, 3}}, a: 100e-2}}").unwrap();
    assert_eq!(left, right);
    assert_ne!(left, parse("rcrs", b"{{b: {{3, 2}}, a: 1}}").unwrap());
    assert_ne!(
        parse("rcrs", b"9007199254740992").unwrap(),
        parse("rcrs", b"9007199254740993").unwrap()
    );
    let value = Value::Dict(vec![(
        "callback".into(),
        Value::Vector(vec![Value::Function(42)]),
    )]);
    assert!(encode("json", &value).unwrap_err().contains("callback[1]"));
}

#[test]
fn yaml_round_trips_unicode_line_separators_and_non_printable_characters() {
    let value = Value::String("a\u{0085}b\u{2028}c\u{2029}d\u{009f}".into());
    let printed = encode("yaml", &value).unwrap();
    assert_eq!(parse("yaml", printed.as_bytes()).unwrap(), value);
}

#[test]
fn readers_reject_oversized_documents_and_alias_expansion() {
    let oversized = " ".repeat(16 * 1024 * 1024 + 1);
    assert!(
        parse("json", format!("[{oversized}]").as_bytes())
            .unwrap_err()
            .contains("limit")
    );
    for format in ["rcrs", "rcrs-v1"] {
        assert!(
            parse(format, oversized.as_bytes())
                .unwrap_err()
                .contains("limit")
        );
    }
    let mut exponential = String::from("level0: &a0 [0]\n");
    for depth in 1..24 {
        let previous = depth - 1;
        exponential.push_str(&format!(
            "level{depth}: &a{depth} [*a{previous}, *a{previous}]\n"
        ));
    }
    assert!(
        parse("yaml", exponential.as_bytes())
            .unwrap_err()
            .contains("budget")
    );
}

#[test]
fn shell_strings_preserve_non_utf8_bytes_until_serialization() {
    use rcrs::core::Argument;
    use rcrs::data::operations::{operate, project};
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let filename = OsString::from_vec(b"a\xff b".to_vec());
    let value = Argument::Word(filename).to_value();
    assert_eq!(value, Value::Bytes(b"a\xff b".to_vec()));
    assert_eq!(project(&value).unwrap(), [b"a\xff b".to_vec()]);
    assert_eq!(
        operate(b"type", vec![value.clone()], |_, _| unreachable!()).unwrap(),
        Value::String("string".into())
    );
    let document = Value::Dict(vec![("files".into(), Value::Vector(vec![value]))]);
    for format in ["rcrs", "json", "yaml", "toml"] {
        let diagnostic = encode(format, &document).unwrap_err();
        assert!(diagnostic.contains("$.files[1]"), "{diagnostic}");
        assert!(diagnostic.contains("invalid UTF-8"), "{diagnostic}");
    }
}

#[test]
fn decimal_string_selectors_use_the_container_type() {
    use rcrs::data::operations::operate;

    let document = parse("rcrs", b"{{items: {{ {{2: selected}} }}, 2: root}}").unwrap();
    let path = parse("rcrs", b"{{items, '1', '2'}}").unwrap();
    let get = |selector, document| {
        operate(b"get", vec![selector, document], |_, _| unreachable!()).unwrap()
    };
    assert_eq!(
        get(path.clone(), document.clone()),
        Value::String("selected".into())
    );
    assert_eq!(
        get(Value::String("2".into()), document.clone()),
        Value::String("root".into())
    );
    let new = Value::String("changed".into());
    let changed = operate(
        b"assoc",
        vec![path.clone(), new.clone(), document],
        |_, _| unreachable!(),
    )
    .unwrap();
    assert_eq!(get(path, changed), new);
}

#[test]
fn scalar_conversions_preserve_types_spelling_and_precision() {
    use rcrs::data::operations::operate;

    let call = |name: &[u8], value| operate(name, vec![value], |_, _| unreachable!());
    let numeric = Value::String("-9007199254740993.000e0".into());
    let integer = call(b"to-integer", numeric.clone()).unwrap();
    assert_eq!(integer, Value::Number("-9007199254740993".into()));
    assert_eq!(call(b"to-string", integer).unwrap(), numeric);
    assert_eq!(
        call(b"integer?", Value::Number("4.43e2".into())).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        call(b"integer?", Value::Number("443.01".into())).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        call(b"finite?", Value::NonFinite(NonFinite::NaN)).unwrap(),
        Value::Bool(false)
    );
    assert!(call(b"to-number", Value::String(" 80".into())).is_err());
    assert!(call(b"to-integer", Value::Number("443.01".into())).is_err());

    assert_eq!(
        call(b"to-boolean", Value::String("false".into())).unwrap(),
        Value::Bool(false)
    );
    assert!(call(b"to-boolean", Value::String("FALSE".into())).is_err());
    let date = call(
        b"to-datetime",
        Value::String("2026-12-01T09:30:00-05:00".into()),
    )
    .unwrap();
    assert_eq!(call(b"datetime?", date.clone()).unwrap(), Value::Bool(true));
    assert_eq!(date, Value::DateTime("2026-12-01T09:30:00-05:00".into()));
    assert!(call(b"to-datetime", Value::String("2026-02-30".into())).is_err());
    assert!(call(b"to-string", Value::Vector(vec![])).is_err());
}

#[test]
fn converted_date_times_round_trip_with_toml_readers_and_writers() {
    use rcrs::data::operations::operate;

    for (source, canonical) in [
        ("07:32:00.1200", "07:32:00.12"),
        ("2026-12-01t09:30:00z", "2026-12-01T09:30:00Z"),
        ("2026-12-01 09:30:00-05:00", "2026-12-01T09:30:00-05:00"),
    ] {
        let converted = operate(
            b"to-datetime",
            vec![Value::String(source.into())],
            |_, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(converted, Value::DateTime(canonical.into()));
        let document = Value::Dict(vec![("time".into(), converted)]);
        let printed = encode("toml", &document).unwrap();
        assert_eq!(parse("toml", printed.as_bytes()).unwrap(), document);
        assert_eq!(
            parse("toml", format!("time = {source}").as_bytes()).unwrap(),
            document
        );
    }
}

#[test]
fn legacy_empty_dictionary_and_versioned_documents_are_distinct() {
    use rcrs::data::{encode_document, encode_pretty_document, parse_document};
    let dictionary = Value::Dict(Vec::new());
    let vector = Value::Vector(Vec::new());
    assert_eq!(parse("rcrs-v1", b"{{}}").unwrap(), dictionary);
    assert_eq!(parse("rcrs", b"{{:}}").unwrap(), dictionary);
    assert_eq!(parse("rcrs", b"{{}}").unwrap(), vector);
    assert!(
        parse_document("rcrs", b"{{}}")
            .unwrap_err()
            .contains("ambiguous")
    );
    assert_eq!(parse_document("rcrs-v1", b"{{}}").unwrap(), dictionary);
    assert_eq!(
        parse_document("rcrs", b"# rcrs-data-format: 2\n{{}}").unwrap(),
        vector
    );
    let legacy = parse("rcrs-v1", b"{{name demo children ({{}} (1 2))}}").unwrap();
    for doc in [
        encode_document("rcrs", &legacy).unwrap(),
        encode_pretty_document(&legacy).unwrap(),
    ] {
        assert!(doc.starts_with("# rcrs-data-format: 2\n"));
        assert_eq!(parse_document("rcrs", doc.as_bytes()).unwrap(), legacy);
    }
    assert_eq!(encode("rcrs", &dictionary).unwrap(), "{{:}}");
    assert_eq!(encode("rcrs", &vector).unwrap(), "{{}}");
    assert!(parse("rcrs", b"# rcrs-data-format: 1\n{{}}").is_err());
    assert!(encode("rcrs-v1", &legacy).is_err());
}

#[test]
fn native_readers_enforce_depth_and_roundtrip_exact_decimals() {
    for (format, open, close) in [("rcrs", "{{", "}}"), ("rcrs-v1", "(", ")")] {
        let at_limit = format!("{}0{}", open.repeat(127), close.repeat(127));
        assert!(parse(format, at_limit.as_bytes()).is_ok(), "{format}");
        let beyond_limit = format!("{}0{}", open.repeat(128), close.repeat(128));
        assert!(
            parse(format, beyond_limit.as_bytes())
                .unwrap_err()
                .contains("nesting limit"),
            "{format}"
        );
        let exact = "123456789012345678901234567890.01234567890123456789";
        let value = parse(format, exact.as_bytes()).unwrap();
        assert_eq!(encode("rcrs", &value).unwrap(), exact);
        assert_eq!(
            parse("rcrs", encode("rcrs", &value).unwrap().as_bytes()).unwrap(),
            value
        );
    }
}

#[test]
fn native_documents_do_not_parse_executable_expressions() {
    for bad in [
        "{{,one}}",
        "{{one,,two}}",
        "{{one, key: value}}",
        "{{key: value, orphan}}",
        "{{`{touch marker}}}",
        "{{$variable}}",
        "{{*{command}}}",
    ] {
        assert!(parse("rcrs", bad.as_bytes()).is_err(), "{bad}");
    }
    assert_eq!(
        parse("rcrs", b"{{'$variable', '`{touch marker}', '*{command}'}}").unwrap(),
        Value::Vector(vec![
            Value::String("$variable".into()),
            Value::String("`{touch marker}".into()),
            Value::String("*{command}".into())
        ])
    );
}

#[test]
fn recursive_projection_preserves_all_scalar_byte_representations() {
    use rcrs::data::NonFinite;
    use rcrs::data::operations::project;
    let value = Value::Dict(vec![
        ("empty".into(), Value::Vector(vec![])),
        (
            "nested".into(),
            Value::Dict(vec![(
                "key".into(),
                Value::Vector(vec![
                    Value::Null,
                    Value::Bool(true),
                    Value::Bool(false),
                    Value::Number("1.234567890123456789e99".into()),
                    Value::DateTime("2000-01-02T03:04:05Z".into()),
                    Value::NonFinite(NonFinite::NaN),
                    Value::NonFinite(NonFinite::PositiveInfinity),
                    Value::NonFinite(NonFinite::NegativeInfinity),
                    Value::String(String::new()),
                    Value::Bytes(b"x\xff\0\ny".to_vec()),
                ]),
            )]),
        ),
    ]);
    assert_eq!(
        project(&value).unwrap(),
        [
            b"empty".as_slice(),
            b"nested",
            b"key",
            b"null",
            b"true",
            b"false",
            b"1.234567890123456789e99",
            b"2000-01-02T03:04:05Z",
            b"nan",
            b"inf",
            b"-inf",
            b"",
            b"x\xff\0\ny"
        ]
        .map(<[u8]>::to_vec)
    );
    assert!(project(&Value::Vector(vec![Value::Null, Value::Function(0)])).is_err());
}

#[test]
fn operate_read_requires_shell_evaluator() {
    use rcrs::data::operations::operate;
    assert_eq!(
        operate(
            b"read",
            vec![
                Value::String("json".into()),
                Value::String("/rcrs-nonexistent-operate-read-check".into()),
            ],
            |_, _| unreachable!(),
        ),
        Err("read requires a shell evaluator".into())
    );
}

#[test]
fn read_accepts_structured_string_path_and_rejects_non_string_path() {
    use std::process::Command;

    let path = std::env::temp_dir().join(format!(
        "rcrs-read-structured-path-{}.json",
        std::process::id()
    ));
    std::fs::write(&path, br#"{"ok":true}"#).unwrap();
    let path_str = path.to_str().unwrap();
    let script = format!("p={{:parse json '\"{path_str}\"'}}; :read json $p |> :to json");
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "-c", &script])
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"{\"ok\":true}\n");

    let bad = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "-c", ":read json {:parse json 42}"])
        .output()
        .unwrap();
    assert!(!bad.status.success(), "{bad:?}");
}
