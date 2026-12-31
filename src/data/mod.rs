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
    Namespace(u64),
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
            (Self::Function(a), Self::Function(b)) | (Self::Namespace(a), Self::Namespace(b)) => {
                a == b
            }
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
        "rcrs" | "rcrs-v1" => {
            let legacy = format == "rcrs-v1";
            if let Some(version) = native_version(bytes)
                && version != if legacy { b"1" } else { b"2" }
            {
                return Err(format!("{format}: incompatible native data format version"));
            }
            native::document(text, legacy).map_err(|error| error.to_string())
        }
        "json" => adapters::json(text),
        "yaml" => adapters::yaml(text),
        "toml" => adapters::toml(text),
        _ => return Err(format!("unknown data format {format:?}")),
    };
    value.map_err(|error| format!("{format}: {error}"))
}

const NATIVE_HEADER_PREFIX: &[u8] = b"# rcrs-data-format:";
const NATIVE_HEADER: &str = "# rcrs-data-format: 2\n";

fn native_version(bytes: &[u8]) -> Option<&[u8]> {
    bytes
        .split(|&byte| byte == b'\n')
        .next()?
        .strip_prefix(NATIVE_HEADER_PREFIX)
        .map(<[u8]>::trim_ascii)
}

/// Parse a standalone input stream. An explicit text parse selects the named
/// grammar, while an unversioned file that is ambiguous between the old and
/// current native grammars requires the caller to identify its format.
pub fn parse_document(format: &str, bytes: &[u8]) -> Result<Value, String> {
    let current = parse(format, bytes);
    if format == "rcrs"
        && native_version(bytes).is_none()
        && let Ok(previous) = parse("rcrs-v1", bytes)
    {
        match &current {
            Ok(value) if value != &previous => {
                return Err("rcrs: ambiguous unversioned document; specify rcrs-v1 for legacy data or add the rcrs-data-format: 2 header for current data".into());
            }
            Err(_) => {
                return Err("rcrs: legacy native document; specify rcrs-v1 to read it".into());
            }
            _ => {}
        }
    }
    current
}

/// Encode a complete native document with its version marker. Other formats
/// already identify their syntax through their explicitly selected format.
pub fn encode_document(format: &str, value: &Value) -> Result<String, String> {
    let data = encode(format, value)?;
    Ok(if format == "rcrs" {
        format!("{NATIVE_HEADER}{data}")
    } else {
        data
    })
}

pub fn encode_pretty_document(value: &Value) -> Result<String, String> {
    Ok(format!("{NATIVE_HEADER}{}", encode_pretty(value)?))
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
    pub colon_span: Option<Range<usize>>,
    pub comma_span: Option<Range<usize>>,
}

/// Read a native dictionary starting at byte zero, allowing subsequent bytes.
/// The returned length includes the closing braces. Spans are byte offsets.
pub fn native_dictionary_prefix(bytes: &[u8]) -> Result<(Vec<NativeEntry>, usize), String> {
    native_dictionary_prefix_versioned(bytes).map(|(entries, length, _)| (entries, length))
}

fn dictionary_text(bytes: &[u8]) -> &str {
    let bytes = &bytes[..bytes.len().min(MAX_INPUT_BYTES)];
    // Executable shell source following the dictionary need not be UTF-8.
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap(),
    }
}

/// Read an explicitly current dictionary before its preference version field
/// has been written (the migration's intermediate text can be ambiguous).
pub fn native_current_dictionary_prefix(bytes: &[u8]) -> Result<(Vec<NativeEntry>, usize), String> {
    native::dictionary_prefix(dictionary_text(bytes), false).map_err(|error| error.to_string())
}

/// Read a profile dictionary and identify which grammar it used. The version
/// field is reserved by the profile format; other keys remain ordinary data.
pub fn native_dictionary_prefix_versioned(
    bytes: &[u8],
) -> Result<(Vec<NativeEntry>, usize, bool), String> {
    let text = dictionary_text(bytes);
    let current = native::dictionary_prefix(text, false);
    let old = native::dictionary_prefix(text, true);
    fn version(entries: &[NativeEntry]) -> Option<&Value> {
        entries
            .iter()
            .find(|entry| entry.key == "version")
            .map(|entry| &entry.value)
    }
    match (current, old) {
        (Ok((current, current_length)), Ok((previous, previous_length))) => {
            let current_version = version(&current);
            let previous_version = version(&previous);
            let current_supported = current_version == Some(&Value::Number("2".into()));
            let previous_supported = previous_version == Some(&Value::Number("1".into()));
            // Actual supported versions take priority over coincidental
            // occurrences of the reserved key under the other grammar.
            if current_supported != previous_supported {
                return Ok(if current_supported {
                    (current, current_length, false)
                } else {
                    (previous, previous_length, true)
                });
            }
            // If only one grammar carries a version field, let the profile
            // validator report its unsupported value if necessary.
            if current_version.is_some() != previous_version.is_some() {
                return Ok(if current_version.is_some() {
                    (current, current_length, false)
                } else {
                    (previous, previous_length, true)
                });
            }
            if current_length != previous_length
                || !current
                    .iter()
                    .map(|entry| (&entry.key, &entry.value))
                    .eq(previous.iter().map(|entry| (&entry.key, &entry.value)))
            {
                let message = if current_version.is_some() {
                    "ambiguous preferences version fields; reformat the version field and quote ambiguous keys to select version 1 or version: 2"
                } else {
                    "ambiguous unversioned preferences dictionary; specify version 1 or version: 2"
                };
                return Err(message.into());
            }
            Ok((current, current_length, false))
        }
        (Ok((entries, length)), Err(_)) => Ok((entries, length, false)),
        (Err(current), Ok((entries, length))) => {
            // An apparent current version marker with broken punctuation
            // must not become an unknown legacy key. An actual legacy
            // version field disambiguates that key, and longer colon-
            // containing names remain ordinary legacy keys.
            if version(&entries).is_none()
                && entries
                    .iter()
                    .any(|entry| &text[entry.key_span.clone()] == "version:")
            {
                return Err(current.to_string());
            }
            Ok((entries, length, true))
        }
        (Err(current), Err(_)) => Err(current.to_string()),
    }
}

/// Convert a validated legacy profile dictionary to current grammar, keeping
/// comments and whitespace, including inside nested values.
pub fn migrate_legacy_dictionary(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "data input exceeds the {MAX_INPUT_BYTES}-byte limit"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    native::migrate_dictionary(text).map_err(|error| error.to_string())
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
