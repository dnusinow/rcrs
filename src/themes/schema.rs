use super::{FunctionRequest, Kind, Predicate, Segment, Slot, Style, Theme};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::time::Duration;

pub(super) fn check_name(word: &OsStr) -> Result<&str, String> {
    if let Some(name) = word.to_str() {
        let mut bytes = name.bytes();
        if bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
            && bytes.all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte)
            })
        {
            return Ok(name);
        }
    }
    Err(format!("invalid name {word:?}"))
}

type Pairs<'a> = Vec<(&'a str, &'a OsStr)>;

fn options(words: &[OsString]) -> Result<Pairs<'_>, String> {
    let (pairs, remainder) = words.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(format!("missing value for {:?}", words.last().unwrap()));
    }
    let mut options = Vec::new();
    for pair in pairs {
        let key = as_text(&pair[0])?;
        if !matches!(key, "arg" | "attr") && options.iter().any(|(other, _)| *other == key) {
            return Err(format!("duplicate option {key}"));
        }
        options.push((key, pair[1].as_os_str()));
    }
    Ok(options)
}

fn as_text(word: &OsStr) -> Result<&str, String> {
    word.to_str()
        .ok_or_else(|| format!("expected text, got {word:?}"))
}

fn get<'a>(options: &Pairs<'a>, key: &str) -> Option<&'a OsStr> {
    options
        .iter()
        .find_map(|(name, value)| (*name == key).then_some(*value))
}

fn required<'a>(options: &Pairs<'a>, key: &str) -> Result<&'a OsStr, String> {
    get(options, key).ok_or_else(|| format!("missing option {key}"))
}

fn bool_option(options: &Pairs<'_>, key: &str, default: bool) -> Result<bool, String> {
    match get(options, key).map(OsStr::to_str) {
        None => Ok(default),
        Some(Some("true")) => Ok(true),
        Some(Some("false")) => Ok(false),
        _ => Err(format!("{key} expects true or false")),
    }
}

fn allowed(options: &Pairs<'_>, specific: &[&str], common: &[&str]) -> Result<(), String> {
    if let Some((key, _)) = options
        .iter()
        .find(|(key, _)| !specific.contains(key) && !common.contains(key))
    {
        Err(format!("unknown option {key}"))
    } else {
        Ok(())
    }
}

fn segment(slot: Slot, kind: &str, opts: &Pairs<'_>) -> Result<Segment, String> {
    let specific: &[&str] = match kind {
        "text" => &["value"],
        "cwd" => &["home_abbrev", "components"],
        "host" => &["full"],
        "duration" => &["min_ms"],
        "function" => &["name", "arg"],
        "line_break" | "rc_prompt" | "user" | "status" | "mode" | "jobs" | "stopped_jobs"
        | "git" => &[],
        _ => return Err(format!("unknown segment kind {kind}")),
    };
    let common = ["style", "when", "prefix", "suffix"];
    allowed(
        opts,
        specific,
        if kind == "line_break" { &[] } else { &common },
    )?;
    let kind = match kind {
        "text" => Kind::Text(required(opts, "value")?.to_owned()),
        "line_break" if slot == Slot::Primary => Kind::LineBreak,
        "rc_prompt" if slot != Slot::Right => Kind::RcPrompt,
        "line_break" | "rc_prompt" => return Err(format!("{kind} is unavailable in {slot:?}")),
        "cwd" => Kind::Cwd {
            home_abbrev: bool_option(opts, "home_abbrev", true)?,
            components: get(opts, "components")
                .map(|word| {
                    as_text(word)?
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| "components expects a positive integer".to_owned())
                })
                .transpose()?,
        },
        "host" => Kind::Host {
            full: bool_option(opts, "full", false)?,
        },
        "user" => Kind::User,
        "status" => Kind::Status,
        "duration" => Kind::Duration {
            minimum: get(opts, "min_ms")
                .map(|word| {
                    as_text(word)?
                        .parse::<u64>()
                        .map(Duration::from_millis)
                        .map_err(|_| "min_ms expects a nonnegative integer".to_owned())
                })
                .transpose()?
                .unwrap_or(Duration::from_secs(2)),
        },
        "mode" => Kind::Mode,
        "jobs" => Kind::Jobs,
        "stopped_jobs" => Kind::StoppedJobs,
        "git" => Kind::Git,
        "function" => {
            let name = required(opts, "name")?.to_owned();
            if name.is_empty() {
                return Err("function name cannot be empty".into());
            }
            Kind::Function(FunctionRequest {
                name,
                args: opts
                    .iter()
                    .filter(|(key, _)| *key == "arg")
                    .map(|(_, word)| word.to_os_string())
                    .collect(),
            })
        }
        _ => unreachable!("kind checked above"),
    };
    Ok(Segment {
        kind,
        style: get(opts, "style")
            .map(check_name)
            .transpose()?
            .map(str::to_owned),
        when: match get(opts, "when").map(as_text).transpose()? {
            None | Some("always") => Predicate::Always,
            Some("failure") => Predicate::Failure,
            Some("vi") => Predicate::Vi,
            Some("jobs") => Predicate::Jobs,
            Some("git") => Predicate::Git,
            Some(value) => return Err(format!("unknown predicate {value}")),
        },
        prefix: get(opts, "prefix").unwrap_or_default().to_owned(),
        suffix: get(opts, "suffix").unwrap_or_default().to_owned(),
    })
}

fn record(theme: &mut Theme, tag: &str, words: &[OsString]) -> Result<(), String> {
    match (tag, words) {
        ("style", [name, fields @ ..]) => {
            let name = check_name(name)?;
            let opts = options(fields)?;
            allowed(&opts, &["fg", "bg", "attr"], &[])?;
            theme
                .styles
                .insert(name.to_owned(), Style::from_options(&opts)?);
        }
        ("segment", [slot, kind, fields @ ..]) => {
            let slot = Slot::parse(slot)?;
            let segment = segment(slot, as_text(kind)?, &options(fields)?)?;
            theme.slots[slot as usize]
                .get_or_insert_with(Vec::new)
                .push(segment);
        }
        ("prompt", [name, fields @ ..]) => {
            if theme.prompt.is_some() {
                return Err("duplicate prompt record".into());
            }
            if name.is_empty() {
                return Err("prompt function name cannot be empty".into());
            }
            let opts = options(fields)?;
            allowed(&opts, &["arg"], &[])?;
            theme.prompt = Some(FunctionRequest {
                name: name.clone(),
                args: opts
                    .into_iter()
                    .map(|(_, value)| value.to_owned())
                    .collect(),
            });
        }
        ("clear", [slot]) => theme.slots[Slot::parse(slot)? as usize] = Some(Vec::new()),
        ("role", [role, style]) => {
            let role = as_text(role)?;
            if !matches!(
                role,
                "command"
                    | "quote"
                    | "operator"
                    | "diagnostic"
                    | "completion_query"
                    | "completion_group"
                    | "completion_match"
                    | "completion_mark"
                    | "completion_selected"
                    | "completion_description"
            ) {
                return Err(format!("unknown role {role}"));
            }
            theme
                .roles
                .insert(role.to_owned(), check_name(style)?.to_owned());
        }
        _ => return Err(format!("invalid theme record or edit {tag}")),
    }
    Ok(())
}

fn validate(theme: &Theme) -> Result<(), String> {
    let references = theme.roles.values().chain(
        theme
            .slots
            .iter()
            .flatten()
            .flatten()
            .filter_map(|segment| segment.style.as_ref()),
    );
    for name in references {
        if !theme.styles.contains_key(name) {
            return Err(format!("undefined style {name}"));
        }
    }
    Ok(())
}

pub(super) fn apply_records(theme: &mut Theme, words: &[OsString]) -> Result<(), String> {
    let mut cursor = 0;
    let mut number = 0;
    while cursor < words.len() {
        number += 1;
        if words[cursor] != "--" {
            return Err(format!(
                "expected -- before record {number}, got {:?}",
                words[cursor]
            ));
        }
        let tag = words
            .get(cursor + 1)
            .ok_or("missing record after --")
            .and_then(|word| word.to_str().ok_or("invalid theme record"))?;
        let (fixed, has_options) = match tag {
            "style" | "prompt" => (1, true),
            "segment" => (2, true),
            "role" => (2, false),
            "clear" => (1, false),
            _ => return Err(format!("record {number}: unknown kind {tag}")),
        };
        let start = cursor + 2;
        cursor = start + fixed;
        if cursor > words.len() || words[start..cursor].iter().any(|word| word == "--") {
            return Err(format!("record {number}: missing {tag} arguments"));
        }
        if has_options {
            while cursor < words.len() && words[cursor] != "--" {
                if cursor + 1 == words.len() {
                    return Err(format!(
                        "record {number}: missing value for {:?}",
                        words[cursor]
                    ));
                }
                cursor += 2;
            }
        }
        record(theme, tag, &words[start..cursor])
            .map_err(|error| format!("record {number}: {error}"))?;
    }
    validate(theme)
}

pub(super) fn apply_edit(theme: &mut Theme, tag: &str, words: &[OsString]) -> Result<(), String> {
    record(theme, tag, words)?;
    validate(theme)
}

pub(super) fn apply_structured(
    theme: &mut Theme,
    layout: &crate::data::Value,
) -> Result<(), String> {
    use crate::data::Value;
    let Value::Vector(records) = layout else {
        return Err("theme layout must be a list of dictionaries".into());
    };
    fn text(value: &Value) -> Result<OsString, String> {
        match value {
            Value::String(word) => Ok(word.into()),
            Value::Bytes(word) => Ok(OsString::from_vec(word.clone())),
            _ => Err("expected a string".into()),
        }
    }
    for (index, entry) in records.iter().enumerate() {
        let result = (|| {
            let Value::Dict(fields) = entry else {
                return Err("expected a dictionary".into());
            };
            let mut fields = fields.clone();
            let mut take = |name: &str| {
                let index = fields.iter().position(|(key, _)| key == name)?;
                Some(fields.remove(index).1)
            };
            let tag = take("record")
                .map(|word| text(&word))
                .transpose()?
                .unwrap_or_else(|| "segment".into());
            let tag = tag.to_str().ok_or("invalid record kind")?;
            let mut words = match tag {
                "segment" => {
                    let slot = take("slot")
                        .map(|word| text(&word))
                        .transpose()?
                        .unwrap_or_else(|| "primary".into());
                    vec![slot, text(&take("kind").ok_or("missing kind")?)?]
                }
                "style" => vec![text(&take("name").ok_or("missing style name")?)?],
                "prompt" => vec![text(&take("name").ok_or("missing prompt function name")?)?],
                "role" => vec![
                    text(&take("role").ok_or("missing role")?)?,
                    text(&take("style").ok_or("missing role style")?)?,
                ],
                "clear" => vec![text(&take("slot").ok_or("missing slot")?)?],
                _ => return Err(format!("unknown record kind {tag}")),
            };
            for (key, value) in fields {
                if tag == "prompt" && key != "args" {
                    return Err(format!("unknown prompt field {key}"));
                }
                if matches!(key.as_str(), "args" | "attrs") {
                    let option = if key == "args" { "arg" } else { "attr" };
                    let Value::Vector(values) = value else {
                        return Err(format!("{key} must be a list"));
                    };
                    for item in values {
                        words.push(option.into());
                        words.push(text(&item)?);
                    }
                } else {
                    words.push(key.into());
                    words.push(match value {
                        Value::Bool(value) => value.to_string().into(),
                        Value::Number(value) => value.into(),
                        other => text(&other)?,
                    });
                }
            }
            record(theme, tag, &words)
        })();
        result.map_err(|error| format!("record {}: {error}", index + 1))?;
    }
    validate(theme)
}
