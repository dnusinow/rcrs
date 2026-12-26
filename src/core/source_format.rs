//! Format source without evaluating it, retaining edits in original byte offsets.

mod verify;

use std::ops::Range;

use super::syntax::{PartKind, SliceKind, parse_for_format};
use super::{Dialect, Error};

#[derive(Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub replacement: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Formatted {
    pub bytes: Vec<u8>,
    pub edits: Vec<Edit>,
}

impl Formatted {
    /// Map a valid original byte boundary to the formatted source.
    /// An insertion at the boundary maps to the end of the inserted text.
    pub fn map_offset(&self, original: usize) -> usize {
        let mut old_end = 0;
        let mut new_end = 0;
        for edit in &self.edits {
            if original < edit.range.start {
                break;
            }
            let start = new_end + (edit.range.start - old_end);
            if original < edit.range.end {
                return start + (original - edit.range.start).min(edit.replacement.len());
            }
            old_end = edit.range.end;
            new_end = start + edit.replacement.len();
        }
        new_end + (original - old_end)
    }
}

pub fn format_source(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<Formatted, Error> {
    let parsed = parse_for_format(source, dialect, structured_data)?;
    let mut edits = Vec::new();
    for parts in &parsed.simple_commands {
        for pair in parts.windows(2) {
            let [left, right] = pair else { unreachable!() };
            if left.kind != PartKind::Word || right.kind != PartKind::Word {
                continue;
            }
            let range = left.span.end..right.span.start;
            if range.is_empty() || source[range.clone()] == *b" " {
                continue;
            }
            let index = parsed
                .slices
                .partition_point(|slice| slice.span.end <= range.start);
            let layout_gap = parsed
                .slices
                .get(index)
                .is_some_and(|slice| slice.kind == SliceKind::Whitespace && slice.span == range);
            if layout_gap
                && source[range.clone()]
                    .iter()
                    .all(|byte| matches!(byte, b' ' | b'\t'))
            {
                edits.push(Edit {
                    range,
                    replacement: vec![b' '],
                });
            }
        }
    }
    edits.sort_unstable_by_key(|edit| edit.range.start);
    let mut bytes = Vec::with_capacity(source.len());
    let mut end = 0;
    for edit in &edits {
        bytes.extend_from_slice(&source[end..edit.range.start]);
        bytes.extend_from_slice(&edit.replacement);
        end = edit.range.end;
    }
    bytes.extend_from_slice(&source[end..]);

    if !edits.is_empty() {
        verify::candidate(source, &parsed, &bytes, dialect, structured_data)?;
    }
    Ok(Formatted { bytes, edits })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_at_insertion_tracks_following_byte_or_eof() {
        let formatted = Formatted {
            bytes: b"a  b\n".to_vec(),
            edits: vec![
                Edit {
                    range: 1..1,
                    replacement: b"  ".to_vec(),
                },
                Edit {
                    range: 2..2,
                    replacement: b"\n".to_vec(),
                },
            ],
        };
        assert_eq!(formatted.map_offset(0), 0);
        assert_eq!(formatted.map_offset(1), 3);
        assert_eq!(formatted.map_offset(2), 5);
    }
}
