//! Dialect-specific encodings for Unix environment entries.
use super::Dialect;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

pub(super) fn decode_words(bytes: &[u8], dialect: Dialect) -> Vec<Vec<u8>> {
    if dialect == Dialect::Plan9Port {
        return bytes.split(|&byte| byte == 1).map(<[u8]>::to_vec).collect();
    }
    let mut result = vec![Vec::new()];
    let mut bytes = bytes.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            1 => result.push(Vec::new()),
            2 if matches!(bytes.peek(), Some(1 | 2)) => {
                result.last_mut().unwrap().push(bytes.next().unwrap())
            }
            _ => result.last_mut().unwrap().push(byte),
        }
    }
    result
}

pub(super) fn encode_words(values: &[Vec<u8>], dialect: Dialect) -> Vec<u8> {
    if dialect == Dialect::Plan9Port {
        return values.join(&1);
    }
    let mut result = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            result.push(1);
        }
        for &byte in value {
            if byte == 1 || byte == 2 {
                result.push(2);
            }
            result.push(byte);
        }
    }
    result
}

pub(super) fn encode_name(name: &[u8], dialect: Dialect) -> Vec<u8> {
    if dialect == Dialect::Plan9Port {
        return name.to_vec();
    }
    let mut result = Vec::new();
    for (index, &byte) in name.iter().enumerate() {
        if byte.is_ascii_alphanumeric() || byte == b'_' && name.get(index + 1) != Some(&b'_') {
            result.push(byte);
        } else {
            result.extend(format!("__{byte:02x}").into_bytes());
        }
    }
    result
}

pub(super) fn decode_name(name: &[u8], dialect: Dialect) -> Vec<u8> {
    if dialect == Dialect::Plan9Port {
        return name.to_vec();
    }
    let mut result = Vec::new();
    let mut index = 0;
    while index < name.len() {
        let encoded = name
            .get(index..index + 4)
            .filter(|bytes| bytes.starts_with(b"__"))
            .and_then(|bytes| std::str::from_utf8(&bytes[2..]).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            // NUL is never representable in a Unix variable name.
            .filter(|&byte| byte != 0);
        if let Some(byte) = encoded {
            result.push(byte);
            index += 4;
        } else {
            result.push(name[index]);
            index += 1;
        }
    }
    result
}

pub(super) fn function_prefix(dialect: Dialect) -> &'static [u8] {
    match dialect {
        Dialect::Plan9Port => b"fn#",
        Dialect::Rakitzis => b"fn_",
    }
}

// `rcrs#child` contains a versioned JSON envelope. Names and function source
// are encoded as UTF-8 JSON strings when valid UTF-8 (or JSON byte arrays for
// arbitrary non-UTF-8 bytes, while decoding accepts both forms), and structured
// values are passive native data text. For a larger envelope the entry is
// `chunks:N` and `rcrs#child.0` through `rcrs#child.<N-1>` contain contiguous
// raw slices. Capping each slice keeps every entry below the Linux per-string
// exec limit.
// Ordinary variables use the dialect name/word codecs. A name that collides
// with a transport key, escape prefix or classic function key is prefixed
// with `rcrs#child#` after dialect name encoding.
const NATIVE_CHILD: &[u8] = b"rcrs#child";
const CHUNK_PREFIX: &[u8] = b"rcrs#child.";
const WORD_ESCAPE: &[u8] = b"rcrs#child#";
const CHILD_VERSION: u32 = 1;
const CHUNK_LIMIT: usize = 32 * 1024;

pub(super) fn child_record(name: &[u8]) -> bool {
    name == NATIVE_CHILD || name.starts_with(CHUNK_PREFIX)
}

fn chunk_key(index: usize) -> OsString {
    OsString::from_vec([CHUNK_PREFIX, index.to_string().as_bytes()].concat())
}

pub(super) fn attach_native_child(command: &mut std::process::Command, bytes: &[u8]) {
    let root = OsStr::from_bytes(NATIVE_CHILD);
    if bytes.len() <= CHUNK_LIMIT {
        command.env(root, OsStr::from_bytes(bytes));
    } else {
        let chunks = bytes.chunks(CHUNK_LIMIT);
        command.env(root, format!("chunks:{}", chunks.len()));
        for (index, chunk) in chunks.enumerate() {
            command.env(chunk_key(index), OsStr::from_bytes(chunk));
        }
    }
}

pub(super) fn join_native_child(
    mut entries: HashMap<OsString, OsString>,
) -> Result<Option<OsString>, String> {
    let Some(state) = entries.remove(OsStr::from_bytes(NATIVE_CHILD)) else {
        return if entries.is_empty() {
            Ok(None)
        } else {
            Err("missing native child record".into())
        };
    };
    let Some(count) = state.as_bytes().strip_prefix(b"chunks:") else {
        return if entries.is_empty() {
            Ok(Some(state))
        } else {
            Err("unexpected native child chunks".into())
        };
    };
    let count = std::str::from_utf8(count)
        .ok()
        .and_then(|text| text.parse::<usize>().ok());
    if count != Some(entries.len()) || entries.len() < 2 {
        return Err("incorrect native child chunk count".into());
    }
    let mut joined = Vec::new();
    for index in 0..entries.len() {
        let chunk = entries
            .remove(&chunk_key(index))
            .ok_or("missing native child chunk")?;
        if chunk.is_empty() || chunk.len() > CHUNK_LIMIT {
            return Err("invalid native child chunk size".into());
        }
        joined.extend_from_slice(chunk.as_bytes());
    }
    Ok(Some(OsString::from_vec(joined)))
}

pub(super) fn encode_child_word(name: &[u8], dialect: Dialect) -> Vec<u8> {
    let encoded = encode_name(name, dialect);
    if child_record(&encoded)
        || encoded.starts_with(WORD_ESCAPE)
        || name.starts_with(function_prefix(dialect))
    {
        [WORD_ESCAPE, &encoded].concat()
    } else {
        encoded
    }
}

pub(super) fn escaped_child_word(name: &[u8], dialect: Dialect) -> Option<&[u8]> {
    let raw = name.strip_prefix(WORD_ESCAPE)?;
    let decoded = decode_name(raw, dialect);
    (child_record(raw)
        || raw.starts_with(WORD_ESCAPE)
        || decoded.starts_with(function_prefix(dialect)))
    .then_some(raw)
}

/// Compact JSON byte field: serializes valid UTF-8 as a JSON string (~3.4x
/// smaller than decimal byte arrays) and falls back to a JSON byte array for
/// arbitrary non-UTF-8 bytes. Deserialization accepts both forms for full
/// backward compatibility with v1 byte-array envelopes.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(super) struct WireBytes(pub(super) Vec<u8>);

impl From<Vec<u8>> for WireBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl Serialize for WireBytes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match std::str::from_utf8(&self.0) {
            Ok(text) => serializer.serialize_str(text),
            Err(_) => self.0.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for WireBytes {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct WireBytesVisitor;

        impl<'de> serde::de::Visitor<'de> for WireBytesVisitor {
            type Value = WireBytes;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a UTF-8 string or byte array")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(WireBytes(value.as_bytes().to_vec()))
            }

            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(WireBytes(value.into_bytes()))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut bytes = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(byte) = seq.next_element::<u8>()? {
                    bytes.push(byte);
                }
                Ok(WireBytes(bytes))
            }
        }

        deserializer.deserialize_any(WireBytesVisitor)
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NativeChild<
    Functions = Vec<NamedDefinition>,
    Imports = Vec<(WireBytes, WireBytes)>,
> {
    pub(super) namespaces: Vec<WireBytes>,
    pub(super) functions: Functions,
    pub(super) function_imports: Imports,
    pub(super) variable_imports: Vec<(WireBytes, WireBytes)>,
    pub(super) exports: Vec<ExportedBinding>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NamedDefinition {
    pub(super) name: WireBytes,
    pub(super) namespace: WireBytes,
    pub(super) body: DefinitionBody,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DefinitionBody {
    Source(WireBytes),
    Builtin(WireBytes),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExportedBinding {
    pub(super) name: WireBytes,
    pub(super) value: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChildEnvelope<State, Name> {
    version: u32,
    mode: ChildMode,
    dialect: Name,
    state: State,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum ChildMode {
    Native,
}

fn dialect_name(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Plan9Port => "plan9port",
        Dialect::Rakitzis => "rakitzis",
    }
}

pub(super) fn encode_native_child(state: &NativeChild, dialect: Dialect) -> Result<String, String> {
    serde_json::to_string(&ChildEnvelope {
        version: CHILD_VERSION,
        mode: ChildMode::Native,
        dialect: dialect_name(dialect),
        state,
    })
    .map_err(|err| err.to_string())
}

pub(super) fn decode_native_child(
    bytes: &[u8],
    dialect: Dialect,
    import_functions: bool,
) -> Result<NativeChild, String> {
    // The raw JSON state is decoded only after verifying the envelope.
    let envelope: ChildEnvelope<&serde_json::value::RawValue, &str> =
        serde_json::from_slice(bytes).map_err(|err| err.to_string())?;
    if envelope.version != CHILD_VERSION {
        return Err(format!(
            "unsupported native child record version {}",
            envelope.version
        ));
    }
    if envelope.dialect != dialect_name(dialect) {
        return Err(format!(
            "native child record dialect {} differs from {}",
            envelope.dialect,
            dialect_name(dialect)
        ));
    }
    let state = envelope.state.get();
    if import_functions {
        return serde_json::from_str(state).map_err(|err| err.to_string());
    }

    // Clean startup imports passive state without interpreting callable fields.
    type Ignored = Option<serde::de::IgnoredAny>;
    let passive: NativeChild<Ignored, Ignored> =
        serde_json::from_str(state).map_err(|err| err.to_string())?;
    Ok(NativeChild {
        namespaces: passive.namespaces,
        variable_imports: passive.variable_imports,
        exports: passive.exports,
        ..NativeChild::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_bytes_encodes_utf8_compactly_and_preserves_non_utf8_and_v1_arrays() {
        let non_utf8_body = vec![
            b'{', b' ', b'e', b'c', b'h', b'o', b' ', 0xff, 0xfe, b' ', b'}',
        ];
        let state = NativeChild {
            namespaces: vec![WireBytes(b"ai".to_vec()), WireBytes(vec![b'n', 0x80])],
            functions: vec![
                NamedDefinition {
                    name: WireBytes(b"ai:greet".to_vec()),
                    namespace: WireBytes(b"ai".to_vec()),
                    body: DefinitionBody::Source(WireBytes(b"{ echo hello }".to_vec())),
                },
                NamedDefinition {
                    name: WireBytes(b"raw".to_vec()),
                    namespace: WireBytes(Vec::new()),
                    body: DefinitionBody::Source(WireBytes(non_utf8_body.clone())),
                },
                NamedDefinition {
                    name: WireBytes(b"alias_get".to_vec()),
                    namespace: WireBytes(Vec::new()),
                    body: DefinitionBody::Builtin(b"rcrs:get".to_vec().into()),
                },
            ],
            function_imports: vec![(
                WireBytes(b"greet".to_vec()),
                WireBytes(b"ai:greet".to_vec()),
            )],
            variable_imports: vec![(WireBytes(b"last".to_vec()), WireBytes(b"ai:last".to_vec()))],
            exports: vec![ExportedBinding {
                name: WireBytes(b"cfg".to_vec()),
                value: Some("{{port: 3}}".into()),
            }],
        };

        let encoded = encode_native_child(&state, Dialect::Plan9Port).unwrap();
        // UTF-8 names and function source serialize as compact JSON strings, not byte arrays.
        assert!(encoded.contains("\"ai:greet\""), "{encoded}");
        assert!(encoded.contains("\"{ echo hello }\""), "{encoded}");
        // Arbitrary non-UTF-8 bytes fall back to JSON byte arrays without loss.
        assert!(encoded.contains("[110,128]"), "{encoded}");
        assert!(encoded.contains("255,254"), "{encoded}");

        let decoded = decode_native_child(encoded.as_bytes(), Dialect::Plan9Port, true).unwrap();
        assert_eq!(decoded.namespaces, state.namespaces);
        assert_eq!(decoded.function_imports, state.function_imports);
        assert_eq!(decoded.variable_imports, state.variable_imports);
        assert_eq!(decoded.functions.len(), 3);
        assert_eq!(decoded.functions[0].name, WireBytes(b"ai:greet".to_vec()));
        match &decoded.functions[1].body {
            DefinitionBody::Source(bytes) => assert_eq!(bytes.0, non_utf8_body),
            DefinitionBody::Builtin(_) => panic!("expected Source body"),
        }

        // Legacy v1 decimal byte arrays continue to decode cleanly.
        let legacy_v1 = serde_json::json!({
            "version": 1,
            "mode": "native",
            "dialect": "plan9port",
            "state": {
                "namespaces": [[97, 105]],
                "functions": [{
                    "name": [102],
                    "namespace": [],
                    "body": {"source": [123, 32, 116, 114, 117, 101, 32, 125]}
                }],
                "function_imports": [],
                "variable_imports": [],
                "exports": []
            }
        })
        .to_string();
        let decoded_v1 =
            decode_native_child(legacy_v1.as_bytes(), Dialect::Plan9Port, true).unwrap();
        assert_eq!(decoded_v1.namespaces, vec![WireBytes(b"ai".to_vec())]);
        match &decoded_v1.functions[0].body {
            DefinitionBody::Source(bytes) => assert_eq!(bytes.0, b"{ true }"),
            DefinitionBody::Builtin(_) => panic!("expected Source body"),
        }

        // Malformed wire byte values must be rejected.
        for bad in ["123", "false", "null", "[999]", "[\"x\"]", "{}"] {
            assert!(
                serde_json::from_str::<WireBytes>(bad).is_err(),
                "should reject malformed WireBytes: {bad}"
            );
        }
    }
}
