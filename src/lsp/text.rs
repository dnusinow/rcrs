use rcrs::core::source_format::Edit;
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(super) struct Position {
    pub line: usize,
    pub character: usize,
}

#[derive(Serialize)]
pub(super) struct TextRange {
    start: Position,
    end: Position,
}

#[derive(Serialize)]
pub(super) struct TextEdit {
    range: TextRange,
    #[serde(rename = "newText")]
    new_text: String,
}

pub(super) struct Lines(Vec<usize>);

impl Lines {
    pub fn new(text: &str) -> Self {
        Self(
            std::iter::once(0)
                .chain(text.match_indices('\n').map(|(index, _)| index + 1))
                .collect(),
        )
    }

    pub fn offset(&self, text: &str, position: Position) -> Option<usize> {
        let start = *self.0.get(position.line)?;
        let end = self
            .0
            .get(position.line + 1)
            .copied()
            .map_or(text.len(), |next| next - 1);
        let line = text
            .get(start..end)?
            .strip_suffix('\r')
            .unwrap_or(&text[start..end]);
        let mut remaining = position.character;
        for (byte, ch) in line.char_indices() {
            if remaining == 0 {
                return Some(start + byte);
            }
            remaining = remaining.checked_sub(ch.len_utf16())?;
        }
        // LSP positions beyond the line length map to the end of the line.
        Some(start + line.len())
    }

    fn position(&self, text: &str, byte: usize, round_up: bool) -> Position {
        let mut byte = byte.min(text.len());
        while !text.is_char_boundary(byte) {
            if round_up {
                byte += 1;
            } else {
                byte -= 1;
            }
        }
        let line = self.0.partition_point(|&start| start <= byte) - 1;
        let prefix = &text[self.0[line]..byte];
        let character = prefix
            .strip_suffix('\r')
            .unwrap_or(prefix)
            .encode_utf16()
            .count();
        Position { line, character }
    }

    pub fn range(&self, text: &str, range: Range<usize>) -> TextRange {
        TextRange {
            start: self.position(text, range.start, false),
            end: self.position(text, range.end, true),
        }
    }

    pub fn format_edits(
        &self,
        text: &str,
        edits: Vec<Edit>,
    ) -> Result<Vec<TextEdit>, std::string::FromUtf8Error> {
        let mut edits = edits.into_iter().peekable();
        let mut result = Vec::new();
        while let Some(edit) = edits.next() {
            // An LSP position cannot address a boundary between CR and LF.
            let start = edit.range.start - usize::from(splits_crlf(text, edit.range.start));
            let mut end = edit.range.end;
            let mut replacement = text.as_bytes()[start..edit.range.start].to_vec();
            replacement.extend(edit.replacement);
            while let Some(next) = edits.next_if(|next| {
                let expanded_end = end + usize::from(splits_crlf(text, end));
                let expanded_start =
                    next.range.start - usize::from(splits_crlf(text, next.range.start));
                expanded_start <= expanded_end
            }) {
                replacement.extend_from_slice(&text.as_bytes()[end..next.range.start]);
                replacement.extend(next.replacement);
                end = next.range.end;
            }
            let expanded_end = end + usize::from(splits_crlf(text, end));
            replacement.extend_from_slice(&text.as_bytes()[end..expanded_end]);
            result.push(TextEdit {
                range: self.range(text, start..expanded_end),
                new_text: String::from_utf8(replacement)?,
            });
        }
        Ok(result)
    }
}

fn splits_crlf(text: &str, byte: usize) -> bool {
    byte > 0 && text.as_bytes().get(byte - 1..byte + 1) == Some(b"\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn coalesces_edits_on_either_side_of_a_crlf_boundary() {
        let source = "😀\r\ntext\r\n";
        let lines = Lines::new(source);
        let edits = vec![
            Edit {
                range: 4..5,
                replacement: Vec::new(),
            },
            Edit {
                range: 5..6,
                replacement: b"\n\n".to_vec(),
            },
            Edit {
                range: 11..12,
                replacement: b"\n\n".to_vec(),
            },
        ];
        let edits = lines.format_edits(source, edits).unwrap();
        assert_eq!(
            json!(edits),
            json!([
                {"range":{"start":{"line":0,"character":2},"end":{"line":1,"character":0}},"newText":"\n\n"},
                {"range":{"start":{"line":1,"character":4},"end":{"line":2,"character":0}},"newText":"\r\n\n"},
            ])
        );
    }
}
