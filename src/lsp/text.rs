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
}
