use super::Session;
use super::menu_host::MenuHost;
use super::terminal_policy::ResolvedColors;
use rcrs::core::{Argument, Shell};
use rcrs::data::Value;
use rcrs::editor::{
    CardField, CardItem, CardStepperHooks, RecordPickerConfig, RecordPickerHooks, ResolvedMenu,
    StepKeyKind, StepKeySpec, pick_records, step_cards,
};
use std::env;
use std::ffi::OsString;

struct SessionPickerHooks<'a> {
    session: &'a Session,
    shell: &'a mut Shell,
    status_words: Vec<OsString>,
    colors: ResolvedColors,
    menu_host: MenuHost,
    preview_fn: Option<Value>,
}

impl RecordPickerHooks for SessionPickerHooks<'_> {
    fn menu_frontend(&self, context: &str) -> ResolvedMenu {
        self.session.menus.borrow().resolve(context)
    }

    fn open_menu(&mut self, session_id: u64, frontend: &ResolvedMenu) {
        self.menu_host.open(self.shell, session_id, frontend);
    }

    fn close_menu(&mut self) {
        self.menu_host.close();
    }

    fn menu_cwd(&self) -> Value {
        let cwd = env::current_dir().unwrap_or_default();
        MenuHost::cwd_value(&cwd)
    }

    fn menu_callback(
        &mut self,
        session_id: u64,
        name: &str,
        snapshot: Value,
    ) -> Option<Result<Value, String>> {
        self.menu_host
            .callback(self.shell, &self.status_words, session_id, name, snapshot)
    }

    fn cancel_menu_callback(&mut self) {
        self.menu_host.cancel();
    }

    fn has_preview_hook(&self) -> bool {
        self.preview_fn.is_some()
    }

    fn preview_item(&mut self, index: usize, item: &Value) -> Option<String> {
        let callable = self.preview_fn.as_ref()?;
        let args = vec![
            Argument::Value(item.clone()),
            Argument::Value(Value::Number((index + 1).to_string())),
        ];
        match self.shell.call_callable(callable, args) {
            Ok(Some(Value::String(text))) => Some(text),
            Ok(Some(Value::Null)) | Ok(None) => None,
            Ok(Some(other)) => rcrs::data::encode("json", &other).ok(),
            Err(error) => Some(format!("preview error: {error}")),
        }
    }

    fn style(&self, role: &str) -> Option<String> {
        self.session
            .themes
            .borrow()
            .active()
            .role(role)
            .map(|style| style.ansi_prefix(self.colors.capability, self.colors.no_color))
    }
}

struct SessionStepperHooks<'a> {
    session: &'a Session,
    shell: &'a mut Shell,
    colors: ResolvedColors,
}

impl CardStepperHooks for SessionStepperHooks<'_> {
    fn call_action(&mut self, callable: &Value, card: &Value, index: usize) -> Result<(), String> {
        let args = vec![
            Argument::Value(card.clone()),
            Argument::Value(Value::Number((index + 1).to_string())),
        ];
        self.shell
            .call_callable(callable, args)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn style(&self, role: &str) -> Option<String> {
        self.session
            .themes
            .borrow()
            .active()
            .role(role)
            .map(|style| style.ansi_prefix(self.colors.capability, self.colors.no_color))
    }
}

pub(super) fn menu_pick(session: &Session, shell: &mut Shell, args: &[Argument]) -> i32 {
    match run_menu_pick(session, shell, args) {
        Ok(Some(value)) => {
            shell.set_data_result(value);
            0
        }
        Ok(None) => 1,
        Err(error) => {
            eprintln!("menu pick: {error}");
            1
        }
    }
}

pub(super) fn menu_step(session: &Session, shell: &mut Shell, args: &[Argument]) -> i32 {
    match run_menu_step(session, shell, args) {
        Ok(Some(value)) => {
            shell.set_data_result(value);
            0
        }
        Ok(None) => 1,
        Err(error) => {
            eprintln!("menu step: {error}");
            1
        }
    }
}

fn run_menu_pick(
    session: &Session,
    shell: &mut Shell,
    args: &[Argument],
) -> Result<Option<Value>, String> {
    let mut config = RecordPickerConfig::default();
    let mut preview_fn: Option<Value> = None;
    let mut items_arg: Option<Value> = None;
    let mut end_opts = false;
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        if !end_opts && let Some(flag) = arg_as_str_opt(arg) {
            match flag {
                "--" => {
                    end_opts = true;
                    i += 1;
                    continue;
                }
                "--single" => {
                    config.single = true;
                    i += 1;
                    continue;
                }
                "--title" => {
                    let value = next_arg(args, &mut i, "--title")?;
                    config.title = Some(arg_to_string(value, "--title")?);
                    i += 1;
                    continue;
                }
                "--context" => {
                    let value = next_arg(args, &mut i, "--context")?;
                    config.context = arg_to_string(value, "--context")?;
                    i += 1;
                    continue;
                }
                "--label" => {
                    let value = next_arg(args, &mut i, "--label")?;
                    config.label_key = arg_to_string(value, "--label")?;
                    i += 1;
                    continue;
                }
                "--group" => {
                    let value = next_arg(args, &mut i, "--group")?;
                    config.group_key = arg_to_string(value, "--group")?;
                    i += 1;
                    continue;
                }
                "--detail" => {
                    let value = next_arg(args, &mut i, "--detail")?;
                    config.detail_key = arg_to_string(value, "--detail")?;
                    i += 1;
                    continue;
                }
                "--query" => {
                    let value = next_arg(args, &mut i, "--query")?;
                    config.initial_query = arg_to_string(value, "--query")?;
                    i += 1;
                    continue;
                }
                "--index" => {
                    let value = next_arg(args, &mut i, "--index")?;
                    let raw = parse_one_based_index(value, "--index")?;
                    config.initial_index = Some(raw - 1);
                    i += 1;
                    continue;
                }
                "--preview" => {
                    let value = next_arg(args, &mut i, "--preview")?;
                    preview_fn = Some(arg_to_callable(value, "--preview")?);
                    i += 1;
                    continue;
                }
                "--keys" => {
                    let value = next_arg(args, &mut i, "--keys")?;
                    config.expect_keys.extend(parse_expect_keys(value)?);
                    i += 1;
                    continue;
                }
                other if other.starts_with("--") => {
                    return Err(format!("unknown option {other:?}"));
                }
                _ => {}
            }
        }
        if items_arg.is_some() {
            return Err(
                "usage: menu pick [--single] [--title TEXT] [--context CTX] [--label KEY] [--group KEY] [--detail KEY] [--preview FN] [--keys KEYS] [--query TEXT] [--index N] ITEMS"
                    .into(),
            );
        }
        items_arg = Some(arg_into_value(arg)?);
        i += 1;
    }

    let Some(Value::Vector(items)) = items_arg else {
        return Err("expected a vector of items".into());
    };
    if items.is_empty() {
        return Err("expected a non-empty vector of items".into());
    }

    let status_words = shell.variable(b"status").unwrap_or_default();
    let colors = session.colors();
    let mut hooks = SessionPickerHooks {
        session,
        shell,
        status_words,
        colors,
        menu_host: MenuHost::default(),
        preview_fn,
    };

    let result = pick_records(items, config, &mut hooks).map_err(|err| err.to_string())?;
    Ok(result.map(|picked| {
        Value::Dict(vec![
            ("key".into(), Value::String(picked.key)),
            (
                "indices".into(),
                Value::Vector(
                    picked
                        .indices
                        .into_iter()
                        .map(|idx| Value::Number((idx + 1).to_string()))
                        .collect(),
                ),
            ),
            ("items".into(), Value::Vector(picked.items)),
            ("query".into(), Value::String(picked.query)),
            (
                "cursor".into(),
                picked
                    .cursor
                    .map_or(Value::Null, |idx| Value::Number((idx + 1).to_string())),
            ),
        ])
    }))
}

fn run_menu_step(
    session: &Session,
    shell: &mut Shell,
    args: &[Argument],
) -> Result<Option<Value>, String> {
    let mut title: Option<String> = None;
    let mut keys_value: Option<Value> = None;
    let mut start_index = 0usize;
    let mut cards_arg: Option<Value> = None;
    let mut end_opts = false;
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        if !end_opts && let Some(flag) = arg_as_str_opt(arg) {
            match flag {
                "--" => {
                    end_opts = true;
                    i += 1;
                    continue;
                }
                "--title" => {
                    let value = next_arg(args, &mut i, "--title")?;
                    title = Some(arg_to_string(value, "--title")?);
                    i += 1;
                    continue;
                }
                "--keys" => {
                    let value = next_arg(args, &mut i, "--keys")?;
                    keys_value = Some(arg_into_value(value)?);
                    i += 1;
                    continue;
                }
                "--index" => {
                    let value = next_arg(args, &mut i, "--index")?;
                    start_index = parse_one_based_index(value, "--index")? - 1;
                    i += 1;
                    continue;
                }
                other if other.starts_with("--") => {
                    return Err(format!("unknown option {other:?}"));
                }
                _ => {}
            }
        }
        if cards_arg.is_some() {
            return Err("usage: menu step [--title TEXT] --keys DICT [--index N] CARDS".into());
        }
        cards_arg = Some(arg_into_value(arg)?);
        i += 1;
    }

    let Some(Value::Vector(raw_cards)) = cards_arg else {
        return Err("expected a vector of cards".into());
    };
    if raw_cards.is_empty() {
        return Err("expected a non-empty vector of cards".into());
    }
    let Some(keys_value) = keys_value else {
        return Err("missing required --keys specification".into());
    };
    let specs = parse_step_keys(&keys_value)?;
    let cards: Vec<CardItem> = raw_cards
        .into_iter()
        .map(parse_card_item)
        .collect::<Result<_, _>>()?;

    let colors = session.colors();
    let mut hooks = SessionStepperHooks {
        session,
        shell,
        colors,
    };

    let outcome =
        step_cards(cards, specs, title, start_index, &mut hooks).map_err(|err| err.to_string())?;
    Ok(outcome.map(|done| {
        Value::Dict(vec![
            ("completed".into(), Value::Bool(done.completed)),
            (
                "action".into(),
                Value::String(done.action.unwrap_or_default()),
            ),
            (
                "index".into(),
                done.index
                    .map_or(Value::Null, |idx| Value::Number((idx + 1).to_string())),
            ),
            (
                "results".into(),
                Value::Vector(
                    done.results
                        .into_iter()
                        .map(|entry| {
                            Value::Dict(vec![
                                ("index".into(), Value::Number((entry.index + 1).to_string())),
                                ("key".into(), Value::String(entry.key)),
                                ("note".into(), Value::String(entry.note)),
                                ("card".into(), entry.card),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }))
}

fn next_arg<'a>(
    args: &'a [Argument],
    index: &mut usize,
    flag: &str,
) -> Result<&'a Argument, String> {
    *index += 1;
    args.get(*index)
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn arg_as_str_opt(arg: &Argument) -> Option<&str> {
    match arg {
        Argument::Word(word) => word.to_str(),
        Argument::Value(Value::String(text)) => Some(text.as_str()),
        _ => None,
    }
}

fn arg_to_string(arg: &Argument, flag: &str) -> Result<String, String> {
    match arg {
        Argument::Word(word) => word
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("{flag} requires UTF-8 text")),
        Argument::Value(Value::String(text)) => Ok(text.clone()),
        Argument::Value(Value::Number(num)) => Ok(num.clone()),
        _ => Err(format!("{flag} requires a string")),
    }
}

fn arg_into_value(arg: &Argument) -> Result<Value, String> {
    match arg {
        Argument::Value(value) => Ok(value.clone()),
        Argument::Word(word) => Ok(match word.to_str() {
            Some(text) => Value::String(text.to_owned()),
            None => {
                use std::os::unix::ffi::OsStrExt;
                Value::Bytes(word.as_bytes().to_vec())
            }
        }),
    }
}

fn arg_to_callable(arg: &Argument, flag: &str) -> Result<Value, String> {
    match arg {
        Argument::Value(value @ Value::Function(_)) => Ok(value.clone()),
        Argument::Value(Value::String(name)) if !name.is_empty() => Ok(Value::String(name.clone())),
        Argument::Word(word) => {
            let name = word
                .to_str()
                .ok_or_else(|| format!("{flag} requires a callable or UTF-8 function name"))?;
            if name.is_empty() {
                return Err(format!("{flag} requires a non-empty function name"));
            }
            Ok(Value::String(name.to_owned()))
        }
        _ => Err(format!(
            "{flag} requires a callable function or function name"
        )),
    }
}

fn parse_one_based_index(arg: &Argument, flag: &str) -> Result<usize, String> {
    let raw = arg_to_string(arg, flag)?;
    let parsed = raw
        .parse::<usize>()
        .map_err(|_| format!("{flag} expects a positive integer, got {raw:?}"))?;
    if parsed == 0 {
        return Err(format!("{flag} is 1-based and must be >= 1"));
    }
    Ok(parsed)
}

fn parse_expect_keys(arg: &Argument) -> Result<Vec<String>, String> {
    match arg {
        Argument::Value(Value::Vector(entries)) => entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) if !text.trim().is_empty() => Ok(text.trim().to_owned()),
                _ => Err("--keys vector elements must be non-empty strings".into()),
            })
            .collect(),
        _ => {
            let raw = arg_to_string(arg, "--keys")?;
            Ok(raw
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect())
        }
    }
}

fn parse_card_item(value: Value) -> Result<CardItem, String> {
    let Value::Dict(fields) = &value else {
        let body = rcrs::data::encode("json", &value).unwrap_or_else(|_| format!("{value:?}"));
        return Ok(CardItem {
            header: None,
            title: None,
            body,
            fields: Vec::new(),
            detail: None,
            original: value,
        });
    };
    let get = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, val)| val)
    };
    let opt_str = |name: &str| -> Result<Option<String>, String> {
        match get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(other) => Ok(Some(
                rcrs::data::encode("json", other).unwrap_or_else(|_| format!("{other:?}")),
            )),
        }
    };
    let header = opt_str("header")?;
    let title = opt_str("title")?;
    let body = opt_str("body")?
        .or_else(|| opt_str("label").ok().flatten())
        .unwrap_or_default();
    let detail = opt_str("detail")?;
    let mut card_fields = Vec::new();
    if let Some(raw_fields) = get("fields") {
        let Value::Vector(entries) = raw_fields else {
            return Err("card 'fields' must be a vector of {label, value} dictionaries".into());
        };
        for entry in entries {
            let Value::Dict(pairs) = entry else {
                return Err("each card field must be a {label, value} dictionary".into());
            };
            let label = pairs
                .iter()
                .find(|(k, _)| k == "label")
                .and_then(|(_, v)| match v {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .ok_or("card field missing string 'label'")?;
            let val = pairs
                .iter()
                .find(|(k, _)| k == "value")
                .map(|(_, v)| match v {
                    Value::String(s) => s.clone(),
                    other => {
                        rcrs::data::encode("json", other).unwrap_or_else(|_| format!("{other:?}"))
                    }
                })
                .unwrap_or_default();
            card_fields.push(CardField { label, value: val });
        }
    }
    Ok(CardItem {
        header,
        title,
        body,
        fields: card_fields,
        detail,
        original: value,
    })
}

fn parse_step_keys(value: &Value) -> Result<Vec<StepKeySpec>, String> {
    match value {
        Value::Dict(entries) => entries
            .iter()
            .map(|(key, desc)| parse_step_key_spec(key, desc))
            .collect(),
        Value::Vector(entries) => entries
            .iter()
            .map(|entry| {
                let Value::Dict(fields) = entry else {
                    return Err("--keys vector elements must be dictionaries".into());
                };
                let key = fields
                    .iter()
                    .find(|(k, _)| k == "key")
                    .and_then(|(_, v)| match v {
                        Value::String(s) => Some(s.as_str()),
                        _ => None,
                    })
                    .ok_or("step key dictionary missing string 'key'")?;
                parse_step_key_spec(key, entry)
            })
            .collect(),
        _ => Err("--keys must be a dictionary or vector of key specifications".into()),
    }
}

fn parse_step_key_spec(key: &str, desc: &Value) -> Result<StepKeySpec, String> {
    if let Value::String(label) = desc {
        return Ok(StepKeySpec {
            key: key.to_owned(),
            label: label.clone(),
            kind: StepKeyKind::Record,
        });
    }
    let Value::Dict(fields) = desc else {
        return Err(format!(
            "step key {key:?} specification must be a dictionary or label string"
        ));
    };
    let get = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, val)| val);
    let label = match get("label") {
        Some(Value::String(text)) => text.clone(),
        None => key.to_owned(),
        _ => return Err(format!("step key {key:?} 'label' must be a string")),
    };
    let kind_name = match get("kind") {
        Some(Value::String(text)) => text.as_str(),
        None => "record",
        _ => return Err(format!("step key {key:?} 'kind' must be a string")),
    };
    let kind = match kind_name {
        "record" => StepKeyKind::Record,
        "note" => StepKeyKind::Note,
        "toggle-detail" => StepKeyKind::ToggleDetail,
        "yield" => StepKeyKind::Yield,
        "quit" => StepKeyKind::Quit,
        "call" => {
            let callable = get("fn").ok_or_else(|| {
                format!("step key {key:?} with kind 'call' requires a 'fn' callable")
            })?;
            match callable {
                Value::Function(_) => StepKeyKind::Call(callable.clone()),
                Value::String(name) if !name.is_empty() => StepKeyKind::Call(callable.clone()),
                _ => {
                    return Err(format!(
                        "step key {key:?} 'fn' must be a callable function or function name"
                    ));
                }
            }
        }
        other => return Err(format!("unknown step key kind {other:?}")),
    };
    Ok(StepKeySpec {
        key: key.to_owned(),
        label,
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_step_keys_from_dict_and_vector() {
        let dict = Value::Dict(vec![
            ("y".into(), Value::String("Yes".into())),
            (
                "c".into(),
                Value::Dict(vec![
                    ("label".into(), Value::String("Comment".into())),
                    ("kind".into(), Value::String("note".into())),
                ]),
            ),
            (
                "o".into(),
                Value::Dict(vec![
                    ("label".into(), Value::String("Open".into())),
                    ("kind".into(), Value::String("call".into())),
                    ("fn".into(), Value::String("open_item".into())),
                ]),
            ),
        ]);
        let specs = parse_step_keys(&dict).unwrap();
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].key, "y");
        assert_eq!(specs[0].kind, StepKeyKind::Record);
        assert_eq!(specs[1].kind, StepKeyKind::Note);
        assert_eq!(
            specs[2].kind,
            StepKeyKind::Call(Value::String("open_item".into()))
        );
    }

    #[test]
    fn parses_card_item_preserving_original_value() {
        let raw = Value::Dict(vec![
            ("header".into(), Value::String("[high]".into())),
            ("body".into(), Value::String("Proceed?".into())),
            (
                "fields".into(),
                Value::Vector(vec![Value::Dict(vec![
                    ("label".into(), Value::String("Source".into())),
                    ("value".into(), Value::String("a.rs:1".into())),
                ])]),
            ),
            ("extra".into(), Value::Bytes(vec![0xff, 0x01])),
        ]);
        let card = parse_card_item(raw.clone()).unwrap();
        assert_eq!(card.header.as_deref(), Some("[high]"));
        assert_eq!(card.body, "Proceed?");
        assert_eq!(card.fields.len(), 1);
        assert_eq!(card.original, raw);
    }
}
