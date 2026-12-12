use super::{Slot, Style, StyledRun, Theme, display_text};
use crate::data::Value;
use crate::editor::PromptNode;
use std::ffi::OsStr;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Default)]
pub struct PromptResult {
    pub primary: Option<Vec<PromptNode>>,
    pub right: Option<Vec<PromptNode>>,
    pub continuation: Option<Vec<PromptNode>>,
    pub right_line: Option<usize>,
}

impl PromptResult {
    pub fn overrides(&self, slot: Slot) -> bool {
        match slot {
            Slot::Primary => self.primary.is_some(),
            Slot::Right => self.right.is_some(),
            Slot::Continuation => self.continuation.is_some(),
        }
    }
}

/// Translate terminal colors into layout nodes. Other controls are escaped
/// like native prompt text, so renderer output cannot move the editor cursor.
pub fn external_prompt_nodes(mut output: &[u8]) -> Vec<PromptNode> {
    let mut nodes = Vec::new();
    let mut style = Style::default();
    while !output.is_empty() {
        if let Some(parameters) = output.strip_prefix(b"\x1b[") {
            let end = parameters
                .iter()
                .position(|byte| !byte.is_ascii_digit() && *byte != b';');
            if let Some(end) = end
                && parameters[end] == b'm'
            {
                style.apply_sgr(&parameters[..end]);
                output = &parameters[end + 1..];
                continue;
            }
        }
        if output[0] == b'\n' {
            nodes.push(PromptNode::LineBreak);
            output = &output[1..];
            continue;
        }
        let end = output[1..]
            .iter()
            .position(|&byte| matches!(byte, b'\x1b' | b'\n'))
            .map_or(output.len(), |index| index + 1);
        nodes.push(PromptNode::Text(StyledRun {
            text: display_text(&output[..end]),
            style: style.clone(),
        }));
        output = &output[end..];
    }
    nodes
}

type Fields = [(String, Value)];

fn field<'a>(fields: &'a Fields, name: &str) -> Option<&'a Value> {
    fields
        .iter()
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn allowed(fields: &Fields, names: &[&str]) -> Result<(), String> {
    if let Some((key, _)) = fields
        .iter()
        .find(|(key, _)| !names.contains(&key.as_str()))
    {
        Err(format!("unknown field {key}"))
    } else {
        Ok(())
    }
}

fn dict(value: &Value) -> Result<&Fields, String> {
    match value {
        Value::Dict(fields) => Ok(fields),
        _ => Err("expected a dictionary".into()),
    }
}

fn bytes(value: &Value) -> Result<&[u8], String> {
    match value {
        Value::String(text) => Ok(text.as_bytes()),
        Value::Bytes(text) => Ok(text),
        _ => Err("expected a string".into()),
    }
}

fn utf8(value: &Value) -> Result<&str, String> {
    std::str::from_utf8(bytes(value)?).map_err(|_| "expected a UTF-8 string".into())
}

fn glyph(value: Option<&Value>, default: &str, width: Option<usize>) -> Result<String, String> {
    let text = value.map(utf8).transpose()?.unwrap_or(default);
    let cells = text.width();
    if text.graphemes(true).count() != 1
        || text.chars().any(char::is_control)
        || cells == 0
        || width.is_some_and(|width| width != cells)
    {
        return Err("expected a printable glyph of the required width".into());
    }
    Ok(text.into())
}

fn style(theme: &Theme, value: Option<&Value>) -> Result<Style, String> {
    match value {
        None => Ok(Style::default()),
        Some(Value::Dict(fields)) => {
            allowed(fields, &["fg", "bg", "attrs"])?;
            let mut options = Vec::new();
            for (key, value) in fields {
                if key == "attrs" {
                    let Value::Vector(attrs) = value else {
                        return Err("attrs must be a list".into());
                    };
                    for attr in attrs {
                        options.push(("attr", OsStr::new(utf8(attr)?)));
                    }
                } else {
                    options.push((key.as_str(), OsStr::new(utf8(value)?)));
                }
            }
            Style::from_options(&options)
        }
        Some(value) => {
            let name = utf8(value)?;
            theme
                .styles
                .get(name)
                .cloned()
                .ok_or_else(|| format!("undefined style {name}"))
        }
    }
}

fn node(theme: &Theme, value: &Value, primary: bool) -> Result<PromptNode, String> {
    let fields = dict(value)?;
    let kind = field(fields, "kind").map(utf8).transpose()?;
    match kind {
        None | Some("text") => {
            allowed(fields, &["kind", "text", "style"])?;
            let value = field(fields, "text").ok_or("missing text")?;
            Ok(PromptNode::Text(StyledRun {
                text: display_text(bytes(value)?),
                style: style(theme, field(fields, "style"))?,
            }))
        }
        Some("line_break") if primary => {
            allowed(fields, &["kind"])?;
            Ok(PromptNode::LineBreak)
        }
        Some("fill") if primary => {
            allowed(fields, &["kind", "glyph", "style"])?;
            Ok(PromptNode::Fill {
                glyph: glyph(field(fields, "glyph"), "-", Some(1))?,
                style: style(theme, field(fields, "style"))?,
            })
        }
        Some("separator") => {
            allowed(fields, &["kind", "glyph", "fallback"])?;
            Ok(PromptNode::Separator {
                glyph: glyph(field(fields, "glyph"), "", None)?,
                fallback: glyph(field(fields, "fallback"), ">", None)?,
            })
        }
        Some(kind) => Err(format!("invalid node kind {kind}")),
    }
}

fn slot(theme: &Theme, fields: &Fields, name: &str) -> Result<Option<Vec<PromptNode>>, String> {
    let Some(value) = field(fields, name) else {
        return Ok(None);
    };
    let Value::Vector(values) = value else {
        return Err(format!("{name} must be a list"));
    };

    let mut fill = None;
    let mut nodes = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        let index = index + 1;
        let error = |error| format!("{name} node {index}: {error}");
        let item = node(theme, value, name == "primary").map_err(error)?;
        match &item {
            PromptNode::LineBreak => fill = None,
            PromptNode::Fill { .. } if fill.is_none() => fill = Some(index),
            PromptNode::Fill { .. } => return Err(error("a line can only have one fill".into())),
            _ => {}
        }
        nodes.push(item);
    }
    if let Some(index) = fill {
        return Err(format!(
            "{name} node {index}: fill is unavailable on the final line"
        ));
    }
    Ok(Some(nodes))
}

impl Theme {
    pub fn decode_prompt(&self, value: &Value) -> Result<PromptResult, String> {
        let fields = dict(value)?;
        allowed(fields, &["primary", "right", "continuation", "right_line"])?;
        let right_line = match field(fields, "right_line") {
            None => None,
            Some(value) => {
                let text = match value {
                    Value::Number(number) => number,
                    _ => utf8(value)?,
                };
                if text == "last" {
                    None
                } else {
                    Some(
                        text.parse::<usize>()
                            .ok()
                            .filter(|index| {
                                *index > 0 && text.bytes().all(|byte| byte.is_ascii_digit())
                            })
                            .ok_or("right_line expects a positive integer or last")?,
                    )
                }
            }
        };
        Ok(PromptResult {
            primary: slot(self, fields, "primary")?,
            right: slot(self, fields, "right")?,
            continuation: slot(self, fields, "continuation")?,
            right_line,
        })
    }
}
