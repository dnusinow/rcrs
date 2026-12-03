use crate::themes::{ColorCapability, Style, StyledRun};
use std::borrow::Cow;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PromptNode {
    Text(StyledRun),
    LineBreak,
    Fill { glyph: String, style: Style },
    Separator { glyph: String, fallback: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptLayout {
    pub primary: Option<Vec<PromptNode>>,
    pub right: Option<Vec<PromptNode>>,
    pub continuation: Option<String>,
    /// A one-based logical line, or the final primary line when absent.
    pub right_line: Option<usize>,
    pub color: ColorCapability,
    pub no_color: bool,
    pub powerline: bool,
}

impl PromptLayout {
    pub(super) fn render_nodes(&self, nodes: &[PromptNode], fill: usize) -> String {
        styled_nodes(nodes, self.color, self.no_color, self.powerline, fill)
    }
}

pub fn render_prompt_nodes(
    nodes: &[PromptNode],
    color: ColorCapability,
    no_color: bool,
    powerline: bool,
) -> String {
    styled_nodes(nodes, color, no_color, powerline, 0)
}

fn styled_nodes(
    nodes: &[PromptNode],
    color: ColorCapability,
    no_color: bool,
    powerline: bool,
    fill: usize,
) -> String {
    let mut output = String::new();
    let mut previous = None;
    let mut separator = None;
    let colored_separator = powerline && !no_color && color != ColorCapability::Plain;
    let append = |output: &mut String, text: &str, style: &Style| {
        let prefix = style.ansi_prefix(color, no_color);
        output.push_str(&prefix);
        output.push_str(text);
        if !prefix.is_empty() {
            output.push_str(super::render::RESET);
        }
    };
    let transition = |output: &mut String,
                      previous: Option<&Style>,
                      separator: Option<(&str, &str)>,
                      next: Option<&Style>| {
        if let (Some(previous), Some((glyph, fallback))) = (previous, separator) {
            if colored_separator {
                append(output, glyph, &Style::separator(previous, next));
            } else {
                output.push_str(fallback);
            }
        }
    };

    for node in nodes {
        let (text, style) = match node {
            PromptNode::Text(run) if !run.text.is_empty() => {
                (Cow::Borrowed(run.text.as_str()), &run.style)
            }
            PromptNode::Fill { glyph, style } if fill > 0 => {
                (Cow::Owned(glyph.repeat(fill)), style)
            }
            PromptNode::LineBreak => {
                transition(&mut output, previous.take(), separator.take(), None);
                output.push('\n');
                continue;
            }
            PromptNode::Separator { glyph, fallback } => {
                if previous.is_some() {
                    separator.get_or_insert((glyph.as_str(), fallback.as_str()));
                }
                continue;
            }
            _ => continue,
        };
        transition(&mut output, previous, separator.take(), Some(style));
        append(&mut output, &text, style);
        previous = Some(style);
    }
    transition(&mut output, previous, separator, None);
    output
}
