use std::collections::HashSet;
use std::fmt;

use super::{MAX_DEPTH, Value, is_number};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiteralError {
    pub offset: usize,
    pub message: String,
    pub incomplete: bool,
}

impl fmt::Display for LiteralError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "byte {}: {}", self.offset + 1, self.message)
    }
}

impl std::error::Error for LiteralError {}

/// Read one prefixed collection, with its closing delimiter included in the
/// consumed byte count. The remainder is owned by the shell lexer.
pub fn literal(bytes: &[u8]) -> Result<(Value, usize), LiteralError> {
    let mut reader = Reader { bytes, index: 0 };
    let value = reader.prefixed()?;
    Ok((value, reader.index))
}

pub(super) fn document(bytes: &[u8]) -> Result<Value, LiteralError> {
    let mut reader = Reader { bytes, index: 0 };
    reader.skip(false);
    let value = if matches!(reader.remaining(), [b':', b'[' | b'{', ..]) {
        reader.prefixed()?
    } else if matches!(reader.peek(), Some(b'[' | b'{')) {
        return Err(reader.error("collection document needs a :[ or :{ prefix"));
    } else {
        reader.value(0)?
    };
    reader.skip(false);
    if reader.peek().is_some() {
        return Err(reader.error("trailing content after data value"));
    }
    Ok(value)
}

struct Reader<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl Reader<'_> {
    fn remaining(&self) -> &[u8] {
        &self.bytes[self.index..]
    }

    fn peek(&self) -> Option<u8> {
        self.remaining().first().copied()
    }

    fn error(&self, message: impl Into<String>) -> LiteralError {
        LiteralError {
            offset: self.index,
            message: message.into(),
            incomplete: false,
        }
    }

    fn incomplete(&self, message: &'static str) -> LiteralError {
        LiteralError {
            incomplete: true,
            ..self.error(message)
        }
    }

    fn skip(&mut self, commas: bool) {
        while let Some(byte) = self.peek() {
            if byte == b'#' {
                while self.peek().is_some_and(|b| b != b'\n') {
                    self.index += 1;
                }
            } else if byte.is_ascii_whitespace() || commas && byte == b',' {
                self.index += 1;
            } else {
                return;
            }
        }
    }

    fn prefixed(&mut self) -> Result<Value, LiteralError> {
        if !matches!(self.remaining(), [b':', b'[' | b'{', ..]) {
            return Err(self.error("expected :[ or :{"));
        }
        self.index += 1;
        self.value(0)
    }

    fn value(&mut self, depth: usize) -> Result<Value, LiteralError> {
        if depth == MAX_DEPTH {
            return Err(self.error("data nesting limit exceeded"));
        }
        match self.peek() {
            Some(b'[') => self.vector(depth + 1),
            Some(b'{') => self.dict(depth + 1),
            Some(b']' | b'}') => Err(self.error("unexpected closing delimiter")),
            Some(b'\'') => self.string().map(Value::String),
            Some(_) => {
                let token = self.token()?;
                Ok(match token.as_str() {
                    "null" => Value::Null,
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ if is_number(&token) => Value::Number(token),
                    _ => Value::String(token),
                })
            }
            None => Err(self.incomplete("expected a data value")),
        }
    }

    fn vector(&mut self, depth: usize) -> Result<Value, LiteralError> {
        self.index += 1;
        let mut values = Vec::new();
        loop {
            self.skip(true);
            if self.peek() == Some(b']') {
                self.index += 1;
                return Ok(Value::Vector(values));
            }
            values.push(self.value(depth)?);
        }
    }

    fn dict(&mut self, depth: usize) -> Result<Value, LiteralError> {
        self.index += 1;
        let mut entries = Vec::new();
        let mut keys = HashSet::new();
        loop {
            self.skip(true);
            let offset = self.index;
            let key = match self.peek() {
                Some(b'}') => {
                    self.index += 1;
                    return Ok(Value::Dict(entries));
                }
                Some(b'\'') => self.string()?,
                Some(b'[' | b'{' | b']') => return Err(self.error("expected a dictionary key")),
                Some(_) => self.token()?,
                None => return Err(self.incomplete("expected a dictionary key or }")),
            };
            if !keys.insert(key.clone()) {
                return Err(LiteralError {
                    offset,
                    ..self.error(format!("duplicate key {key:?}"))
                });
            }
            self.skip(true);
            if self.peek() == Some(b'}') {
                return Err(self.error(format!("missing value for key {key:?}")));
            }
            entries.push((key, self.value(depth)?));
        }
    }

    fn token(&mut self) -> Result<String, LiteralError> {
        let start = self.index;
        while self
            .peek()
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !b",[]{}'#".contains(&byte))
        {
            self.index += 1;
        }
        if self.index == start {
            return Err(self.error("expected a data token"));
        }
        String::from_utf8(self.bytes[start..self.index].to_vec()).map_err(|error| LiteralError {
            offset: start + error.utf8_error().valid_up_to(),
            ..self.error("data literal is not valid UTF-8")
        })
    }

    fn string(&mut self) -> Result<String, LiteralError> {
        self.index += 1;
        let start = self.index;
        let mut bytes = Vec::new();
        loop {
            match self.peek() {
                Some(b'\'') => {
                    self.index += 1;
                    if self.peek() == Some(b'\'') {
                        self.index += 1;
                        bytes.push(b'\'');
                    } else {
                        return String::from_utf8(bytes).map_err(|_| LiteralError {
                            offset: start,
                            ..self.error("data literal is not valid UTF-8")
                        });
                    }
                }
                Some(byte) => {
                    self.index += 1;
                    bytes.push(byte);
                }
                None => return Err(self.incomplete("unterminated quoted string")),
            }
        }
    }
}
