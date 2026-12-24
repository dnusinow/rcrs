use super::{
    MAX_INPUT_BYTES, NonFinite, Value, decimal_parts, encode_document, is_number, parse,
    parse_document,
};
use crate::core::Argument;
use num_bigint::BigInt;
use std::cmp::Ordering;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;

// The evaluator and help catalog share the operation inventory.
macro_rules! operations {
    ($($name:literal),* $(,)?) => {
        pub const OPERATIONS: &[&[u8]] = &[$($name.as_bytes()),*];
        pub(crate) const LIBRARY_SPELLINGS: &[(&str, &str, &str)] = &[
            $(($name, concat!(":", $name), concat!("rcrs:", $name))),*,
            ("to", ":to", "rcrs:to"),
            ("ref", ":ref", "rcrs:ref"),
        ];
    };
}

operations!(
    "read",
    "parse",
    "encode",
    "get",
    "has?",
    "type",
    "count",
    "keys",
    "vals",
    "entries",
    "vector",
    "assoc",
    "dissoc",
    "conj",
    "merge",
    "first",
    "rest",
    "take",
    "drop",
    "slice",
    "concat",
    "reverse",
    "select-keys",
    "rename-keys",
    "eq?",
    "null?",
    "empty?",
    "vector?",
    "dict?",
    "string?",
    "number?",
    "boolean?",
    "function?",
    "datetime?",
    "finite?",
    "integer?",
    "to-number",
    "to-integer",
    "to-boolean",
    "to-string",
    "to-datetime",
    "map",
    "filter",
    "reduce",
    "sort-by",
    "group-by",
    "update",
);

pub fn is_operation(name: &[u8]) -> bool {
    OPERATIONS.contains(&name)
}

pub fn as_value(argument: &Argument) -> Result<Value, String> {
    match argument {
        Argument::Value(value) => Ok(value.clone()),
        Argument::Word(word) => Ok(match word.to_str() {
            Some(text) => Value::String(text.into()),
            None => Value::Bytes(word.as_bytes().to_vec()),
        }),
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
        crate::core::process::read_pipeline_input(
            std::io::stdin(),
            libc::STDIN_FILENO,
            &mut input,
            MAX_INPUT_BYTES + 1,
        )
    } else {
        std::fs::File::open(path).and_then(|file| {
            let fd = file.as_raw_fd();
            crate::core::process::read_pipeline_input(file, fd, &mut input, MAX_INPUT_BYTES + 1)
        })
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;
    parse_document(format, &input).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn project(value: &Value) -> Result<Vec<Vec<u8>>, String> {
    enum Pending<'a> {
        Value(&'a Value),
        Key(&'a str),
    }
    let mut words = Vec::new();
    let mut pending = vec![Pending::Value(value)];
    while let Some(item) = pending.pop() {
        match item {
            Pending::Key(key) => words.push(key.as_bytes().to_vec()),
            Pending::Value(Value::Vector(items)) => {
                pending.extend(items.iter().rev().map(Pending::Value));
            }
            Pending::Value(Value::Dict(entries)) => {
                for (key, value) in entries.iter().rev() {
                    pending.push(Pending::Value(value));
                    pending.push(Pending::Key(key));
                }
            }
            Pending::Value(value) => {
                let scalar = to_string(value)
                    .map_err(|_| format!("cannot project {} to a shell word", type_name(value)))?;
                words.push(string_bytes(&scalar)?.to_vec());
            }
        }
    }
    Ok(words)
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::String(_) | Value::Bytes(_) => "string",
        Value::Number(_) | Value::NonFinite(_) => "number",
        Value::Vector(_) => "vector",
        Value::Dict(_) => "dictionary",
        Value::DateTime(_) => "datetime",
        Value::Function(_) => "function",
        Value::Namespace(_) => "namespace",
    }
}

fn string(value: &Value) -> Result<&str, String> {
    std::str::from_utf8(string_bytes(value)?).map_err(|_| "expected a valid UTF-8 string".into())
}

fn string_bytes(value: &Value) -> Result<&[u8], String> {
    match value {
        Value::String(text) => Ok(text.as_bytes()),
        Value::Bytes(bytes) => Ok(bytes),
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

fn integral_number(value: &Value) -> bool {
    let Value::Number(number) = value else {
        return false;
    };
    decimal_parts(number)
        .is_some_and(|(_, digits, power)| digits == "0" || power.sign() != num_bigint::Sign::Minus)
}

fn to_number(value: &Value) -> Option<Value> {
    match value {
        Value::Number(_) | Value::NonFinite(_) => Some(value.clone()),
        _ => {
            let text = string(value).ok()?;
            is_number(text).then(|| Value::Number(text.into()))
        }
    }
}

fn to_string(value: &Value) -> Result<Value, String> {
    let text = match value {
        Value::String(_) | Value::Bytes(_) => return Ok(value.clone()),
        Value::Number(text) | Value::DateTime(text) => text,
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::Null => "null",
        Value::NonFinite(NonFinite::NaN) => "nan",
        Value::NonFinite(NonFinite::PositiveInfinity) => "inf",
        Value::NonFinite(NonFinite::NegativeInfinity) => "-inf",
        other => {
            return Err(format!(
                "to-string requires a scalar, got {}",
                type_name(other)
            ));
        }
    };
    Ok(Value::String(text.into()))
}

fn unsigned_string(text: &str) -> Option<usize> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().unwrap_or(usize::MAX))
}

fn unsigned(value: &Value) -> Result<usize, String> {
    if matches!(value, Value::String(_) | Value::Bytes(_)) {
        return unsigned_string(string(value)?)
            .ok_or_else(|| "expected a nonnegative integer".into());
    }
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

pub(crate) enum PathPart<'a> {
    Key(&'a str),
    Index(usize),
}

fn path_parts(path: &[Value]) -> Result<Vec<PathPart<'_>>, String> {
    path.iter()
        .map(|part| match part {
            Value::String(_) | Value::Bytes(_) => string(part).map(PathPart::Key),
            Value::Number(_) => position(part).map(PathPart::Index),
            _ => Err("data path requires string keys or positive integer positions".to_owned()),
        })
        .collect()
}

fn lookup_step<'a>(value: &'a Value, part: &PathPart<'_>) -> Result<Option<&'a Value>, String> {
    Ok(match (value, part) {
        (Value::Vector(items), PathPart::Index(index)) => items.get(*index),
        (Value::Vector(items), PathPart::Key(index)) => {
            let index =
                unsigned_string(index).ok_or("vector path requires a positive integer position")?;
            items.get(
                index
                    .checked_sub(1)
                    .ok_or("vector positions start at one")?,
            )
        }
        (Value::Dict(entries), PathPart::Key(key)) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, item)| item),
        (Value::Dict(_), _) => return Err("dictionary path requires a string key".into()),
        (other, _) => return Err(format!("cannot traverse {}", type_name(other))),
    })
}

fn lookup_parts(
    mut value: &Value,
    parts: &[PathPart<'_>],
    resolve: &impl Fn(u64, &[PathPart<'_>]) -> Result<Option<(Value, usize)>, String>,
) -> Result<Option<Value>, String> {
    for (index, part) in parts.iter().enumerate() {
        if let Value::Namespace(id) = value {
            let Some((selected, consumed)) = resolve(*id, &parts[index..])? else {
                return Ok(None);
            };
            return lookup_parts(&selected, &parts[index + consumed..], resolve);
        }
        let Some(next) = lookup_step(value, part)? else {
            return Ok(None);
        };
        value = next;
    }
    Ok(Some(value.clone()))
}

pub(crate) fn has_with(
    value: &Value,
    selector: &Value,
    resolve: impl Fn(u64, &[PathPart<'_>]) -> Result<Option<(Value, usize)>, String>,
) -> Result<bool, String> {
    if let Value::Vector(items) = value
        && !matches!(selector, Value::Vector(_))
    {
        return Ok(items.contains(selector));
    }
    Ok(lookup_parts(value, &path_parts(path_steps(selector))?, &resolve)?.is_some())
}

fn no_namespace(_id: u64, _path: &[PathPart<'_>]) -> Result<Option<(Value, usize)>, String> {
    Err("namespace lookup requires its shell evaluator".into())
}

/// A nonempty vector consisting of vectors selects independent paths.
/// The empty vector is the identity path; mixed path and scalar shapes
/// are rejected by the ordinary path validator.
pub(crate) fn multiple_paths(selector: &Value) -> bool {
    matches!(selector, Value::Vector(items) if !items.is_empty() && items.iter().all(|item| matches!(item, Value::Vector(_))))
}

pub(crate) fn select_path(
    value: &Value,
    selector: &Value,
    default: Option<&Value>,
) -> Result<Value, String> {
    select_path_with(value, selector, default, no_namespace)
}

/// Resolve a namespace only when traversal reaches it. A selected handle,
/// including a handle nested in a collection, remains a live reference.
pub(crate) fn select_path_with(
    value: &Value,
    selector: &Value,
    default: Option<&Value>,
    resolve: impl Fn(u64, &[PathPart<'_>]) -> Result<Option<(Value, usize)>, String>,
) -> Result<Value, String> {
    let single = |path: &Value| {
        lookup_parts(value, &path_parts(path_steps(path))?, &resolve)?
            .or_else(|| default.cloned())
            .ok_or_else(|| "missing data path".into())
    };
    if multiple_paths(selector) {
        let Value::Vector(paths) = selector else {
            unreachable!()
        };
        paths
            .iter()
            .map(single)
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Vector)
    } else {
        single(selector)
    }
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
        (b"read", [format, path]) => read_file(
            string(format)?,
            std::ffi::OsStr::from_bytes(string_bytes(path)?),
        ),
        (b"parse", [format, text]) => parse(string(format)?, string_bytes(text)?),
        (b"encode", [format, value]) => encode_document(string(format)?, value).map(Value::String),
        (b"get", [path, default @ .., value]) if default.len() <= 1 => {
            select_path(value, path, default.first())
        }
        (b"has?", [path, value]) => Ok(Value::Bool(has_with(value, path, no_namespace)?)),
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
        (b"conj", [later @ .., value]) => {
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
        (b"select-keys", [keys, value]) => {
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
        (b"rename-keys", [renames, value]) => {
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
            Value::Bytes(bytes) => bytes.is_empty(),
            Value::Vector(items) => items.is_empty(),
            Value::Dict(entries) => entries.is_empty(),
            other => return Err(format!("cannot test whether {} is empty", type_name(other))),
        })),
        (
            b"vector?" | b"dict?" | b"string?" | b"number?" | b"boolean?" | b"function?"
            | b"datetime?",
            [value],
        ) => {
            let name = &name[..name.len() - 1];
            let kind = type_name(value).as_bytes();
            Ok(Value::Bool(
                name == kind || (name == b"dict" && kind == b"dictionary"),
            ))
        }
        (b"finite?", [value]) => Ok(Value::Bool(matches!(value, Value::Number(_)))),
        (b"integer?", [value]) => Ok(Value::Bool(integral_number(value))),
        (b"to-number" | b"to-integer", [value]) => {
            let number = to_number(value).ok_or_else(|| {
                format!(
                    "{} requires a number or a string in JSON number notation",
                    String::from_utf8_lossy(name)
                )
            })?;
            if name == b"to-integer" && !integral_number(&number) {
                return Err("to-integer requires a finite integral value".into());
            }
            Ok(number)
        }
        (b"to-boolean", [Value::Bool(value)]) => Ok(Value::Bool(*value)),
        (b"to-boolean", [value]) => match string(value).ok() {
            Some("true") => Ok(Value::Bool(true)),
            Some("false") => Ok(Value::Bool(false)),
            _ => Err("to-boolean requires a boolean or the string true or false".into()),
        },
        (b"to-string", [value]) => to_string(value),
        (b"to-datetime", [value @ Value::DateTime(_)]) => Ok(value.clone()),
        (b"to-datetime", [value]) => {
            let text = string(value).map_err(|error| format!("to-datetime: {error}"))?;
            let datetime = text
                .parse::<toml_edit::Datetime>()
                .map_err(|error| format!("to-datetime: expected a TOML date/time: {error}"))?;
            Ok(Value::DateTime(datetime.to_string()))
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
        (b"update", [path, callable, value]) => {
            let path = path_steps(path);
            let item = lookup_parts(value, &path_parts(path)?, &no_namespace)?
                .ok_or("missing data path")?;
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
    Text(Vec<u8>),
    Number {
        sign: i8,
        magnitude: BigInt,
        digits: String,
    },
}

impl SortKey {
    fn new(value: Value) -> Result<Self, String> {
        match value {
            Value::String(text) => Ok(Self::Text(text.into_bytes())),
            Value::Bytes(bytes) => Ok(Self::Text(bytes)),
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
