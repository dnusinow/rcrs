use super::theme_browser::ThemeBrowser;
use super::{
    CompletionMenu, Highlight, Keymap, Prompt, PromptLayout, PromptNode, Search, State,
    ThemePreview,
};
use std::borrow::Cow;
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) const RESET: &str = "\x1b[0m";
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

type StyledRow = Vec<(String, Option<String>)>;

pub(super) struct Menu<'a> {
    pub state: &'a CompletionMenu,
    pub custom_rows: Option<&'a [StyledRow]>,
    pub selection_style: Option<&'a str>,
    pub description_style: Option<&'a str>,
}

pub(super) struct Prompts<'a> {
    pub left: &'a [String],
    pub right: &'a str,
    pub layout: Option<&'a PromptLayout>,
    pub semantic: bool,
}

enum PrimaryLine<'a> {
    Static(&'a str),
    Nodes(&'a [PromptNode]),
}

impl PrimaryLine<'_> {
    fn render(&self, program: &PromptLayout, fill: usize) -> Cow<'_, str> {
        match self {
            Self::Static(text) => Cow::Borrowed(text),
            Self::Nodes(nodes) => Cow::Owned(program.render_nodes(nodes, fill)),
        }
    }

    fn has_fill(&self) -> bool {
        matches!(self, Self::Nodes(nodes) if nodes.iter().any(|node| matches!(node, PromptNode::Fill { .. })))
    }
}

/// Render a prompt's primary and right slots for a preview at the given width.
pub fn render_prompt(prompt: &Prompt, columns: usize) -> Vec<String> {
    Frame::build(
        &State::new(Keymap::Emacs),
        Prompts {
            left: std::slice::from_ref(&prompt.left),
            right: &prompt.right,
            layout: prompt.layout.as_ref(),
            semantic: false,
        },
        &[],
        None,
        None,
        None,
        (columns, usize::MAX),
    )
    .rows
    .into_iter()
    .map(|row| {
        let plain = row.replace(RESET, "");
        if plain.contains('\x1b') { row } else { plain }
    })
    .collect()
}

impl Frame {
    pub(super) fn add_hints(&mut self, hints: Vec<String>, (columns, height): (usize, usize)) {
        self.rows.extend(
            hints
                .into_iter()
                .take(height.saturating_sub(self.rows.len()))
                .map(|hint| single_line(&visible(&hint), columns)),
        );
    }

    pub(super) fn browser_rows(
        rows: Vec<String>,
        cursor: (usize, usize),
        viewport: (usize, usize),
    ) -> Self {
        let rows: Vec<_> = rows
            .into_iter()
            .take(viewport.1.max(1))
            .map(|row| single_line(&visible(&row), viewport.0))
            .collect();
        Self {
            cursor: (
                cursor.0.min(rows.len().saturating_sub(1)),
                cursor.1.min(viewport.0.saturating_sub(1)),
            ),
            rows,
            suggestion: false,
            redraw_viewport: Some(viewport),
        }
    }

    pub(super) fn preferences_rows(
        mut rows: Vec<String>,
        cursor: (usize, usize),
        preview: Option<&ThemePreview>,
        samples: &[String],
        viewport: (usize, usize),
    ) -> Self {
        if preview.is_none() && samples.is_empty() {
            return Self::browser_rows(rows, cursor, viewport);
        }
        let footer = rows.pop();
        let reserve = samples.len() + if preview.is_some() { 2 } else { 0 };
        let mut frame = Self::browser_rows(
            rows,
            cursor,
            (viewport.0, viewport.1.saturating_sub(reserve.max(1))),
        );
        if let Some(preview) = preview {
            let available = viewport
                .1
                .saturating_sub(frame.rows.len() + samples.len() + 1);
            if available > 0 {
                let mut prompt = render_prompt(&preview.prompt, viewport.0);
                prompt.truncate(available);
                frame.rows.extend(prompt);
            }
            if frame.rows.len() + samples.len() + 1 < viewport.1 && !preview.continuation.is_empty()
            {
                let mut layout = Layout::new(viewport.0);
                Self::left_prompt(&mut layout, &preview.continuation, false, false, false);
                frame.rows.push(layout.rows.pop().unwrap().text);
            }
        }
        for sample in samples {
            if frame.rows.len() + 1 >= viewport.1 {
                break;
            }
            let mut layout = Layout::new(viewport.0);
            layout.styled(sample);
            let mut row = layout.rows.remove(0).text;
            if row.contains('\x1b') {
                row.push_str(RESET);
            }
            frame.rows.push(row);
        }
        if let Some(footer) = footer {
            frame.add_hints(vec![footer], viewport);
        }
        frame.redraw_viewport = Some(viewport);
        frame
    }

    pub(super) fn style_browser_row(&mut self, index: usize, style: &str) {
        if let Some(row) = self.rows.get_mut(index) {
            *row = format!("{style}{row}{RESET}");
        }
    }

    pub(super) fn build(
        state: &State,
        Prompts {
            left: prompts,
            right,
            layout: program,
            semantic,
        }: Prompts<'_>,
        highlights: &[Highlight],
        search: Option<&Search>,
        menu: Option<Menu<'_>>,
        suggestion: Option<&str>,
        viewport: (usize, usize),
    ) -> Self {
        let (columns, height) = viewport;
        let mut layout = Layout::new(columns);
        let prompt_for = |line: usize| {
            if line != 0
                && let Some(continuation) = program.and_then(|p| p.continuation.as_deref())
            {
                return continuation;
            }
            prompts
                .get(line)
                .or_else(|| if line == 0 { None } else { prompts.get(1) })
                .map(String::as_str)
                .unwrap_or("")
        };
        let mut logical_line = 0;
        let right = Self::primary_prompt(
            &mut layout,
            prompt_for(logical_line),
            right,
            program,
            semantic,
            search.is_none() && menu.is_none(),
        );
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
                    Self::left_prompt(
                        &mut layout,
                        prompt_for(logical_line),
                        false,
                        semantic,
                        false,
                    );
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
            && let Some(right) = right
        {
            Self::put_right(layout.row(), &right, columns, semantic);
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
        if let Some(rows) = menu.as_ref().and_then(|menu| menu.custom_rows) {
            let available = height.saturating_sub(layout.rows.len()).clamp(1, 8);
            for row in rows.iter().take(available) {
                layout.advance();
                let mut width = 0;
                let mut styled = false;
                'spans: for (text, style) in row {
                    if styled {
                        layout.row().text.push_str(RESET);
                    }
                    styled = style.is_some();
                    if let Some(style) = style {
                        layout.row().text.push_str(style);
                    }
                    for grapheme in text.graphemes(true) {
                        width += grapheme.width();
                        if width > columns {
                            break 'spans;
                        }
                        layout.grapheme(grapheme);
                    }
                }
                if styled {
                    layout.row().text.push_str(RESET);
                }
            }
        } else if let Some(Menu {
            state,
            custom_rows: _,
            selection_style,
            description_style,
        }) = &menu
        {
            // Keep a bounded inline window and ensure the chosen item stays visible.
            let mut available = height.saturating_sub(layout.rows.len()).clamp(1, 8);
            if let Some(query) = &state.query {
                let matches = state.matches.len();
                let message = if state
                    .picker
                    .as_ref()
                    .is_some_and(|picker| picker.kind == super::PickerKind::KillRing)
                {
                    if state.completion.choices.is_empty() {
                        "Kill ring is empty".to_owned()
                    } else {
                        format!("Kill ring ({matches}): {}", visible(query))
                    }
                } else if state
                    .picker
                    .as_ref()
                    .is_some_and(|picker| picker.kind == super::PickerKind::EditorActions)
                {
                    format!("Editor command ({matches}): {}", visible(query))
                } else if state
                    .picker
                    .as_ref()
                    .is_some_and(|picker| picker.kind == super::PickerKind::Preferences)
                {
                    format!("Find preference ({matches}): {}", visible(query))
                } else if state.picker.as_ref().is_some_and(|picker| {
                    matches!(picker.kind, super::PickerKind::PreferenceValue(_))
                }) {
                    format!("Choose value ({matches}): {}", visible(query))
                } else if state.picker.as_ref().is_some_and(|picker| picker.loading) {
                    format!("Searching: {}", visible(query))
                } else if matches == 0 {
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
                    "{}{}{}",
                    if state
                        .picker
                        .as_ref()
                        .is_some_and(|picker| picker.marked.contains(&choice.value))
                    {
                        "[x] "
                    } else {
                        ""
                    },
                    choice
                        .group
                        .as_ref()
                        .map(|group| format!("{}: ", visible(group)))
                        .unwrap_or_default(),
                    visible(&choice.display),
                );
                let description = state
                    .annotation(choice_index)
                    .or(choice.description.as_deref())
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
                Prompts {
                    left: std::slice::from_ref(&preview.prompt.left),
                    right: &preview.prompt.right,
                    layout: preview.prompt.layout.as_ref(),
                    semantic: false,
                },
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
            Self::left_prompt(&mut layout, continuation, false, false, false);
            rows.push(layout.rows.pop().unwrap().text);
        }
        Self {
            rows,
            cursor,
            suggestion: false,
            redraw_viewport: Some(viewport),
        }
    }

    fn primary_prompt(
        layout: &mut Layout,
        left: &str,
        right: &str,
        program: Option<&PromptLayout>,
        semantic: bool,
        show_right: bool,
    ) -> Option<Row> {
        let columns = layout.width;
        let mut right = if show_right {
            let mut probe = Layout::new(columns);
            if let Some(program) = program
                && let Some(nodes) = &program.right
            {
                probe.styled(&program.render_nodes(nodes, 0));
            } else {
                probe.styled(right);
            }
            if probe.rows.len() == 1 && probe.row().width > 0 {
                probe.rows.pop()
            } else {
                None
            }
        } else {
            None
        };

        let Some(program) = program else {
            Self::left_prompt(layout, left, true, semantic, false);
            return right;
        };
        let lines: Vec<_> = if let Some(nodes) = &program.primary {
            nodes
                .split(|node| matches!(node, PromptNode::LineBreak))
                .map(PrimaryLine::Nodes)
                .collect()
        } else {
            left.split('\n').map(PrimaryLine::Static).collect()
        };
        let last = lines.len() - 1;
        let right_line = program.right_line.unwrap_or(last + 1);
        for (index, line) in lines.iter().enumerate() {
            let text = line.render(program, 0);
            let first = index == 0;
            if index == last {
                Self::left_prompt(layout, &text, first, semantic, program.primary.is_some());
                break;
            }
            let right = if index + 1 == right_line {
                right.take()
            } else {
                None
            };
            let start = layout.rows.len() - 1;
            if semantic {
                layout.row().text.push_str(if first {
                    PRIMARY_PROMPT
                } else {
                    SECONDARY_PROMPT
                });
            }
            if line.has_fill() {
                let limit = right
                    .as_ref()
                    .and_then(|row| Self::right_column(row, columns, prompt_width(&text)))
                    .map_or(columns, |column| column - 1);
                // A visible fill can introduce a separator on either side. Measure
                // with one fill glyph before budgeting the rest of the cells.
                let fixed = prompt_width(&line.render(program, 1)).saturating_sub(1);
                let fill = limit.saturating_sub(fixed);
                layout.styled(&if fill > 0 {
                    line.render(program, fill)
                } else {
                    text
                });
            } else {
                layout.styled(&text);
            }
            if semantic {
                for row in &mut layout.rows[start + 1..] {
                    row.text.insert_str(0, SECONDARY_PROMPT);
                }
            }
            layout.row().text.push_str(RESET);
            if layout.rows.len() == start + 1
                && let Some(right) = right
            {
                Self::put_right(layout.row(), &right, columns, semantic);
            }
            layout.advance();
        }
        if right_line == last + 1 { right } else { None }
    }

    fn right_column(right: &Row, columns: usize, left_width: usize) -> Option<usize> {
        let start = columns.saturating_sub(right.width + 1);
        (start > left_width).then_some(start)
    }

    fn put_right(left: &mut Row, right: &Row, columns: usize, semantic: bool) {
        if let Some(start) = Self::right_column(right, columns, left.width) {
            if semantic {
                left.text.push_str(RIGHT_PROMPT);
            }
            left.text.push_str(&" ".repeat(start - left.width));
            left.text.push_str(&right.text);
            left.text.push_str(RESET);
        }
    }

    fn left_prompt(layout: &mut Layout, prompt: &str, primary: bool, semantic: bool, wrap: bool) {
        let start = layout.rows.len() - 1;
        if semantic {
            layout.row().text.push_str(if primary {
                PRIMARY_PROMPT
            } else {
                SECONDARY_PROMPT
            });
        }
        if !wrap && prompt_width(prompt) >= layout.width {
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

fn prompt_width(text: &str) -> usize {
    let mut probe = Layout::new(usize::MAX);
    probe.styled(text);
    probe.row().width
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

pub(super) fn theme_search_heading(query: &str, count: usize, columns: usize) -> (String, usize) {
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
    use crate::editor::{Prompt, PromptLayout, PromptNode, render_prompt, render_prompt_nodes};
    use crate::themes::{ColorCapability, Style, StyledRun};

    fn prompt_text(text: &str) -> PromptNode {
        PromptNode::Text(StyledRun {
            text: text.into(),
            style: Style::default(),
        })
    }

    #[test]
    fn an_early_right_prompt_reserves_room_before_allocating_fill() {
        let prompt = Prompt {
            layout: Some(PromptLayout {
                primary: Some(vec![
                    prompt_text("界"),
                    PromptNode::Fill {
                        glyph: "-".into(),
                        style: Style::default(),
                    },
                    PromptNode::LineBreak,
                    prompt_text("$ "),
                ]),
                right: Some(vec![prompt_text("T")]),
                continuation: None,
                right_line: Some(1),
                color: ColorCapability::Plain,
                no_color: true,
                powerline: false,
            }),
            ..Prompt::default()
        };
        let rows = render_prompt(&prompt, 12);
        assert_eq!(rows[0].replace(RESET, ""), "界------- T");
        assert_eq!(rows[1].replace(RESET, ""), "$ ");

        let rows = render_prompt(&prompt, 4);
        assert_eq!(rows[0].replace(RESET, ""), "界--");
    }

    #[test]
    fn a_wrapped_early_prompt_line_has_no_right_prompt() {
        let prompt = Prompt {
            layout: Some(PromptLayout {
                primary: Some(vec![
                    prompt_text("wide界界"),
                    PromptNode::LineBreak,
                    prompt_text("$ "),
                ]),
                right: Some(vec![prompt_text("T")]),
                continuation: None,
                right_line: Some(1),
                color: ColorCapability::Plain,
                no_color: true,
                powerline: false,
            }),
            ..Prompt::default()
        };
        let rows = render_prompt(&prompt, 6);
        assert_eq!(
            rows.iter()
                .map(|row| row.replace(RESET, ""))
                .collect::<Vec<_>>(),
            ["wide界", "界", "$ "]
        );
    }

    #[test]
    fn a_long_programmable_prompt_keeps_its_final_line_content() {
        let prompt = Prompt {
            layout: Some(PromptLayout {
                primary: Some(vec![prompt_text("abc界def ")]),
                right: Some(vec![prompt_text("R")]),
                continuation: None,
                right_line: None,
                color: ColorCapability::Plain,
                no_color: true,
                powerline: false,
            }),
            ..Prompt::default()
        };
        assert_eq!(render_prompt(&prompt, 6), ["abc界d", "ef  R"]);
    }

    #[test]
    fn visible_fill_accounts_for_extra_separator_cells() {
        let separator = PromptNode::Separator {
            glyph: "".into(),
            fallback: ">".into(),
        };
        let prompt = Prompt {
            layout: Some(PromptLayout {
                primary: Some(vec![
                    prompt_text("A"),
                    separator.clone(),
                    PromptNode::Fill {
                        glyph: "-".into(),
                        style: Style::default(),
                    },
                    separator,
                    prompt_text("B"),
                    PromptNode::LineBreak,
                    prompt_text("$ "),
                ]),
                right: Some(vec![prompt_text("T")]),
                continuation: None,
                right_line: Some(1),
                color: ColorCapability::Plain,
                no_color: true,
                powerline: false,
            }),
            ..Prompt::default()
        };
        let rows = render_prompt(&prompt, 12);
        assert_eq!(rows[0].replace(RESET, ""), "A>----->B T");
        assert_eq!(rows[1].replace(RESET, ""), "$ ");
    }

    #[test]
    fn powerline_separators_use_only_visible_adjacent_backgrounds() {
        let style = |name: &str| Style::from_options(&[("bg", name.as_ref())]).unwrap();
        let text = |text: &str, bg: &str| {
            PromptNode::Text(StyledRun {
                text: text.into(),
                style: style(bg),
            })
        };
        let separator = || PromptNode::Separator {
            glyph: "".into(),
            fallback: ">".into(),
        };
        let nodes = [
            separator(),
            text("A", "red"),
            separator(),
            text("", "yellow"),
            separator(),
            text("B", "blue"),
            separator(),
        ];
        assert_eq!(
            render_prompt_nodes(&nodes, ColorCapability::Ansi16, false, true),
            "\x1b[41mA\x1b[0m\x1b[31;44m\x1b[0m\x1b[44mB\x1b[0m\x1b[34;49m\x1b[0m"
        );
        assert_eq!(
            render_prompt_nodes(&nodes, ColorCapability::Ansi16, true, true),
            "A>B>"
        );
    }

    #[test]
    fn theme_browser_keeps_selection_visible_and_shows_prompt_slots() {
        let names = (0..12)
            .map(|index| format!("theme-{index}"))
            .collect::<Vec<_>>();
        let preview = ThemePreview {
            prompt: Prompt {
                left: "\x1b[31mprimary\x1b[0m ".into(),
                right: "right".into(),
                layout: None,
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
                layout: None,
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
                layout: None,
            },
            continuation: "very long continuation ".into(),
        };
        let browser = ThemeBrowser::new(&names, 0);
        let frame = Frame::theme_browser(&browser, Some(&preview), (10, 5));
        assert_eq!(frame.rows.last().unwrap().as_bytes(), b" \x1b[0m");
    }
}
