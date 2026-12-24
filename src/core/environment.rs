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
// are byte arrays and structured values are passive native data text. For a
// larger envelope the entry is `chunks:N` and `rcrs#child.0` through
// `rcrs#child.<N-1>` contain contiguous raw slices. Capping each slice keeps
// every entry below the Linux per-string exec limit.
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

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NativeChild<Functions = Vec<NamedDefinition>, Imports = Vec<(Vec<u8>, Vec<u8>)>> {
    pub(super) namespaces: Vec<Vec<u8>>,
    pub(super) functions: Functions,
    pub(super) function_imports: Imports,
    pub(super) variable_imports: Vec<(Vec<u8>, Vec<u8>)>,
    pub(super) exports: Vec<ExportedBinding>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NamedDefinition {
    pub(super) name: Vec<u8>,
    pub(super) namespace: Vec<u8>,
    pub(super) body: DefinitionBody,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DefinitionBody {
    Source(Vec<u8>),
    Builtin(Vec<u8>),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExportedBinding {
    pub(super) name: Vec<u8>,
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
