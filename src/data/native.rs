use std::collections::HashSet;
use std::fmt;

use super::{MAX_DEPTH, NativeEntry, Value, is_number};

#[derive(Debug)]
pub(super) struct DocumentError {
    offset: usize,
    message: String,
}

impl fmt::Display for DocumentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "byte {}: {}", self.offset + 1, self.message)
    }
}

pub(super) fn document(text: &str) -> Result<Value, DocumentError> {
    let mut reader = Reader { text, index: 0 };
    reader.skip(false);
    let value = reader.value(0)?;
    reader.skip(false);
    if reader.peek().is_some() {
        return Err(reader.error("trailing content after data value"));
    }
    Ok(value)
}

pub(super) fn dictionary_prefix(text: &str) -> Result<(Vec<NativeEntry>, usize), DocumentError> {
    let mut reader = Reader { text, index: 0 };
    if !text.starts_with("{{") {
        return Err(reader.error("expected adjacent opening braces"));
    }
    let entries = reader.dict_entries(1)?;
    Ok((entries, reader.index))
}

struct Reader<'a> {
    text: &'a str,
    index: usize,
}

impl Reader<'_> {
    fn remaining(&self) -> &[u8] {
        &self.text.as_bytes()[self.index..]
    }

    fn peek(&self) -> Option<u8> {
        self.remaining().first().copied()
    }

    fn error(&self, message: impl Into<String>) -> DocumentError {
        DocumentError {
            offset: self.index,
            message: message.into(),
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

    fn value(&mut self, depth: usize) -> Result<Value, DocumentError> {
        if depth == MAX_DEPTH {
            return Err(self.error("data nesting limit exceeded"));
        }
        match self.remaining() {
            [b'(', ..] => self.list(depth + 1),
            [b'{', b'{', ..] => self.dict(depth + 1),
            [b'{', ..] => Err(self.error("expected adjacent opening braces")),
            [b')' | b'}', ..] => Err(self.error("unexpected closing delimiter")),
            [b'\'', ..] => self.string().map(Value::String),
            [_, ..] => {
                let token = self.token()?;
                Ok(match token.as_str() {
                    "null" => Value::Null,
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ if is_number(&token) => Value::Number(token),
                    _ => Value::String(token),
                })
            }
            [] => Err(self.error("expected a data value")),
        }
    }

    fn list(&mut self, depth: usize) -> Result<Value, DocumentError> {
        self.index += 1;
        let mut values = Vec::new();
        loop {
            self.skip(true);
            match self.peek() {
                Some(b')') => {
                    self.index += 1;
                    return Ok(Value::Vector(values));
                }
                None => return Err(self.error("expected a list element or )")),
                _ => values.push(self.value(depth)?),
            }
        }
    }

    fn dict(&mut self, depth: usize) -> Result<Value, DocumentError> {
        let entries = self.dict_entries(depth)?;
        Ok(Value::Dict(
            entries
                .into_iter()
                .map(|entry| (entry.key, entry.value))
                .collect(),
        ))
    }

    fn dict_entries(&mut self, depth: usize) -> Result<Vec<NativeEntry>, DocumentError> {
        self.index += 2;
        let mut entries = Vec::new();
        let mut keys = HashSet::new();
        loop {
            self.skip(true);
            let offset = self.index;
            let key = match self.remaining() {
                [b'}', b'}', ..] => {
                    self.index += 2;
                    return Ok(entries);
                }
                [b'}', ..] => return Err(self.error("expected adjacent closing braces")),
                [b'\'', ..] => self.string()?,
                [b'(' | b')' | b'{', ..] => return Err(self.error("expected a dictionary key")),
                [] => return Err(self.error("expected a dictionary key or }}")),
                _ => self.token()?,
            };
            if !keys.insert(key.clone()) {
                return Err(DocumentError {
                    offset,
                    message: format!("duplicate key {key:?}"),
                });
            }
            let key_span = offset..self.index;
            self.skip(true);
            if matches!(self.peek(), None | Some(b'}')) {
                return Err(self.error(format!("missing value for key {key:?}")));
            }
            let start = self.index;
            let value = self.value(depth)?;
            entries.push(NativeEntry {
                key,
                value,
                key_span,
                value_span: start..self.index,
            });
        }
    }

    fn token(&mut self) -> Result<String, DocumentError> {
        let start = self.index;
        while self
            .peek()
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !b",(){}'#".contains(&byte))
        {
            self.index += 1;
        }
        if self.index == start {
            return Err(self.error("expected a data token"));
        }
        Ok(self.text[start..self.index].into())
    }

    fn string(&mut self) -> Result<String, DocumentError> {
        self.index += 1;
        let mut text = String::new();
        loop {
            let remaining = &self.text[self.index..];
            let Some(quote) = remaining.find('\'') else {
                self.index = self.text.len();
                return Err(self.error("unterminated quoted string"));
            };
            text.push_str(&remaining[..quote]);
            self.index += quote + 1;
            if self.peek() != Some(b'\'') {
                return Ok(text);
            }
            self.index += 1;
            text.push('\'');
        }
    }
}
