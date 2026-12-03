use rcrs::data::Value;
use std::io::{self, Write};

const HEADER_SIZE: usize = size_of::<u32>();
pub(super) const OUTPUT_LIMIT: usize = 64 * 1024;
const MAX_DEPTH: usize = 128;

const SUCCESS: u8 = 0;
const FAILURE: u8 = 1;
const NULL: u8 = 0;
const FALSE: u8 = 1;
const TRUE: u8 = 2;
const STRING: u8 = 3;
const BYTES: u8 = 4;
const NUMBER: u8 = 5;
const LIST: u8 = 6;
const DICT: u8 = 7;

pub(super) fn write_reply(mut writer: impl Write, reply: Result<Value, String>) -> io::Result<()> {
    let mut body = Body::default();
    match reply {
        Ok(value) => {
            body.byte(SUCCESS)?;
            if let Err(error) = body.value(&value, 0) {
                body = Body::error(&error.to_string())?;
            }
        }
        Err(error) => {
            body = Body::error(&error)?;
        }
    }
    writer.write_all(&size_bytes(body.0.len())?)?;
    writer.write_all(&body.0)
}

/// Check the advertised size as soon as the frame header arrives. The reader
/// only allocates for bytes it actually received.
pub(super) fn validate_length(frame: &[u8], incoming: &[u8]) -> io::Result<()> {
    let length = frame.len() + incoming.len();
    if length < HEADER_SIZE {
        return Ok(());
    }
    let mut prefix = [0; HEADER_SIZE];
    let known = frame.len().min(HEADER_SIZE);
    prefix[..known].copy_from_slice(&frame[..known]);
    prefix[known..].copy_from_slice(&incoming[..HEADER_SIZE - known]);
    let size = u32::from_be_bytes(prefix) as usize;
    if size > OUTPUT_LIMIT {
        return Err(output_limit_error());
    }
    if size == 0 || length - HEADER_SIZE > size {
        return Err(bad_frame());
    }
    Ok(())
}

pub(super) fn decode_reply(mut frame: &[u8]) -> io::Result<Value> {
    let size = read_size(&mut frame)?;
    if size > OUTPUT_LIMIT || size != frame.len() {
        return Err(bad_frame());
    }
    match take(&mut frame, 1)?[0] {
        SUCCESS => {
            let value = read_value(&mut frame, 0)?;
            if !frame.is_empty() {
                return Err(bad_frame());
            }
            Ok(value)
        }
        FAILURE => {
            let message = read_text(&mut frame)?;
            if !frame.is_empty() {
                return Err(bad_frame());
            }
            Err(io::Error::other(message))
        }
        _ => Err(bad_frame()),
    }
}

#[derive(Default)]
struct Body(Vec<u8>);

impl Body {
    fn error(message: &str) -> io::Result<Self> {
        let mut body = Self::default();
        let message = if message.len() <= OUTPUT_LIMIT - 1 - HEADER_SIZE {
            message
        } else {
            "prompt function error exceeds the output limit"
        };
        body.byte(FAILURE)?;
        body.field(message.as_bytes())?;
        Ok(body)
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > OUTPUT_LIMIT - self.0.len() {
            return Err(output_limit_error());
        }
        self.0.extend_from_slice(bytes);
        Ok(())
    }

    fn byte(&mut self, byte: u8) -> io::Result<()> {
        self.append(&[byte])
    }

    fn size(&mut self, size: usize) -> io::Result<()> {
        self.append(&size_bytes(size)?)
    }

    fn field(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.size(bytes.len())?;
        self.append(bytes)
    }

    fn value(&mut self, value: &Value, depth: usize) -> io::Result<()> {
        if depth >= MAX_DEPTH {
            return Err(io::Error::other("prompt result exceeds the nesting limit"));
        }
        match value {
            Value::Null => self.byte(NULL),
            Value::Bool(false) => self.byte(FALSE),
            Value::Bool(true) => self.byte(TRUE),
            Value::String(text) => {
                self.byte(STRING)?;
                self.field(text.as_bytes())
            }
            Value::Bytes(bytes) => {
                self.byte(BYTES)?;
                self.field(bytes)
            }
            Value::Number(number) => {
                self.byte(NUMBER)?;
                self.field(number.as_bytes())
            }
            Value::Vector(values) => {
                self.byte(LIST)?;
                self.size(values.len())?;
                for item in values {
                    self.value(item, depth + 1)?;
                }
                Ok(())
            }
            Value::Dict(entries) => {
                self.byte(DICT)?;
                self.size(entries.len())?;
                for (key, value) in entries {
                    self.field(key.as_bytes())?;
                    self.value(value, depth + 1)?;
                }
                Ok(())
            }
            _ => Err(io::Error::other("unsupported type in prompt result")),
        }
    }
}

fn take<'a>(input: &mut &'a [u8], size: usize) -> io::Result<&'a [u8]> {
    let (bytes, rest) = input.split_at_checked(size).ok_or_else(bad_frame)?;
    *input = rest;
    Ok(bytes)
}

fn read_size(bytes: &mut &[u8]) -> io::Result<usize> {
    Ok(u32::from_be_bytes(take(bytes, HEADER_SIZE)?.try_into().unwrap()) as usize)
}

fn read_field<'a>(bytes: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let size = read_size(bytes)?;
    take(bytes, size)
}

fn read_text(bytes: &mut &[u8]) -> io::Result<String> {
    let field = read_field(bytes)?;
    let text = std::str::from_utf8(field).map_err(|_| bad_frame())?;
    Ok(text.to_owned())
}

fn read_value(bytes: &mut &[u8], depth: usize) -> io::Result<Value> {
    if depth >= MAX_DEPTH {
        return Err(bad_frame());
    }
    match take(bytes, 1)?[0] {
        NULL => Ok(Value::Null),
        FALSE => Ok(Value::Bool(false)),
        TRUE => Ok(Value::Bool(true)),
        STRING => read_text(bytes).map(Value::String),
        BYTES => read_field(bytes).map(|field| Value::Bytes(field.to_vec())),
        NUMBER => read_text(bytes).map(Value::Number),
        LIST => {
            let size = read_size(bytes)?;
            if size > bytes.len() {
                return Err(bad_frame());
            }
            (0..size)
                .map(|_| read_value(bytes, depth + 1))
                .collect::<io::Result<Vec<_>>>()
                .map(Value::Vector)
        }
        DICT => {
            let size = read_size(bytes)?;
            if size > bytes.len() / (HEADER_SIZE + 1) {
                return Err(bad_frame());
            }
            (0..size)
                .map(|_| Ok((read_text(bytes)?, read_value(bytes, depth + 1)?)))
                .collect::<io::Result<Vec<_>>>()
                .map(Value::Dict)
        }
        _ => Err(bad_frame()),
    }
}

fn size_bytes(size: usize) -> io::Result<[u8; HEADER_SIZE]> {
    u32::try_from(size)
        .map(u32::to_be_bytes)
        .map_err(|_| output_limit_error())
}

pub(super) fn output_limit_error() -> io::Error {
    io::Error::other("prompt function exceeded its output limit")
}

fn bad_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid prompt function reply")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_roundtrips_nested_byte_strings_and_numbers() {
        let data = Value::Dict(vec![
            (
                "primary".into(),
                Value::Vector(vec![
                    Value::Bytes(b"bytes \xff".to_vec()),
                    Value::Bytes(Vec::new()),
                    Value::String(" ".into()),
                ]),
            ),
            ("right_line".into(), Value::Number("1".into())),
        ]);
        let mut frame = Vec::new();
        write_reply(&mut frame, Ok(data.clone())).unwrap();
        assert_eq!(decode_reply(&frame).unwrap(), data);
    }

    #[test]
    fn rejects_truncated_oversized_and_trailing_data() {
        let oversized = u32::try_from(OUTPUT_LIMIT + 1).unwrap().to_be_bytes();
        assert!(validate_length(&oversized[..2], &oversized[2..]).is_err());
        assert!(decode_reply(&[0, 0, 0, 2, SUCCESS]).is_err());
        assert!(decode_reply(&[0, 0, 0, 3, SUCCESS, NULL, 0]).is_err());

        let mut frame = Vec::new();
        write_reply(&mut frame, Ok(Value::Bytes(vec![0xfe; OUTPUT_LIMIT]))).unwrap();
        assert!(
            decode_reply(&frame)
                .unwrap_err()
                .to_string()
                .contains("output limit")
        );
    }
}
