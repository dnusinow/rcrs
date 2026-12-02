use rcrs::data::{NonFinite, Value, encode, literal, parse};

#[test]
fn native_literals_keep_nested_lists_commas_and_quote_boundaries() {
    let text = b":{name 'Bob''s, place', ports [, 80, 443,,], flags [true null '' 'false'],} tail";
    let (value, end) = literal(text).expect("valid inline literal");
    assert_eq!(&text[end..], b" tail");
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
fn native_reader_reports_incomplete_and_malformed_inputs_separately() {
    assert!(literal(b":[a {b 'missing").unwrap_err().incomplete);
    assert!(!literal(b":[a } b]").unwrap_err().incomplete);
    assert!(
        literal(b":{a 1 'a' 2}")
            .unwrap_err()
            .message
            .contains("duplicate")
    );
    assert!(literal(b":{a,}").unwrap_err().message.contains("missing"));
    assert!(parse("rcrs", b":[a] :[b]").is_err());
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
    let left = parse("rcrs", b":{a 1.00, b [2 3]}").unwrap();
    let right = parse("rcrs", b":{b [2 3], a 100e-2}").unwrap();
    assert_eq!(left, right);
    assert_ne!(left, parse("rcrs", b":{b [3 2], a 1}").unwrap());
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
