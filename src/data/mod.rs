//! Structured shell values and their external data formats.
use num_bigint::BigInt;
use std::ops::Range;

mod adapters;
mod native;
pub mod operations;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NonFinite {
    NaN,
    PositiveInfinity,
    NegativeInfinity,
}

#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    String(String),
    /// A shell string whose bytes may not be valid UTF-8.
    Bytes(Vec<u8>),
    /// A finite number in JSON decimal notation, preserved without rounding.
    Number(String),
    Vector(Vec<Value>),
    Dict(Vec<(String, Value)>),
    Function(u64),
    /// A TOML date/time in its lexical representation.
    DateTime(String),
    NonFinite(NonFinite),
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::String(a), Self::String(b)) | (Self::DateTime(a), Self::DateTime(b)) => a == b,
            (Self::Bytes(a), Self::Bytes(b)) => a == b,
            (Self::Bytes(a), Self::String(b)) | (Self::String(b), Self::Bytes(a)) => {
                a == b.as_bytes()
            }
            (Self::Number(a), Self::Number(b)) => {
                a == b
                    || matches!((decimal_parts(a), decimal_parts(b)),
                        (Some(a), Some(b)) if a == b)
            }
            (Self::Vector(a), Self::Vector(b)) => a == b,
            (Self::Dict(a), Self::Dict(b)) => {
                // Compare logical entries rather than presentation order.
                // Sorting avoids repeatedly scanning a large dictionary.
                let mut a: Vec<_> = a.iter().collect();
                let mut b: Vec<_> = b.iter().collect();
                a.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                b.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                a == b
            }
            (Self::Function(a), Self::Function(b)) => a == b,
            (Self::NonFinite(a), Self::NonFinite(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Value {}

/// Normalize a decimal to a sign, significant digits, and a power of ten.
/// Do not expand the exponent into zeroes, even for extremely large numbers.
fn decimal_parts(number: &str) -> Option<(bool, String, BigInt)> {
    let (negative, number) = number
        .strip_prefix('-')
        .map_or((false, number), |n| (true, n));
    let (mantissa, exponent) = match number.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<BigInt>().ok()?),
        None => (number, BigInt::ZERO),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return Some((false, "0".into(), BigInt::ZERO));
    }
    let trimmed = significant.trim_end_matches('0');
    let exponent = exponent - fraction.len() + (significant.len() - trimmed.len());
    Some((negative, trimmed.into(), exponent))
}

pub fn parse(format: &str, bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "{format}: data input exceeds the {MAX_INPUT_BYTES}-byte limit"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|error| format!("{format}: {error}"))?;
    let value = match format {
        "rcrs" => native::document(text).map_err(|error| error.to_string()),
        "json" => adapters::json(text),
        "yaml" => adapters::yaml(text),
        "toml" => adapters::toml(text),
        _ => return Err(format!("unknown data format {format:?}")),
    };
    value.map_err(|error| format!("{format}: {error}"))
}

pub fn encode(format: &str, value: &Value) -> Result<String, String> {
    adapters::encode(format, value)
}

/// Encode the native data document with indentation and one entry per line.
pub fn encode_pretty(value: &Value) -> Result<String, String> {
    adapters::encode_pretty(value)
}

/// One top-level native dictionary entry, retaining its key and value spelling.
#[derive(Clone, Debug)]
pub struct NativeEntry {
    pub key: String,
    pub value: Value,
    pub key_span: Range<usize>,
    pub value_span: Range<usize>,
}

/// Read a native dictionary starting at byte zero, allowing subsequent bytes.
/// The returned length includes the closing braces. Spans are byte offsets.
pub fn native_dictionary_prefix(bytes: &[u8]) -> Result<(Vec<NativeEntry>, usize), String> {
    let bytes = &bytes[..bytes.len().min(MAX_INPUT_BYTES)];
    // Executable shell source following the dictionary need not be UTF-8.
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap(),
    };
    native::dictionary_prefix(text).map_err(|error| error.to_string())
}

/// Recognize the typed scalar spellings shared by executable structured
/// literals and passive native documents. Other tokens remain strings.
pub(crate) fn typed_scalar(token: &str) -> Option<Value> {
    match token {
        "null" => Some(Value::Null),
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        _ if is_number(token) => Some(Value::Number(token.to_owned())),
        _ => None,
    }
}

fn is_number(token: &str) -> bool {
    // Whitespace belongs to the reader, not to a token.
    matches!(token.as_bytes().first(), Some(b'-' | b'0'..=b'9'))
        && !token.bytes().any(|byte| byte.is_ascii_whitespace())
        && serde_json::from_str::<serde_json::Number>(token).is_ok()
}

const MAX_DEPTH: usize = 128;
pub(crate) const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
