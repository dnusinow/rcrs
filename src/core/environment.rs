//! Dialect-specific encodings for Unix environment entries.
use super::Dialect;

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
