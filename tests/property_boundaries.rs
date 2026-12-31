//! Deterministic property-based boundary tests for pure parsing, quoting,
//! analysis, structured data adapters, and source formatting.

use rcrs::analysis::{self, Input, Options};
use rcrs::core::source_format::format_source;
use rcrs::core::syntax::check_with_data;
use rcrs::core::{Dialect, Shell};
use rcrs::data::{self, Value};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.usize(items.len())]
    }
}

fn rc_single_quote(word: &[u8]) -> Vec<u8> {
    let mut quoted = Vec::with_capacity(word.len() + 2);
    quoted.push(b'\'');
    for &byte in word {
        if byte == b'\'' {
            quoted.push(b'\'');
        }
        quoted.push(byte);
    }
    quoted.push(b'\'');
    quoted
}

fn gen_word_bytes(rng: &mut Rng) -> Vec<u8> {
    const INTERESTING: &[u8] =
        b"abc012'\" \t\n\r#$^(){}[]|><`*?~\\:=;,-_./\x01\x02\x1b\x7f\x80\xfe\xff";
    let len = rng.usize(24);
    (0..len)
        .map(|_| {
            if rng.usize(4) == 0 {
                // Arbitrary non-NUL byte
                1 + (rng.usize(255) as u8)
            } else {
                *rng.pick(INTERESTING)
            }
        })
        .collect()
}

fn gen_shell_noise(rng: &mut Rng) -> Vec<u8> {
    const TOKENS: &[&[u8]] = &[
        b"echo",
        b"if",
        b"else",
        b"not",
        b"for",
        b"while",
        b"switch",
        b"fn",
        b"lam{",
        b"{{",
        b"}}",
        b"|>",
        b"|",
        b"&&",
        b"||",
        b";",
        b"&",
        b"\n",
        b"\r\n",
        b"\\\n",
        b"'",
        b"''",
        b"`{",
        b"``",
        b"**{",
        b"$x",
        b"$#x",
        b"$^x",
        b"$\"x",
        b"(",
        b")",
        b"{",
        b"}",
        b">",
        b"<",
        b"<<EOF\n",
        b"EOF\n",
        b"# comment\n",
        b" ",
        b"\t",
        b"\xff\xfe",
        b"\x00",
    ];
    let count = rng.usize(28);
    let mut out = Vec::new();
    for _ in 0..count {
        out.extend_from_slice(rng.pick(TOKENS));
        if rng.usize(5) == 0 {
            out.push(b' ');
        }
    }
    out
}

fn gen_string(rng: &mut Rng) -> String {
    const CHARS: &[char] = &[
        'a', 'z', '0', '9', ' ', '\t', '\n', '\r', '\'', '"', '\\', '{', '}', '[', ']', ':', ',',
        '/', '-', '_', '.', '$', '#', 'é', '日', '🚀',
    ];
    let len = rng.usize(16);
    (0..len).map(|_| *rng.pick(CHARS)).collect()
}

fn gen_value(rng: &mut Rng, depth: usize) -> Value {
    let kind = if depth == 0 {
        rng.usize(4)
    } else {
        rng.usize(6)
    };
    match kind {
        0 => Value::Null,
        1 => Value::Bool(rng.usize(2) == 0),
        2 => {
            let sign = if rng.usize(2) == 0 { "" } else { "-" };
            let int_part = rng.next_u64() % 100_000;
            if rng.usize(2) == 0 {
                Value::Number(format!("{sign}{int_part}"))
            } else {
                let frac = rng.next_u64() % 10_000;
                Value::Number(format!("{sign}{int_part}.{frac}"))
            }
        }
        3 => Value::String(gen_string(rng)),
        4 => {
            let len = rng.usize(5);
            Value::Vector((0..len).map(|_| gen_value(rng, depth - 1)).collect())
        }
        _ => {
            let len = rng.usize(5);
            let mut entries = Vec::with_capacity(len);
            for idx in 0..len {
                let key = format!("k{idx}_{}", gen_string(rng));
                entries.push((key, gen_value(rng, depth - 1)));
            }
            Value::Dict(entries)
        }
    }
}

#[test]
fn rc_quoting_round_trips_arbitrary_non_nul_bytes_in_both_dialects() {
    let mut rng = Rng::new(0x5eed_cafe_0001);
    for case in 0..300 {
        let word = gen_word_bytes(&mut rng);
        let quoted = rc_single_quote(&word);
        let mut script = b"x=".to_vec();
        script.extend_from_slice(&quoted);
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            for native in [false, true] {
                let mut shell = Shell::new(dialect, "rcrs".into(), vec![]);
                shell.set_structured_data(native);
                shell
                    .run(&script)
                    .unwrap_or_else(|err| panic!("case {case} {dialect:?} native={native}: {err}"));
                let got = shell.variable(b"x").unwrap();
                assert_eq!(
                    got.len(),
                    1,
                    "case {case} {dialect:?} native={native}: expected 1 word"
                );
                use std::os::unix::ffi::OsStrExt;
                assert_eq!(
                    got[0].as_bytes(),
                    word.as_slice(),
                    "case {case} {dialect:?} native={native}"
                );
            }
        }
    }
}

#[test]
fn parser_and_analysis_never_panic_and_keep_spans_in_bounds() {
    let mut rng = Rng::new(0x5eed_cafe_0002);
    let mut inputs: Vec<Vec<u8>> = (0..400).map(|_| gen_shell_noise(&mut rng)).collect();
    // Adversarial nesting stress inputs
    for depth in [64, 160, 300] {
        inputs.push(b"{".repeat(depth));
        inputs.push(b"(".repeat(depth));
        inputs.push(b"{{".repeat(depth));
        let mut balanced = b"{ ".repeat(depth);
        balanced.extend_from_slice(b"true");
        balanced.extend_from_slice(&b" }".repeat(depth));
        inputs.push(balanced);
    }

    for (index, source) in inputs.iter().enumerate() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            for native in [false, true] {
                let _ = check_with_data(source, dialect, native);
                let report = analysis::analyze(
                    source,
                    Options {
                        dialect,
                        rc_compat: !native,
                    },
                    Input::File,
                );
                for diagnostic in &report.diagnostics {
                    assert!(
                        diagnostic.range.start <= diagnostic.range.end
                            && diagnostic.range.end <= source.len(),
                        "input {index} {dialect:?} native={native}: out-of-bounds range {:?} for len {}",
                        diagnostic.range,
                        source.len()
                    );
                }
            }
        }
    }
}

#[test]
fn structured_values_round_trip_through_json_and_native_documents() {
    let mut rng = Rng::new(0x5eed_cafe_0003);
    for case in 0..250 {
        let value = gen_value(&mut rng, 3);

        let json = data::encode_document("json", &value)
            .unwrap_or_else(|err| panic!("case {case} encode json: {err}"));
        let parsed_json = data::parse_document("json", json.as_bytes())
            .unwrap_or_else(|err| panic!("case {case} parse json {json:?}: {err}"));
        assert_eq!(parsed_json, value, "case {case} json round trip");

        let native = data::encode_document("rcrs", &value)
            .unwrap_or_else(|err| panic!("case {case} encode rcrs: {err}"));
        let parsed_native = data::parse_document("rcrs", native.as_bytes())
            .unwrap_or_else(|err| panic!("case {case} parse rcrs {native:?}: {err}"));
        assert_eq!(parsed_native, value, "case {case} native round trip");

        let pretty = data::encode_pretty_document(&value)
            .unwrap_or_else(|err| panic!("case {case} encode pretty: {err}"));
        let parsed_pretty = data::parse_document("rcrs", pretty.as_bytes())
            .unwrap_or_else(|err| panic!("case {case} parse pretty {pretty:?}: {err}"));
        assert_eq!(parsed_pretty, value, "case {case} pretty round trip");
    }
}

#[test]
fn exact_decimal_spellings_compare_equal_in_native_operations() {
    let mut rng = Rng::new(0x5eed_cafe_0004);
    let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), vec![]);
    shell.set_structured_data(true);

    let pairs = [
        ("0", "-0"),
        ("0", "0.000"),
        ("1", "1.0"),
        ("10", "1e1"),
        ("0.25", "25e-2"),
        (
            "999999999999999999999999999999",
            "999999999999999999999999999999.00",
        ),
    ];
    let no_call = |_, _| Err("unexpected callback".into());
    for (left, right) in pairs {
        let a = data::parse("json", left.as_bytes()).unwrap();
        let b = data::parse("json", right.as_bytes()).unwrap();
        let eq = data::operations::operate(b"eq?", vec![a, b], no_call).unwrap();
        assert_eq!(eq, Value::Bool(true), "{left} == {right}");
    }

    for _ in 0..100 {
        let n = (rng.next_u64() % 1_000_000) as i64 - 500_000;
        let zeros = rng.usize(4) + 1;
        let left = format!("{n}");
        let right = format!("{n}.{}", "0".repeat(zeros));
        let a = data::parse("json", left.as_bytes()).unwrap();
        let b = data::parse("json", right.as_bytes()).unwrap();
        assert_eq!(
            data::operations::operate(b"eq?", vec![a, b], no_call).unwrap(),
            Value::Bool(true),
            "{left} == {right}"
        );
    }
}

#[test]
fn format_adapters_handle_adversarial_inputs_without_panicking() {
    let mut rng = Rng::new(0x5eed_cafe_0005);
    let mut inputs: Vec<Vec<u8>> = (0..250).map(|_| gen_word_bytes(&mut rng)).collect();
    inputs.push(b"a: &a [*a, *a]\nb: &b [*a, *a]\nc: &c [*b, *b]\n".to_vec());
    inputs.push(b"[".repeat(256));
    inputs.push(b"{".repeat(256));
    inputs.push(b"1e9999999999999999999999".to_vec());

    for bytes in &inputs {
        for format in ["json", "toml", "yaml", "rcrs"] {
            let _ = data::parse(format, bytes);
        }
    }
}

#[test]
fn source_formatter_is_idempotent_on_generated_native_pipelines() {
    let mut rng = Rng::new(0x5eed_cafe_0006);
    let stages = [
        ":read json jobs.json",
        ":filter lam{ :get status $1 |> :eq? failed }",
        ":map lam{ :get name $1 }",
        ":select-keys {{name, status}}",
        ":to json",
    ];
    for case in 0..80 {
        let count = 1 + rng.usize(stages.len());
        let sep = if rng.usize(2) == 0 { " |> " } else { " |>\n" };
        let mut source = String::new();
        if rng.usize(2) == 0 {
            source.push_str("# generated pipeline\n");
        }
        for i in 0..count {
            if i > 0 {
                source.push_str(sep);
            }
            source.push_str(rng.pick(&stages));
        }
        source.push('\n');

        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let first = format_source(source.as_bytes(), dialect, true)
                .unwrap_or_else(|err| panic!("case {case} first format {source:?}: {err}"));
            let second = format_source(&first.bytes, dialect, true)
                .unwrap_or_else(|err| panic!("case {case} second format: {err}"));
            assert_eq!(
                second.bytes, first.bytes,
                "case {case} {dialect:?} not idempotent"
            );
        }
    }
}
