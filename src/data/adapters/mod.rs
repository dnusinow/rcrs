use std::fmt::Write;

mod json;
mod toml;
mod yaml;

use super::{MAX_DEPTH, NonFinite, Value, is_number};

pub(super) use json::read as json;
pub(super) use toml::read as toml;
pub(super) use yaml::read as yaml;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Native,
    NativePretty,
    Json,
    Yaml,
    Toml,
}

impl Format {
    fn native(self) -> bool {
        matches!(self, Self::Native | Self::NativePretty)
    }
}

pub(super) fn encode(format: &str, value: &Value) -> Result<String, String> {
    let format = match format {
        "rcrs" => Format::Native,
        "json" => Format::Json,
        "yaml" => Format::Yaml,
        "toml" => Format::Toml,
        _ => return Err(format!("unknown data format {format:?}")),
    };
    encode_value(format, value)
}

pub(super) fn encode_pretty(value: &Value) -> Result<String, String> {
    encode_value(Format::NativePretty, value)
}

fn encode_value(format: Format, value: &Value) -> Result<String, String> {
    let mut output = String::new();
    if format == Format::Toml {
        let Value::Dict(entries) = value else {
            return Err("TOML document root must be a dictionary".into());
        };
        for (key, value) in entries {
            output.push_str(&toml_edit::Key::new(key).display_repr());
            output.push_str(" = ");
            write_value(&mut output, value, format, &format!("$.{key}"), 1)?;
            output.push('\n');
        }
    } else {
        write_value(&mut output, value, format, "$", 0)?;
    }
    Ok(output)
}

fn write_value(
    output: &mut String,
    value: &Value,
    format: Format,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    if depth == MAX_DEPTH {
        return Err(format!("{path}: data nesting limit exceeded"));
    }
    let invalid = |kind| format!("{path}: cannot encode {kind} in this format");
    match value {
        Value::Null if format != Format::Toml => output.push_str("null"),
        Value::Null => return Err(invalid("null")),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::String(value) => write_string(output, value, format)?,
        Value::Bytes(value) => {
            let text = std::str::from_utf8(value).map_err(|_| invalid("invalid UTF-8 string"))?;
            write_string(output, text, format)?;
        }
        Value::Number(value) => {
            if !is_number(value) {
                return Err(invalid("invalid decimal number"));
            }
            if format == Format::Toml {
                toml::validate_finite(value).map_err(|error| format!("{path}: {error}"))?;
            }
            output.push_str(value);
        }
        Value::Function(_) => return Err(invalid("function")),
        Value::Namespace(_) => return Err(invalid("namespace")),
        Value::DateTime(date) if format == Format::Toml => {
            let date: toml_edit::Datetime = date
                .parse()
                .map_err(|error| format!("{path}: invalid date/time: {error}"))?;
            output.push_str(&date.to_string());
        }
        Value::DateTime(_) => return Err(invalid("date/time")),
        Value::NonFinite(number) => output.push_str(match (format, number) {
            (Format::Yaml, NonFinite::NaN) => ".nan",
            (Format::Yaml, NonFinite::PositiveInfinity) => ".inf",
            (Format::Yaml, NonFinite::NegativeInfinity) => "-.inf",
            (Format::Toml, NonFinite::NaN) => "nan",
            (Format::Toml, NonFinite::PositiveInfinity) => "inf",
            (Format::Toml, NonFinite::NegativeInfinity) => "-inf",
            _ => return Err(invalid("non-finite number")),
        }),
        Value::Vector(values) => {
            let (open, close, separator) = if format.native() {
                ("{{", "}}", ',')
            } else {
                ("[", "]", ',')
            };
            output.push_str(open);
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.push(separator);
                    if format == Format::Native {
                        output.push(' ');
                    }
                }
                if format == Format::NativePretty {
                    indent(output, depth + 1);
                }
                let path = format!("{path}[{}]", index + 1);
                write_value(output, value, format, &path, depth + 1)?;
            }
            if format == Format::NativePretty && !values.is_empty() {
                indent(output, depth);
            }
            output.push_str(close);
        }
        Value::Dict(entries) => {
            let (open, close, separator) = if format.native() {
                ("{{", "}}", ',')
            } else {
                ("{", "}", ',')
            };
            output.push_str(open);
            if format.native() && entries.is_empty() {
                output.push(':');
            }
            for (index, (key, value)) in entries.iter().enumerate() {
                if index != 0 {
                    output.push(separator);
                    if format == Format::Native {
                        output.push(' ');
                    }
                }
                if format == Format::NativePretty {
                    indent(output, depth + 1);
                }
                match format {
                    Format::Toml => output.push_str(&toml_edit::Key::new(key).display_repr()),
                    _ => write_string(output, key, format)?,
                }
                output.push_str(match format {
                    Format::Native | Format::NativePretty => ": ",
                    Format::Toml => " = ",
                    Format::Json => ":",
                    Format::Yaml => ": ",
                });
                let path = format!("{path}.{key}");
                write_value(output, value, format, &path, depth + 1)?;
            }
            if format == Format::NativePretty && !entries.is_empty() {
                indent(output, depth);
            }
            output.push_str(close);
        }
    }
    Ok(())
}

fn indent(output: &mut String, depth: usize) {
    output.push('\n');
    output.extend(std::iter::repeat_n(' ', depth * 2));
}

fn write_string(output: &mut String, value: &str, format: Format) -> Result<(), String> {
    match format {
        Format::Json => {
            output.push_str(&serde_json::to_string(value).map_err(|error| error.to_string())?);
        }
        Format::Yaml => {
            let quoted = serde_json::to_string(value).map_err(|error| error.to_string())?;
            for ch in quoted.chars() {
                if matches!(
                    ch,
                    '\u{007f}'..='\u{009f}' | '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}'
                ) {
                    write!(output, "\\u{:04x}", ch as u32).expect("writing to a String");
                } else {
                    output.push(ch);
                }
            }
        }
        Format::Toml => output.push_str(&toml_edit::Value::from(value).to_string()),
        Format::Native | Format::NativePretty => {
            output.push('\'');
            output.push_str(&value.replace('\'', "''"));
            output.push('\'');
        }
    }
    Ok(())
}
