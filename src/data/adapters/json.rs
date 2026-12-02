use std::collections::HashSet;
use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use crate::data::{MAX_DEPTH, Value};

pub(in crate::data) fn read(text: &str) -> Result<Value, String> {
    let raw: &RawValue = from_str(text)?;
    node(raw, 0)
}

fn from_str<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

fn node(raw: &RawValue, depth: usize) -> Result<Value, String> {
    if depth == MAX_DEPTH {
        return Err("data nesting limit exceeded".into());
    }
    let text = raw.get();
    match text.as_bytes()[0] {
        b'n' => Ok(Value::Null),
        b't' => Ok(Value::Bool(true)),
        b'f' => Ok(Value::Bool(false)),
        b'"' => from_str(text).map(Value::String),
        b'[' => from_str::<Vec<&RawValue>>(text)?
            .into_iter()
            .map(|raw| node(raw, depth + 1))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Vector),
        b'{' => from_str::<Object<'_>>(text)?
            .0
            .into_iter()
            .map(|(key, raw)| node(raw, depth + 1).map(|value| (key, value)))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Dict),
        _ => Ok(Value::Number(text.into())),
    }
}

// Collect object entries directly from Serde's structural parser. This
// preserves insertion order, catches decoded duplicate keys, and avoids
// treating serde_json's internal arbitrary-precision marker as a user key.
struct Object<'a>(Vec<(String, &'a RawValue)>);

impl<'de> Deserialize<'de> for Object<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = Object<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::new();
                let mut seen = HashSet::new();
                while let Some((key, raw)) = map.next_entry::<String, &'de RawValue>()? {
                    if !seen.insert(key.clone()) {
                        return Err(serde::de::Error::custom(format!("duplicate key {key:?}")));
                    }
                    entries.push((key, raw));
                }
                Ok(Object(entries))
            }
        }

        deserializer.deserialize_map(ObjectVisitor)
    }
}
