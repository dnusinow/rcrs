use toml_edit::{DocumentMut, Item, Value as TomlValue};

use crate::data::{MAX_DEPTH, NonFinite, Value};

pub(in crate::data) fn read(text: &str) -> Result<Value, String> {
    let document: DocumentMut = text
        .parse()
        .map_err(|error: toml_edit::TomlError| error.to_string())?;
    table(document.iter(), 0)
}

fn table<'a>(
    items: impl Iterator<Item = (&'a str, &'a Item)>,
    depth: usize,
) -> Result<Value, String> {
    items
        .map(|(key, item)| item_value(item, depth + 1).map(|value| (key.to_owned(), value)))
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Dict)
}

fn item_value(item: &Item, depth: usize) -> Result<Value, String> {
    check_depth(depth)?;
    match item {
        Item::Value(value) => node(value, depth),
        Item::Table(value) => table(value.iter(), depth),
        Item::ArrayOfTables(values) => values
            .iter()
            .map(|table_value| table(table_value.iter(), depth + 1))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Vector),
        Item::None => Err("missing TOML value".into()),
    }
}

fn node(value: &TomlValue, depth: usize) -> Result<Value, String> {
    check_depth(depth)?;
    Ok(match value {
        TomlValue::String(value) => Value::String(value.value().clone()),
        TomlValue::Integer(value) => Value::Number(value.value().to_string()),
        TomlValue::Boolean(value) => Value::Bool(*value.value()),
        TomlValue::Datetime(value) => Value::DateTime(value.value().to_string()),
        TomlValue::Float(value) => {
            let raw = value.display_repr().replace('_', "");
            match raw.trim_start_matches('+') {
                "nan" | "-nan" => Value::NonFinite(NonFinite::NaN),
                "inf" => Value::NonFinite(NonFinite::PositiveInfinity),
                "-inf" => Value::NonFinite(NonFinite::NegativeInfinity),
                finite => Value::Number(finite.into()),
            }
        }
        TomlValue::Array(values) => Value::Vector(
            values
                .iter()
                .map(|value| node(value, depth + 1))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        TomlValue::InlineTable(values) => Value::Dict(
            values
                .iter()
                .map(|(key, value)| node(value, depth + 1).map(|value| (key.into(), value)))
                .collect::<Result<Vec<_>, _>>()?,
        ),
    })
}

fn check_depth(depth: usize) -> Result<(), String> {
    if depth >= MAX_DEPTH {
        Err("data nesting limit exceeded".into())
    } else {
        Ok(())
    }
}

pub(super) fn validate_finite(value: &str) -> Result<(), &'static str> {
    if !value.contains(['.', 'e', 'E']) && value.parse::<i64>().is_err() {
        return Err("integer is outside TOML's signed 64-bit range");
    }
    Ok(())
}
