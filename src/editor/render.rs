use super::theme_browser::ThemeBrowser;
use super::{CompletionMenu, Highlight, Keymap, Search, State, ThemePreview};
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
    redraw_viewport: Option<(usize, usize)>,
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
        let prompt_for = |line: usize| {
            prompts
                .get(line)
                .or_else(|| if line == 0 { None } else { prompts.get(1) })
                .map(String::as_str)
                .unwrap_or("")
        };
        let mut logical_line = 0;
        Self::left_prompt(&mut layout, prompt_for(logical_line), true, semantic);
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
                    Self::left_prompt(&mut layout, prompt_for(logical_line), false, semantic);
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
            redraw_viewport: semantic.then_some(viewport),
        }
    }

    pub(super) fn theme_browser(
        browser: &ThemeBrowser<'_>,
        preview: Option<&ThemePreview>,
        viewport: (usize, usize),
    ) -> Self {
        let (columns, height) = viewport;
        let height = height.max(1);
        let state = State::new(Keymap::Emacs);
        let preview_height = height.saturating_sub(1 + usize::from(browser.query.is_some()));
        let primary = if let Some(preview) = preview
            && preview_height != 0
        {
            Self::build(
                &state,
                (
                    std::slice::from_ref(&preview.prompt.left),
                    &preview.prompt.right,
                    false,
                ),
                &[],
                None,
                None,
                None,
                (columns, preview_height),
            )
            .rows
        } else {
            Vec::new()
        };
        let room = height - primary.len();
        let show_heading = browser.query.is_some() || (height >= 3 && room > 1);
        let room = room - usize::from(show_heading);
        let continuation = preview
            .map(|preview| preview.continuation.as_str())
            .filter(|continuation| !continuation.is_empty() && room > 1);
        let list_height = browser
            .matches
            .len()
            .min(room - usize::from(continuation.is_some()))
            .min(8);
        let selected = browser.selected_row().unwrap_or_default();
        let first = selected
            .saturating_sub(list_height / 2)
            .min(browser.matches.len() - list_height);
        let mut rows = Vec::new();
        let cursor = if let Some(query) = &browser.query {
            let (heading, column) = theme_search_heading(query, browser.matches.len(), columns);
            rows.push(heading);
            (0, column)
        } else {
            if show_heading {
                rows.push(single_line(
                    "Themes  / Search  ↑/↓  Enter Apply  Esc Cancel",
                    columns,
                ));
            }
            (usize::from(show_heading) + selected - first, 0)
        };
        if browser.matches.is_empty() && room > 0 {
            rows.push(single_line("No matches", columns));
        }
        for (row, &index) in browser
            .matches
            .iter()
            .enumerate()
            .skip(first)
            .take(list_height)
        {
            let marker = if row == selected { "> " } else { "  " };
            let active = if index == browser.active {
                " (active)"
            } else {
                ""
            };
            let label = format!("{marker}{}{active}", visible(&browser.names[index]));
            rows.push(single_line(&label, columns));
        }
        rows.extend(primary);
        if let Some(continuation) = continuation {
            let mut layout = Layout::new(columns);
            Self::left_prompt(&mut layout, continuation, false, false);
            rows.push(layout.rows.pop().unwrap().text);
        }
        Self {
            rows,
            cursor,
            suggestion: false,
            redraw_viewport: Some(viewport),
        }
    }

    fn left_prompt(layout: &mut Layout, prompt: &str, primary: bool, semantic: bool) {
        let mut probe = Layout::new(usize::MAX);
        probe.styled(prompt);
        let start = layout.rows.len() - 1;
        if semantic {
            layout.row().text.push_str(if primary {
                PRIMARY_PROMPT
            } else {
                SECONDARY_PROMPT
            });
        }
        if probe.row().width >= layout.width {
            if primary && layout.width >= 3 {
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

fn theme_search_heading(query: &str, count: usize, columns: usize) -> (String, usize) {
    let prefix = single_line("/ ", columns);
    let count = if count == 1 {
        "  [1 match]".to_owned()
    } else {
        format!("  [{count} matches]")
    };
    let available = columns.saturating_sub(prefix.width());
    let count = if available > count.width() {
        &count
    } else {
        ""
    };
    let available = available - count.width();
    let query = visible(query);
    let mut start = query.len();
    let mut width = 0;
    for (index, grapheme) in query.grapheme_indices(true).rev() {
        let next = width + grapheme.width();
        if next > available {
            break;
        }
        start = index;
        width = next;
    }
    let cursor = (prefix.width() + width).min(columns.saturating_sub(1));
    (format!("{prefix}{}{count}", &query[start..]), cursor)
}

fn move_up(output: &mut impl Write, rows: usize) -> io::Result<()> {
    if rows > 0 {
        write!(output, "\x1b[{rows}A")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Prompt;

    #[test]
    fn theme_browser_keeps_selection_visible_and_shows_prompt_slots() {
        let names = (0..12)
            .map(|index| format!("theme-{index}"))
            .collect::<Vec<_>>();
        let preview = ThemePreview {
            prompt: Prompt {
                left: "\x1b[31mprimary\x1b[0m ".into(),
                right: "right".into(),
            },
            continuation: "continue ".into(),
        };
        let mut browser = ThemeBrowser::new(&names, 0);
        browser.select_row(11);
        let tiny = Frame::theme_browser(&browser, Some(&preview), (20, 1));
        assert_eq!(tiny.rows, ["> theme-11"]);
        assert_eq!(tiny.cursor, (0, 0));

        let frame = Frame::theme_browser(&browser, Some(&preview), (48, 10));
        assert_eq!(frame.rows[frame.cursor.0], "> theme-11");
        assert!(frame.rows.len() <= 10);
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.contains("\x1b[31mprimary") && row.ends_with("right\x1b[0m"))
        );
        assert!(frame.rows.last().unwrap().starts_with("continue "));
    }

    #[test]
    fn theme_browser_prioritizes_the_complete_primary_preview() {
        let names = ["first".into(), "second".into(), "third".into()];
        let preview = ThemePreview {
            prompt: Prompt {
                left: "first primary line\nsecond primary line ".into(),
                right: "right".into(),
            },
            continuation: "continue ".into(),
        };
        let mut browser = ThemeBrowser::new(&names, 0);
        browser.select_row(1);
        let frame = Frame::theme_browser(&browser, Some(&preview), (48, 7));
        assert_eq!(frame.rows.len(), 7);
        assert_eq!(frame.rows[frame.cursor.0], "> second");
        assert!(frame.rows[0].starts_with("Themes"));
        assert!(frame.rows[4].starts_with("first primary line"));
        assert!(frame.rows[5].starts_with("second primary line "));
        assert!(frame.rows[6].starts_with("continue "));

        let tight = Frame::theme_browser(&browser, Some(&preview), (48, 3));
        assert_eq!(tight.rows[tight.cursor.0], "> second");
        assert!(tight.rows[1].starts_with("first primary line"));
        assert!(tight.rows[2].starts_with("second primary line "));
    }

    #[test]
    fn theme_browser_uses_the_live_continuation_fallback() {
        let names = ["first".into()];
        let preview = ThemePreview {
            prompt: Prompt {
                left: "test> ".into(),
                right: String::new(),
            },
            continuation: "very long continuation ".into(),
        };
        let browser = ThemeBrowser::new(&names, 0);
        let frame = Frame::theme_browser(&browser, Some(&preview), (10, 5));
        assert_eq!(frame.rows.last().unwrap().as_bytes(), b" \x1b[0m");
    }
}
