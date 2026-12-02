use super::{CompletionMenu, Highlight, Search, State};
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const RESET: &str = "\x1b[0m";
const PRIMARY_PROMPT: &str = "\x1b]133;P;k=i\x07";
const SECONDARY_PROMPT: &str = "\x1b]133;P;k=s\x07";
const RIGHT_PROMPT: &str = "\x1b]133;P;k=r\x07";
const INPUT_START: &str = "\x1b]133;B\x07";

pub(super) fn visible(input: &str) -> String {
    let mut output = String::new();
    for ch in input.chars() {
        if ch.is_control() {
            use std::fmt::Write;
            let _ = write!(output, "\\u{{{:x}}}", u32::from(ch));
        } else {
            output.push(ch);
        }
    }
    output
}

#[derive(Default)]
struct Row {
    text: String,
    width: usize,
}

struct Layout {
    rows: Vec<Row>,
    width: usize,
}

impl Layout {
    fn new(width: usize) -> Self {
        Self {
            rows: vec![Row::default()],
            width: width.max(1),
        }
    }

    fn row(&mut self) -> &mut Row {
        self.rows.last_mut().unwrap()
    }

    fn advance(&mut self) {
        self.rows.push(Row::default());
    }

    fn position(&mut self) -> (usize, usize) {
        let column = self.row().width;
        if column == self.width {
            self.advance();
        }
        (self.rows.len() - 1, self.row().width)
    }

    fn grapheme(&mut self, text: &str) {
        if text == "\n" || text == "\r\n" {
            self.advance();
            return;
        }
        let cells = text.width();
        if self.row().width > 0 && self.row().width + cells > self.width {
            self.advance();
        }
        let width = self.width;
        let row = self.row();
        row.text.push_str(text);
        row.width = (row.width + cells).min(width);
    }

    fn literal(&mut self, text: &str) {
        for grapheme in text.graphemes(true) {
            self.grapheme(grapheme);
        }
    }

    fn styled(&mut self, mut text: &str) {
        while !text.is_empty() {
            let plain_end = text.find('\x1b').unwrap_or(text.len());
            self.literal(&text[..plain_end]);
            text = &text[plain_end..];
            if !text.is_empty() {
                let bytes = text.as_bytes();
                let end = match bytes.get(1) {
                    Some(b'[') => bytes[2..]
                        .iter()
                        .position(|byte| (0x40..=0x7e).contains(byte))
                        .map(|offset| offset + 3),
                    Some(b']') => text[2..]
                        .find('\x07')
                        .map(|offset| offset + 3)
                        .or_else(|| text[2..].find("\x1b\\").map(|offset| offset + 4)),
                    _ => None,
                };
                if let Some(end) = end {
                    self.row().text.push_str(&text[..end]);
                    text = &text[end..];
                } else {
                    self.literal("\\x1b");
                    text = &text[1..];
                }
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Frame {
    rows: Vec<String>,
    cursor: (usize, usize),
    suggestion: bool,
    semantic_viewport: Option<(usize, usize)>,
}

pub(super) struct Menu<'a> {
    pub state: &'a CompletionMenu,
    pub selection_style: Option<&'a str>,
    pub description_style: Option<&'a str>,
}

impl Frame {
    pub(super) fn build(
        state: &State,
        (prompts, right, semantic): (&[String], &str, bool),
        highlights: &[Highlight],
        search: Option<&Search>,
        menu: Option<Menu<'_>>,
        suggestion: Option<&str>,
        viewport: (usize, usize),
    ) -> Self {
        let (columns, height) = viewport;
        let mut layout = Layout::new(columns);
        let mut logical_line = 0;
        Self::left_prompt(&mut layout, prompts, logical_line, semantic);
        let primary_row = layout.rows.len() - 1;
        let mut cursor = None;
        let mut style = "";
        for (index, grapheme) in state.source().grapheme_indices(true) {
            if index == state.cursor() {
                cursor = Some(layout.position());
            }
            let highlight = highlights
                .iter()
                .find(|highlight| highlight.range.contains(&index))
                .map_or("", |highlight| highlight.style.as_str());
            if highlight != style {
                layout.row().text.push_str(RESET);
                layout.row().text.push_str(highlight);
                style = highlight;
            }
            match grapheme {
                "\n" | "\r\n" => {
                    logical_line += 1;
                    layout.row().text.push_str(RESET);
                    layout.advance();
                    Self::left_prompt(&mut layout, prompts, logical_line, semantic);
                    style = "";
                }
                "\t" => {
                    let width = 8 - layout.row().width % 8;
                    layout.literal(&" ".repeat(width));
                }
                other if other.chars().any(char::is_control) => {
                    layout.literal(&visible(other));
                }
                other => layout.grapheme(other),
            }
        }
        layout.row().text.push_str(RESET);
        let mut cursor = cursor.unwrap_or_else(|| layout.position());

        if let Some(suggestion) = suggestion {
            let preview = history_preview(suggestion, columns.saturating_sub(cursor.1));
            layout.row().text.push_str("\x1b[2m");
            layout.literal(&preview);
            layout.row().text.push_str(RESET);
        }

        if search.is_none()
            && menu.is_none()
            && suggestion.is_none()
            && layout.rows.len() == primary_row + 1
            && logical_line == 0
            && !right.is_empty()
        {
            let mut right_layout = Layout::new(columns);
            right_layout.styled(right);
            if right_layout.rows.len() == 1 {
                let right_width = right_layout.row().width;
                let left = layout.row();
                let right_start = columns.saturating_sub(right_width + 1);
                if right_start > left.width {
                    if semantic {
                        left.text.push_str(RIGHT_PROMPT);
                    }
                    left.text.push_str(&" ".repeat(right_start - left.width));
                    left.text.push_str(&right_layout.row().text);
                    left.text.push_str(RESET);
                }
            }
        }

        if let Some(search) = search {
            layout.advance();
            let heading = format!("History ({}): ", search.matches.len());
            let query_width = columns.saturating_sub(heading.width().saturating_add(1));
            layout.literal(&single_line(&heading, columns.saturating_sub(1)));
            layout.literal(&single_line(&visible(&search.query), query_width));
            cursor = layout.position();
            let available = height
                .saturating_sub(layout.rows.len())
                .clamp(1, 7)
                .min(height.saturating_sub(1));
            let start = search.selected.saturating_sub(available.saturating_sub(1));
            for (position, &index) in search
                .matches
                .iter()
                .enumerate()
                .skip(start)
                .take(available)
            {
                layout.advance();
                let marker = if position == search.selected {
                    "> "
                } else {
                    "  "
                };
                layout.literal(&single_line(marker, columns));
                layout.literal(&history_preview(
                    &search.entries[index],
                    columns.saturating_sub(2),
                ));
            }
        }
        if let Some(Menu {
            state,
            selection_style,
            description_style,
        }) = &menu
        {
            // Keep a bounded inline window and ensure the chosen item stays visible.
            let mut available = height.saturating_sub(layout.rows.len()).clamp(1, 8);
            if let Some(query) = &state.query {
                let matches = state.matches.len();
                let message = if matches == 0 {
                    format!("No matches: {}", visible(query))
                } else {
                    format!("Filter ({matches}): {}", visible(query))
                };
                if matches == 0 || available > 1 {
                    layout.advance();
                    layout.literal(&single_line(&message, columns));
                    available = available.saturating_sub(1);
                }
            } else if state.matches.len() > available && available > 1 {
                layout.advance();
                layout.literal(&single_line("Ctrl-F filter", columns));
                available -= 1;
            }
            let start = state.selected.saturating_sub(available.saturating_sub(1));
            for (index, &choice_index) in
                state.matches.iter().enumerate().skip(start).take(available)
            {
                let choice = &state.completion.choices[choice_index];
                layout.advance();
                let label = format!(
                    "{}{}",
                    choice
                        .group
                        .as_ref()
                        .map(|group| format!("{}: ", visible(group)))
                        .unwrap_or_default(),
                    visible(&choice.display),
                );
                let description = choice
                    .description
                    .as_ref()
                    .map(|text| format!("  {}", visible(text)))
                    .unwrap_or_default();
                let style = if index == state.selected {
                    selection_style.unwrap_or("\x1b[7m")
                } else {
                    ""
                };
                let mut width = 0;
                'parts: for (text, style) in [
                    (&label, style),
                    (&description, description_style.unwrap_or(style)),
                ] {
                    layout.row().text.push_str(RESET);
                    layout.row().text.push_str(style);
                    for grapheme in text.graphemes(true) {
                        width += grapheme.width();
                        if width > columns {
                            break 'parts;
                        }
                        layout.grapheme(grapheme);
                    }
                }
                layout.row().text.push_str(RESET);
            }
        }
        let height = height.max(1);
        let start = if menu.is_some() || search.is_some() {
            layout.rows.len().saturating_sub(height).min(cursor.0)
        } else {
            cursor.0.saturating_add(1).saturating_sub(height)
        };
        let rows = layout
            .rows
            .into_iter()
            .skip(start)
            .take(height)
            .map(|row| row.text)
            .collect();
        Self {
            rows,
            cursor: (cursor.0 - start, cursor.1),
            suggestion: suggestion.is_some(),
            // Ghostty clears the prompt on resize even when its layout is unchanged.
            semantic_viewport: semantic.then_some(viewport),
        }
    }

    fn left_prompt(layout: &mut Layout, prompts: &[String], line: usize, semantic: bool) {
        let prompt = prompts
            .get(line)
            .or_else(|| if line == 0 { None } else { prompts.get(1) })
            .map(String::as_str)
            .unwrap_or("");
        let mut probe = Layout::new(usize::MAX);
        probe.styled(prompt);
        let start = layout.rows.len() - 1;
        if semantic {
            layout.row().text.push_str(if line == 0 {
                PRIMARY_PROMPT
            } else {
                SECONDARY_PROMPT
            });
        }
        if probe.row().width >= layout.width {
            if line == 0 && layout.width >= 3 {
                layout.literal("% ");
            } else if layout.width >= 2 {
                layout.literal(" ");
            }
        } else {
            layout.styled(prompt);
        }
        if semantic {
            for row in &mut layout.rows[start + 1..] {
                row.text.insert_str(0, SECONDARY_PROMPT);
            }
            layout.row().text.push_str(INPUT_START);
        }
        layout.row().text.push_str(RESET);
    }
}

fn single_line(text: &str, columns: usize) -> String {
    let mut width = 0;
    text.graphemes(true)
        .take_while(|grapheme| {
            width += grapheme.width();
            width <= columns
        })
        .collect()
}

fn history_preview(source: &str, columns: usize) -> String {
    let mut preview = String::new();
    let mut width = 0;
    for grapheme in source.graphemes(true) {
        let fragment = match grapheme {
            "\n" | "\r\n" => " ↵ ".into(),
            grapheme if grapheme.chars().any(char::is_control) => visible(grapheme).into(),
            grapheme => std::borrow::Cow::Borrowed(grapheme),
        };
        width += fragment.width();
        if width > columns {
            break;
        }
        preview.push_str(&fragment);
    }
    preview
}

#[derive(Default)]
pub(super) struct Display {
    current: Option<Frame>,
}

impl Display {
    pub(super) fn erase(&mut self, output: &mut impl Write) -> io::Result<()> {
        if let Some(frame) = self.current.take() {
            output.write_all(b"\r")?;
            move_up(output, frame.cursor.0)?;
            for index in 0..frame.rows.len() {
                if index != 0 {
                    output.write_all(b"\x1b[1B\r")?;
                }
                output.write_all(b"\x1b[2K")?;
            }
            move_up(output, frame.rows.len().saturating_sub(1))?;
            output.write_all(b"\r")?;
        }
        Ok(())
    }

    pub(super) fn draw(&mut self, output: &mut impl Write, frame: Frame) -> io::Result<()> {
        if self.current.as_ref() == Some(&frame) {
            return Ok(());
        }
        self.erase(output)?;
        for (index, row) in frame.rows.iter().enumerate() {
            if index != 0 {
                output.write_all(b"\r\n")?;
            }
            output.write_all(row.as_bytes())?;
        }
        output.write_all(b"\r")?;
        move_up(output, frame.rows.len().saturating_sub(frame.cursor.0 + 1))?;
        if frame.cursor.1 > 0 {
            write!(output, "\x1b[{}C", frame.cursor.1)?;
        }
        output.flush()?;
        self.current = Some(frame);
        Ok(())
    }

    pub(super) fn finish(&mut self, output: &mut impl Write) -> io::Result<()> {
        if let Some(frame) = self.current.take() {
            if frame.suggestion {
                output.write_all(b"\x1b[K")?;
            }
            let remaining = frame.rows.len().saturating_sub(frame.cursor.0 + 1);
            if remaining > 0 {
                write!(output, "\x1b[{remaining}B")?;
            }
        }
        output.write_all(b"\r\n")?;
        output.flush()
    }
}

fn move_up(output: &mut impl Write, rows: usize) -> io::Result<()> {
    if rows > 0 {
        write!(output, "\x1b[{rows}A")?;
    }
    Ok(())
}
