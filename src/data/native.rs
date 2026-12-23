use std::collections::HashSet;
use std::fmt;
use std::ops::Range;

use super::{MAX_DEPTH, NativeEntry, Value, typed_scalar};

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

pub(super) fn document(text: &str, legacy: bool) -> Result<Value, DocumentError> {
    let mut reader = Reader {
        text,
        index: 0,
        legacy,
        migration: None,
    };
    reader.skip(false);
    let value = reader.value(0)?;
    reader.skip(false);
    if reader.peek().is_some() {
        return Err(reader.error("trailing content after data value"));
    }
    Ok(value)
}

pub(super) fn dictionary_prefix(
    text: &str,
    legacy: bool,
) -> Result<(Vec<NativeEntry>, usize), DocumentError> {
    let mut reader = Reader {
        text,
        index: 0,
        legacy,
        migration: None,
    };
    if !text.starts_with("{{") {
        return Err(reader.error("expected adjacent opening braces"));
    }
    let entries = if legacy {
        reader.dict_entries(1)?
    } else {
        match reader.collection(1)? {
            Collection::Dict(entries) => entries,
            Collection::Vector(_) => return Err(reader.error("expected a dictionary")),
        }
    };
    Ok((entries, reader.index))
}

/// Recognize the beginning of a current dictionary even when a later
/// separator or value is malformed. Legacy tokens may contain colons, so an
/// explicit legacy version can still disambiguate those old spellings.
pub(super) fn starts_current_dictionary(text: &str) -> bool {
    let mut reader = Reader {
        text,
        index: 2,
        legacy: false,
        migration: None,
    };
    reader.skip(false);
    if reader.peek() == Some(b':') {
        return true;
    }
    if reader.value(1).is_ok() {
        reader.skip(false);
        return reader.peek() == Some(b':');
    }
    false
}

/// Convert a legacy dictionary using the same passive reader, retaining
/// original whitespace, comments and safe scalar spellings at every depth.
pub(super) fn migrate_dictionary(text: &str) -> Result<String, DocumentError> {
    let mut reader = Reader {
        text,
        index: 0,
        legacy: true,
        migration: Some(Migration::default()),
    };
    if !text.starts_with("{{") {
        return Err(reader.error("expected adjacent opening braces"));
    }
    let entries = reader.dict_entries(1)?;
    if reader.index != text.len() {
        return Err(reader.error("trailing content after data value"));
    }
    let mut migration = reader.migration.take().expect("collecting migration edits");
    migration.output.push_str(&text[migration.previous..]);
    let (converted, _) = dictionary_prefix(&migration.output, false)?;
    if !entries
        .iter()
        .map(|entry| (&entry.key, &entry.value))
        .eq(converted.iter().map(|entry| (&entry.key, &entry.value)))
    {
        return Err(reader.error("could not preserve legacy data while converting dictionary"));
    }
    Ok(migration.output)
}

#[derive(Default)]
struct Migration {
    output: String,
    previous: usize,
}

struct Reader<'a> {
    text: &'a str,
    index: usize,
    legacy: bool,
    migration: Option<Migration>,
}

enum Collection {
    Vector(Vec<Value>),
    Dict(Vec<NativeEntry>),
}

impl Collection {
    fn value(self) -> Value {
        match self {
            Self::Vector(values) => Value::Vector(values),
            Self::Dict(entries) => Value::Dict(
                entries
                    .into_iter()
                    .map(|entry| (entry.key, entry.value))
                    .collect(),
            ),
        }
    }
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

    fn edit(&mut self, span: Range<usize>, replacement: &str) {
        if let Some(migration) = &mut self.migration {
            migration
                .output
                .push_str(&self.text[migration.previous..span.start]);
            migration.output.push_str(replacement);
            migration.previous = span.end;
        }
    }

    fn skip(&mut self, commas: bool) {
        while let Some(byte) = self.peek() {
            if byte == b'#' {
                while self.peek().is_some_and(|b| b != b'\n') {
                    self.index += 1;
                }
            } else if commas && byte == b',' {
                self.edit(self.index..self.index + 1, "");
                self.index += 1;
            } else if byte.is_ascii_whitespace() {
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
            [b'(', ..] if self.legacy => self.list(depth + 1),
            [b'{', b'{', ..] if self.legacy => self.dict(depth + 1),
            [b'{', b'{', ..] => self.collection(depth + 1).map(Collection::value),
            [b'{', ..] => Err(self.error("expected adjacent opening braces")),
            [b')' | b'}', ..] => Err(self.error("unexpected closing delimiter")),
            [b'\'', ..] => self.string().map(Value::String),
            [_, ..] => {
                let token = self.token()?;
                Ok(typed_scalar(&token).unwrap_or(Value::String(token)))
            }
            [] => Err(self.error("expected a data value")),
        }
    }

    fn list(&mut self, depth: usize) -> Result<Value, DocumentError> {
        self.edit(self.index..self.index + 1, "{{");
        self.index += 1;
        let mut values = Vec::new();
        loop {
            self.skip(true);
            match self.peek() {
                Some(b')') => {
                    self.edit(self.index..self.index + 1, "}}");
                    self.index += 1;
                    return Ok(Value::Vector(values));
                }
                None => return Err(self.error("expected a list element or )")),
                _ => {
                    values.push(self.value(depth)?);
                    self.edit(self.index..self.index, ",");
                }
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
                    if entries.is_empty() {
                        self.edit(self.index..self.index, ":");
                    }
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
            self.edit(self.index..self.index, ":");
            self.skip(true);
            if matches!(self.peek(), None | Some(b'}')) {
                return Err(self.error(format!("missing value for key {key:?}")));
            }
            let start = self.index;
            let value = self.value(depth)?;
            self.edit(self.index..self.index, ",");
            entries.push(NativeEntry {
                key,
                value,
                key_span,
                value_span: start..self.index,
                colon_span: None,
                comma_span: None,
            });
        }
    }

    fn take(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn close_collection(&mut self) -> Result<bool, DocumentError> {
        if !self.take(b'}') {
            return Ok(false);
        }
        if !self.take(b'}') {
            return Err(self.error("expected adjacent closing braces"));
        }
        Ok(true)
    }

    fn collection(&mut self, depth: usize) -> Result<Collection, DocumentError> {
        self.index += 2;
        self.skip(false);
        if self.close_collection()? {
            return Ok(Collection::Vector(Vec::new()));
        }
        if self.take(b':') {
            self.skip(false);
            if !self.close_collection()? {
                return Err(self.error("expected closing braces after empty dictionary"));
            }
            return Ok(Collection::Dict(Vec::new()));
        }
        let mut items = Vec::new();
        let mut entries = Vec::new();
        let mut keys = HashSet::new();
        loop {
            let start = self.index;
            let item = self.value(depth)?;
            let item_end = self.index;
            self.skip(false);
            let colon = self.index;
            if self.take(b':') {
                if !items.is_empty() {
                    return Err(self.error("cannot mix list and dictionary entries"));
                }
                let key = match item {
                    Value::String(text) => text,
                    Value::Bool(_) | Value::Null | Value::Number(_) => {
                        self.text[start..item_end].into()
                    }
                    _ => return Err(self.error("expected a dictionary key")),
                };
                if !keys.insert(key.clone()) {
                    return Err(DocumentError {
                        offset: start,
                        message: format!("duplicate key {key:?}"),
                    });
                }
                self.skip(false);
                let value_start = self.index;
                if matches!(self.peek(), None | Some(b'}' | b',')) {
                    return Err(self.error(format!("missing value for key {key:?}")));
                }
                let value = self.value(depth)?;
                entries.push(NativeEntry {
                    key,
                    value,
                    key_span: start..item_end,
                    value_span: value_start..self.index,
                    colon_span: Some(colon..colon + 1),
                    comma_span: None,
                });
            } else {
                if !entries.is_empty() {
                    return Err(self.error("expected colon after dictionary key"));
                }
                items.push(item);
            }
            self.skip(false);
            if self.close_collection()? {
                break;
            }
            let comma = self.index;
            if !self.take(b',') {
                return Err(self.error("expected comma or closing braces"));
            }
            if let Some(entry) = entries.last_mut() {
                entry.comma_span = Some(comma..comma + 1);
            }
            self.skip(false);
            if self.close_collection()? {
                break;
            }
        }
        Ok(if entries.is_empty() {
            Collection::Vector(items)
        } else {
            Collection::Dict(entries)
        })
    }

    fn token(&mut self) -> Result<String, DocumentError> {
        let start = self.index;
        while self.peek().is_some_and(|byte| {
            !byte.is_ascii_whitespace()
                && !b",(){}'#".contains(&byte)
                && (self.legacy || !b":$`^;<>|&".contains(&byte))
        }) {
            self.index += 1;
        }
        if self.index == start {
            return Err(self.error("expected a data token"));
        }
        let token = self.text[start..self.index].to_owned();
        if self.migration.is_some() && token.bytes().any(|byte| b":$`^;<>|&".contains(&byte)) {
            self.edit(start..self.index, &format!("'{token}'"));
        }
        Ok(token)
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
