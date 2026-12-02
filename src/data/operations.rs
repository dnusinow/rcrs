use super::{MAX_INPUT_BYTES, Value, decimal_parts, encode, parse};
use crate::core::Argument;
use num_bigint::BigInt;
use std::cmp::Ordering;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;

pub const OPERATIONS: &[&[u8]] = &[
    b"read",
    b"parse",
    b"encode",
    b"get",
    b"has?",
    b"type",
    b"count",
    b"keys",
    b"vals",
    b"entries",
    b"vector",
    b"assoc",
    b"dissoc",
    b"conj",
    b"merge",
    b"first",
    b"rest",
    b"take",
    b"drop",
    b"slice",
    b"concat",
    b"reverse",
    b"select-keys",
    b"rename-keys",
    b"eq?",
    b"null?",
    b"empty?",
    b"vector?",
    b"dict?",
    b"string?",
    b"number?",
    b"boolean?",
    b"function?",
    b"map",
    b"filter",
    b"reduce",
    b"sort-by",
    b"group-by",
    b"update",
];

pub fn is_operation(name: &[u8]) -> bool {
    OPERATIONS.contains(&name)
}

pub fn as_value(argument: &Argument) -> Result<Value, String> {
    match argument {
        Argument::Value(value) => Ok(value.clone()),
        Argument::Word(word) => word
            .to_str()
            .map(|s| Value::String(s.into()))
            .ok_or_else(|| "a data string must be valid UTF-8".into()),
    }
}

pub fn evaluate(name: &[u8], args: &[Argument]) -> Option<Result<Value, String>> {
    is_operation(name).then(|| {
        if let (b"read", [format, Argument::Word(path)]) = (name, args) {
            return read_file(string(&as_value(format)?)?, path);
        }
        let args = args.iter().map(as_value).collect::<Result<Vec<_>, _>>()?;
        operate(name, args, |_, _| {
            Err("this operation requires a shell callback".into())
        })
    })
}

fn read_file(format: &str, path: impl AsRef<std::path::Path>) -> Result<Value, String> {
    let path = path.as_ref();
    let mut input = Vec::new();
    if path.as_os_str().as_bytes() == b"-" {
        std::io::stdin()
            .take(MAX_INPUT_BYTES as u64 + 1)
            .read_to_end(&mut input)
    } else {
        std::fs::File::open(path).and_then(|file| {
            file.take(MAX_INPUT_BYTES as u64 + 1)
                .read_to_end(&mut input)
        })
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;
    parse(format, &input).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn project(value: &Value) -> Result<Vec<Vec<u8>>, String> {
    fn scalar(value: &Value) -> Result<Vec<u8>, String> {
        let word = match value {
            Value::String(text) | Value::Number(text) | Value::DateTime(text) => text.as_bytes(),
            Value::Bool(true) => b"true",
            Value::Bool(false) => b"false",
            other => {
                return Err(format!(
                    "cannot project {} to a shell word",
                    type_name(other)
                ));
            }
        };
        if word.contains(&0) {
            return Err("cannot project a NUL byte to a shell word".into());
        }
        Ok(word.to_vec())
    }
    match value {
        Value::Vector(items) => items.iter().map(scalar).collect(),
        value => scalar(value).map(|word| vec![word]),
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::String(_) => "string",
        Value::Number(_) | Value::NonFinite(_) => "number",
        Value::Vector(_) => "vector",
        Value::Dict(_) => "dictionary",
        Value::DateTime(_) => "datetime",
        Value::Function(_) => "function",
    }
}

fn string(value: &Value) -> Result<&str, String> {
    match value {
        Value::String(text) => Ok(text),
        other => Err(format!("expected string, got {}", type_name(other))),
    }
}

fn vector(value: &Value) -> Result<&[Value], String> {
    match value {
        Value::Vector(items) => Ok(items),
        other => Err(format!("expected vector, got {}", type_name(other))),
    }
}

fn dict(value: &Value) -> Result<&[(String, Value)], String> {
    match value {
        Value::Dict(entries) => Ok(entries),
        other => Err(format!("expected dictionary, got {}", type_name(other))),
    }
}

fn function(value: &Value) -> Result<u64, String> {
    match value {
        Value::Function(id) => Ok(*id),
        other => Err(format!("expected function, got {}", type_name(other))),
    }
}

fn unsigned(value: &Value) -> Result<usize, String> {
    let Value::Number(number) = value else {
        return Err("expected a nonnegative integer".into());
    };
    let (negative, digits, power) = decimal_parts(number).ok_or("invalid decimal number")?;
    if digits == "0" {
        return Ok(0);
    }
    if negative || power.sign() == num_bigint::Sign::Minus {
        return Err("expected a nonnegative integer".into());
    }
    let Some(power) = u32::try_from(power).ok().filter(|n| *n <= usize::BITS) else {
        return Ok(usize::MAX);
    };
    let amount = digits.parse::<usize>().unwrap_or(usize::MAX);
    Ok((0..power).fold(amount, |n, _| n.saturating_mul(10)))
}

fn position(value: &Value) -> Result<usize, String> {
    unsigned(value)?
        .checked_sub(1)
        .ok_or_else(|| "vector positions start at one".into())
}

fn path_steps(selector: &Value) -> &[Value] {
    match selector {
        Value::Vector(steps) => steps,
        step => std::slice::from_ref(step),
    }
}

fn lookup<'a>(mut value: &'a Value, path: &[Value]) -> Result<Option<&'a Value>, String> {
    enum Part<'a> {
        Key(&'a str),
        Index(usize),
    }
    let parts = path
        .iter()
        .map(|part| match part {
            Value::String(key) => Ok(Part::Key(key)),
            Value::Number(_) => position(part).map(Part::Index),
            _ => Err("data path requires string keys or positive integer positions".to_owned()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    for part in parts {
        let next = match (value, part) {
            (Value::Vector(items), Part::Index(index)) => items.get(index),
            (Value::Dict(entries), Part::Key(key)) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, item)| item),
            (Value::Vector(_), _) => {
                return Err("vector path requires a positive integer position".into());
            }
            (Value::Dict(_), _) => return Err("dictionary path requires a string key".into()),
            (other, _) => return Err(format!("cannot traverse {}", type_name(other))),
        };
        match next {
            Some(item) => value = item,
            None => return Ok(None),
        }
    }
    Ok(Some(value))
}

fn put(entries: &mut Vec<(String, Value)>, key: String, value: Value) {
    if let Some((_, previous)) = entries.iter_mut().find(|(name, _)| name == &key) {
        *previous = value;
    } else {
        entries.push((key, value));
    }
}

fn changed(mut value: Value, path: &[Value], new: Value) -> Result<Value, String> {
    let mut destination = &mut value;
    for (depth, key) in path.iter().enumerate() {
        match destination {
            Value::Vector(items) => {
                destination = items
                    .get_mut(position(key)?)
                    .ok_or("vector position out of range")?;
            }
            Value::Dict(entries) => {
                let key = string(key)?;
                if depth + 1 == path.len() {
                    put(entries, key.to_owned(), new);
                    return Ok(value);
                }
                destination = &mut entries
                    .iter_mut()
                    .find(|(name, _)| name == key)
                    .ok_or_else(|| format!("missing intermediate key {key:?}"))?
                    .1;
            }
            other => return Err(format!("cannot update through {}", type_name(other))),
        }
    }
    *destination = new;
    Ok(value)
}

pub fn operate(
    name: &[u8],
    args: Vec<Value>,
    mut invoke: impl FnMut(u64, Vec<Value>) -> Result<Value, String>,
) -> Result<Value, String> {
    match (name, args.as_slice()) {
        (b"read", [format, path]) => read_file(string(format)?, string(path)?),
        (b"parse", [format, text]) => parse(string(format)?, string(text)?.as_bytes()),
        (b"encode", [format, value]) => encode(string(format)?, value).map(Value::String),
        (b"get", [path, default @ .., value]) if default.len() <= 1 => {
            lookup(value, path_steps(path))?
                .or(default.first())
                .cloned()
                .ok_or_else(|| "missing data path".into())
        }
        (b"has?", [member, Value::Vector(items)]) if !matches!(member, Value::Vector(_)) => {
            Ok(Value::Bool(items.contains(member)))
        }
        (b"has?", [path, value]) => Ok(Value::Bool(lookup(value, path_steps(path))?.is_some())),
        (b"type", [value]) => Ok(Value::String(type_name(value).into())),
        (b"count", [value]) => Ok(Value::Number(
            match value {
                Value::Vector(items) => items.len(),
                Value::Dict(entries) => entries.len(),
                other => return Err(format!("cannot count {}", type_name(other))),
            }
            .to_string(),
        )),
        (b"keys", [value]) => Ok(Value::Vector(
            dict(value)?
                .iter()
                .map(|(key, _)| Value::String(key.clone()))
                .collect(),
        )),
        (b"vals", [value]) => Ok(Value::Vector(
            dict(value)?.iter().map(|(_, item)| item.clone()).collect(),
        )),
        (b"entries", [value]) => Ok(Value::Vector(
            dict(value)?
                .iter()
                .map(|(key, item)| Value::Vector(vec![Value::String(key.clone()), item.clone()]))
                .collect(),
        )),
        (b"vector", _) => Ok(Value::Vector(args)),
        (b"assoc", [path, new, value]) => changed(value.clone(), path_steps(path), new.clone()),
        (b"dissoc", [key, value]) => {
            let key = string(key)?;
            Ok(Value::Dict(
                dict(value)?
                    .iter()
                    .filter(|(name, _)| name != key)
                    .cloned()
                    .collect(),
            ))
        }
        (b"conj", [value, later @ ..]) => {
            let mut items = vector(value)?.to_vec();
            items.extend_from_slice(later);
            Ok(Value::Vector(items))
        }
        (b"merge", values) => {
            let mut merged = Vec::new();
            for value in values {
                for (key, item) in dict(value)? {
                    put(&mut merged, key.clone(), item.clone());
                }
            }
            Ok(Value::Dict(merged))
        }
        (b"first", [value]) => Ok(vector(value)?.first().cloned().unwrap_or(Value::Null)),
        (b"rest", [value]) => Ok(Value::Vector(
            vector(value)?.get(1..).unwrap_or_default().to_vec(),
        )),
        (b"take" | b"drop", [count, value]) => {
            let items = vector(value)?;
            let at = unsigned(count)?.min(items.len());
            let selection = if name == b"take" {
                &items[..at]
            } else {
                &items[at..]
            };
            Ok(Value::Vector(selection.to_vec()))
        }
        (b"slice", [from, to, value]) => {
            let items = vector(value)?;
            let range = position(from)?..position(to)?;
            Ok(Value::Vector(
                items
                    .get(range)
                    .ok_or("slice bounds out of range")?
                    .to_vec(),
            ))
        }
        (b"concat", values) => {
            let mut concatenated = Vec::new();
            for value in values {
                concatenated.extend_from_slice(vector(value)?);
            }
            Ok(Value::Vector(concatenated))
        }
        (b"reverse", [value]) => Ok(Value::Vector(
            vector(value)?.iter().rev().cloned().collect(),
        )),
        (b"select-keys", [value, keys]) => {
            let keys = vector(keys)?
                .iter()
                .map(string)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Value::Dict(
                dict(value)?
                    .iter()
                    .filter(|(key, _)| keys.contains(&key.as_str()))
                    .cloned()
                    .collect(),
            ))
        }
        (b"rename-keys", [value, renames]) => {
            let renames = dict(renames)?;
            for (_, target) in renames {
                string(target)?;
            }
            let mut result = Vec::<(String, Value)>::new();
            for (key, item) in dict(value)? {
                let target = match renames.iter().find(|(from, _)| from == key) {
                    Some((_, target)) => string(target)?,
                    None => key,
                };
                if result.iter().any(|(name, _)| name == target) {
                    return Err(format!("duplicate key after rename: {target:?}"));
                }
                result.push((target.into(), item.clone()));
            }
            Ok(Value::Dict(result))
        }
        (b"eq?", [left, right]) => Ok(Value::Bool(left == right)),
        (b"null?", [value]) => Ok(Value::Bool(matches!(value, Value::Null))),
        (b"empty?", [value]) => Ok(Value::Bool(match value {
            Value::String(text) => text.is_empty(),
            Value::Vector(items) => items.is_empty(),
            Value::Dict(entries) => entries.is_empty(),
            other => return Err(format!("cannot test whether {} is empty", type_name(other))),
        })),
        (b"vector?" | b"dict?" | b"string?" | b"number?" | b"boolean?" | b"function?", [value]) => {
            let name = &name[..name.len() - 1];
            let kind = type_name(value).as_bytes();
            Ok(Value::Bool(
                name == kind || (name == b"dict" && kind == b"dictionary"),
            ))
        }
        (b"map" | b"filter", [callable, value]) => {
            let callable = function(callable)?;
            let mut result = Vec::new();
            for item in vector(value)? {
                let reply = invoke(callable, vec![item.clone()])?;
                if name == b"map" {
                    result.push(reply);
                } else {
                    match reply {
                        Value::Bool(true) => result.push(item.clone()),
                        Value::Bool(false) => {}
                        _ => return Err("filter callback must return a boolean".into()),
                    }
                }
            }
            Ok(Value::Vector(result))
        }
        (b"reduce", [callable, initial, value]) => {
            let callable = function(callable)?;
            vector(value)?
                .iter()
                .try_fold(initial.clone(), |accumulator, item| {
                    invoke(callable, vec![accumulator, item.clone()])
                })
        }
        (b"update", [value, path, callable]) => {
            let path = path_steps(path);
            let item = lookup(value, path)?.ok_or("missing data path")?;
            let new = invoke(function(callable)?, vec![item.clone()])?;
            changed(value.clone(), path, new)
        }
        (b"group-by", [callable, value]) => {
            let callable = function(callable)?;
            let mut entries = Vec::new();
            for item in vector(value)? {
                let key = invoke(callable, vec![item.clone()])?;
                let key = string(&key)?;
                if let Some((_, Value::Vector(items))) =
                    entries.iter_mut().find(|(name, _)| name == key)
                {
                    items.push(item.clone());
                } else {
                    entries.push((key.into(), Value::Vector(vec![item.clone()])));
                }
            }
            Ok(Value::Dict(entries))
        }
        (b"sort-by", [callable, value]) => {
            let callable = function(callable)?;
            let mut keyed = Vec::new();
            for item in vector(value)? {
                let key = invoke(callable, vec![item.clone()])?;
                let key = SortKey::new(key)?;
                if let Some((previous, _)) = keyed.first()
                    && std::mem::discriminant(previous) != std::mem::discriminant(&key)
                {
                    return Err("sort-by keys must have the same type".into());
                }
                keyed.push((key, item.clone()));
            }
            keyed.sort_by(|(a, _), (b, _)| a.compare(b));
            Ok(Value::Vector(
                keyed.into_iter().map(|(_, item)| item).collect(),
            ))
        }
        _ => Err(format!(
            "invalid arguments to {}",
            String::from_utf8_lossy(name)
        )),
    }
}

enum SortKey {
    Text(String),
    Number {
        sign: i8,
        magnitude: BigInt,
        digits: String,
    },
}

impl SortKey {
    fn new(value: Value) -> Result<Self, String> {
        match value {
            Value::String(text) => Ok(Self::Text(text)),
            Value::Number(number) => {
                let (negative, digits, power) =
                    decimal_parts(&number).ok_or("invalid decimal number")?;
                let sign = if digits == "0" {
                    0
                } else if negative {
                    -1
                } else {
                    1
                };
                let magnitude = power + digits.len();
                Ok(Self::Number {
                    sign,
                    magnitude,
                    digits,
                })
            }
            _ => Err("sort-by callback must return a string or finite number".into()),
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (
                Self::Number {
                    sign: a,
                    magnitude: am,
                    digits: ad,
                },
                Self::Number {
                    sign: b,
                    magnitude: bm,
                    digits: bd,
                },
            ) => a.cmp(b).then_with(|| {
                let order = am.cmp(bm).then_with(|| ad.cmp(bd));
                match a {
                    0 => Ordering::Equal,
                    -1 => order.reverse(),
                    _ => order,
                }
            }),
            _ => unreachable!("sort keys were checked before sorting"),
        }
    }
}
