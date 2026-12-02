use std::collections::{HashMap, HashSet};
use std::str::Chars;

use num_bigint::BigInt;
use yaml_rust2::parser::{Event, Parser, Tag};
use yaml_rust2::scanner::{Marker, TScalarStyle};

use crate::data::{MAX_DEPTH, NonFinite, Value, is_number};

const MAX_NODES: usize = 200_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const CORE: &str = "tag:yaml.org,2002:";

pub(in crate::data) fn read(text: &str) -> Result<Value, String> {
    let mut reader = Reader {
        parser: Parser::new_from_str(text),
        anchors: HashMap::new(),
        used: Size::default(),
    };
    reader.expect(Event::StreamStart)?;
    reader.expect(Event::DocumentStart)?;
    let value = reader.node(0)?;
    reader.expect(Event::DocumentEnd)?;
    let (event, mark) = reader.next()?;
    if event != Event::StreamEnd {
        return Err(at(mark, "expected exactly one YAML document"));
    }
    Ok(value.value)
}

#[derive(Clone, Copy, Default)]
struct Size {
    nodes: usize,
    bytes: usize,
    height: usize,
}

impl Size {
    fn add(&mut self, child: Self) {
        self.nodes = self.nodes.saturating_add(child.nodes);
        self.bytes = self.bytes.saturating_add(child.bytes);
        self.height = self.height.max(child.height + 1);
    }
}

#[derive(Clone)]
struct Node {
    value: Value,
    size: Size,
}

struct Reader<'a> {
    parser: Parser<Chars<'a>>,
    anchors: HashMap<usize, Node>,
    used: Size,
}

fn at(mark: Marker, message: impl AsRef<str>) -> String {
    format!(
        "line {}, column {}: {}",
        mark.line(),
        mark.col() + 1,
        message.as_ref()
    )
}

impl Reader<'_> {
    fn next(&mut self) -> Result<(Event, Marker), String> {
        self.parser.next_token().map_err(|error| error.to_string())
    }

    fn peek(&mut self) -> Result<&Event, String> {
        self.parser
            .peek()
            .map(|(event, _)| event)
            .map_err(|error| error.to_string())
    }

    fn expect(&mut self, expected: Event) -> Result<(), String> {
        let (actual, mark) = self.next()?;
        if actual == expected {
            Ok(())
        } else {
            Err(at(mark, format!("expected {expected:?}")))
        }
    }

    fn charge(&mut self, size: Size, mark: Marker) -> Result<(), String> {
        self.used.add(size);
        if self.used.nodes > MAX_NODES || self.used.bytes > MAX_BYTES {
            Err(at(mark, "YAML expansion exceeds the data budget"))
        } else {
            Ok(())
        }
    }

    fn node(&mut self, depth: usize) -> Result<Node, String> {
        let (event, mark) = self.next()?;
        if depth >= MAX_DEPTH {
            return Err(at(mark, "data nesting limit exceeded"));
        }
        let mut size = Size {
            nodes: 1,
            ..Size::default()
        };
        let (anchor, value) = match event {
            Event::Alias(id) => {
                let size = self
                    .anchors
                    .get(&id)
                    .ok_or_else(|| at(mark, "cyclic or unavailable YAML alias"))?
                    .size;
                if depth + size.height >= MAX_DEPTH {
                    return Err(at(mark, "data nesting limit exceeded"));
                }
                self.charge(size, mark)?;
                return Ok(self.anchors[&id].clone());
            }
            Event::Scalar(text, style, anchor, tag) => {
                size.bytes = text.len();
                self.charge(size, mark)?;
                let value =
                    scalar(text, style, tag.as_ref()).map_err(|message| at(mark, message))?;
                (anchor, value)
            }
            Event::SequenceStart(anchor, tag) => {
                collection_tag(tag.as_ref(), "seq").map_err(|message| at(mark, message))?;
                self.charge(size, mark)?;
                let mut values = Vec::new();
                while self.peek()? != &Event::SequenceEnd {
                    let node = self.node(depth + 1)?;
                    size.add(node.size);
                    values.push(node.value);
                }
                self.next()?;
                (anchor, Value::Vector(values))
            }
            Event::MappingStart(anchor, tag) => {
                collection_tag(tag.as_ref(), "map").map_err(|message| at(mark, message))?;
                self.charge(size, mark)?;
                let mut entries = Vec::new();
                let mut keys = HashSet::new();
                while self.peek()? != &Event::MappingEnd {
                    let key = self.node(depth + 1)?;
                    size.add(key.size);
                    let Value::String(key) = key.value else {
                        return Err(at(mark, "YAML dictionary keys must be strings"));
                    };
                    if !keys.insert(key.clone()) {
                        return Err(at(mark, format!("duplicate key {key:?}")));
                    }
                    let value = self.node(depth + 1)?;
                    size.add(value.size);
                    entries.push((key, value.value));
                }
                self.next()?;
                (anchor, Value::Dict(entries))
            }
            _ => return Err(at(mark, "expected a YAML value")),
        };
        let node = Node { value, size };
        if anchor != 0 {
            // The additional anchor copy also counts toward the budget.
            self.charge(size, mark)?;
            self.anchors.insert(anchor, node.clone());
        }
        Ok(node)
    }
}

fn collection_tag(tag: Option<&Tag>, kind: &str) -> Result<(), String> {
    match tag {
        None => Ok(()),
        Some(tag) if tag.handle.is_empty() && tag.suffix == "!" => Ok(()),
        Some(tag) if tag.handle == CORE && tag.suffix == kind => Ok(()),
        Some(tag) => Err(unsupported_tag(tag)),
    }
}

fn unsupported_tag(tag: &Tag) -> String {
    format!("unsupported YAML tag {}{}", tag.handle, tag.suffix)
}

fn scalar(text: String, style: TScalarStyle, tag: Option<&Tag>) -> Result<Value, String> {
    let requested = match tag {
        None if style == TScalarStyle::Plain => None,
        None => return Ok(Value::String(text)),
        Some(tag) if tag.handle.is_empty() && tag.suffix == "!" => {
            return Ok(Value::String(text));
        }
        Some(tag) if tag.handle == CORE => Some(tag.suffix.as_str()),
        Some(tag) => return Err(unsupported_tag(tag)),
    };
    if requested == Some("str") {
        return Ok(Value::String(text));
    }
    let identified = resolve(&text);
    match (requested, identified) {
        (None, None) => Ok(Value::String(text)),
        (None, Some((_, value))) => Ok(value),
        (Some(tag), Some((kind, value))) if kind == tag || kind == "int" && tag == "float" => {
            Ok(value)
        }
        (Some(tag @ ("null" | "bool" | "int" | "float")), _) => {
            Err(format!("invalid YAML {tag} scalar {text:?}"))
        }
        (Some(_), _) => Err(unsupported_tag(tag.expect("requested tag"))),
    }
}

fn resolve(text: &str) -> Option<(&'static str, Value)> {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Some(("null", Value::Null)),
        "true" | "True" | "TRUE" => return Some(("bool", Value::Bool(true))),
        "false" | "False" | "FALSE" => return Some(("bool", Value::Bool(false))),
        ".nan" | ".NaN" | ".NAN" => return Some(("float", Value::NonFinite(NonFinite::NaN))),
        _ => {}
    }
    let magnitude = text.strip_prefix(['+', '-']).unwrap_or(text);
    if matches!(magnitude, ".inf" | ".Inf" | ".INF") {
        return Some((
            "float",
            Value::NonFinite(if text.starts_with('-') {
                NonFinite::NegativeInfinity
            } else {
                NonFinite::PositiveInfinity
            }),
        ));
    }
    for (prefix, radix) in [("0o", 8), ("0x", 16)] {
        if let Some(digits) = text.strip_prefix(prefix) {
            if !digits.bytes().all(|byte| char::from(byte).is_digit(radix)) {
                return None;
            }
            let value = BigInt::parse_bytes(digits.as_bytes(), radix)?;
            return Some(("int", Value::Number(value.to_string())));
        }
    }
    let number = normalize_decimal(text)?;
    let kind = if text.contains(['.', 'e', 'E']) {
        "float"
    } else {
        "int"
    };
    Some((kind, Value::Number(number)))
}

// YAML core accepts convenient decimal spelling such as +01, .5, and 2.
// Normalize that spelling to the exact decimal token used by the data model.
fn normalize_decimal(text: &str) -> Option<String> {
    let negative = text.starts_with('-');
    let text = text.strip_prefix(['+', '-']).unwrap_or(text);
    let exponent_start = text.find(['e', 'E']).unwrap_or(text.len());
    let (mantissa, exponent) = text.split_at(exponent_start);
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if integer.is_empty() && fraction.is_empty() {
        return None;
    }
    if !integer
        .bytes()
        .chain(fraction.bytes())
        .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let mut normalized = String::new();
    if negative {
        normalized.push('-');
    }
    let integer = integer.trim_start_matches('0');
    normalized.push_str(if integer.is_empty() { "0" } else { integer });
    if mantissa.contains('.') {
        normalized.push('.');
        normalized.push_str(if fraction.is_empty() { "0" } else { fraction });
    }
    normalized.push_str(exponent);
    is_number(&normalized).then_some(normalized)
}
