use std::{collections::HashSet, ops::Range};

use super::super::syntax::{FormatParse, Group, GroupKind, Op, SliceKind, SourceSlice, TokenKind};
use super::Edit;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Block,
    Inline,
    InlineLambda,
    Opaque,
}

struct ActiveGroup<'a> {
    group: &'a Group,
    layout: Layout,
    in_case: bool,
}

#[derive(Clone, Copy)]
struct Item<'a> {
    slice: &'a SourceSlice,
    token: Option<&'a TokenKind>,
}

impl Item<'_> {
    fn newline(self) -> bool {
        self.token == Some(&TokenKind::Op(Op::Newline))
    }

    fn semicolon(self) -> bool {
        self.token == Some(&TokenKind::Op(Op::Semi))
    }

    fn ends_with_backslash(self, source: &[u8]) -> bool {
        self.slice.kind == SliceKind::Lexeme && source[self.slice.span.clone()].ends_with(b"\\")
    }

    fn comment_ends_with_cr(self, source: &[u8]) -> bool {
        self.slice.kind == SliceKind::Comment && source[self.slice.span.clone()].ends_with(b"\r")
    }

    fn infix(self) -> bool {
        matches!(
            self.token,
            Some(TokenKind::Pipe(..) | TokenKind::DataPipe | TokenKind::Op(Op::And | Op::Or))
        )
    }

    fn verbatim_boundary(self) -> bool {
        matches!(
            self.slice.kind,
            SliceKind::Continuation | SliceKind::HereBody | SliceKind::HereTerminator
        )
    }
}

pub(super) fn edits(source: &[u8], parsed: &FormatParse) -> Vec<Edit> {
    let mut tokens = parsed.tokens.iter().peekable();
    let items: Vec<_> = parsed
        .slices
        .iter()
        .filter(|slice| slice.kind != SliceKind::Whitespace)
        .map(|slice| {
            while tokens
                .peek()
                .is_some_and(|token| token.span.start < slice.span.start)
            {
                tokens.next();
            }
            let token = tokens
                .peek()
                .filter(|token| token.span == slice.span && slice.kind == SliceKind::Lexeme)
                .map(|token| &token.kind);
            Item { slice, token }
        })
        .collect();
    let newline = line_ending(source, parsed, &items);
    let mut here_headers = parsed.here_documents.iter().peekable();
    let word_gaps: HashSet<_> = parsed
        .simple_commands
        .iter()
        .flat_map(|parts| parts.windows(2))
        .filter_map(|pair| {
            let gap = pair[0].span.end..pair[1].span.start;
            (!gap.is_empty()).then_some(gap)
        })
        .collect();
    let statement_starts: HashSet<_> = parsed
        .statements
        .iter()
        .map(|stmt| stmt.span.start)
        .collect();
    let semicolons: HashSet<_> = parsed
        .statements
        .iter()
        .filter_map(|stmt| stmt.separator.as_ref())
        .filter(|range| source[(*range).clone()] == *b";")
        .map(|range| range.start)
        .collect();

    let mut groups = parsed.groups.iter().enumerate().peekable();
    let mut active: Vec<ActiveGroup<'_>> = Vec::new();
    let mut edits = Vec::new();
    let mut previous: Option<Item<'_>> = None;
    let mut end = 0;
    let mut newlines = 0;
    let mut after_open = None;
    let mut after_close = None;
    let mut statement_break = false;

    for (index, item) in items.iter().copied().enumerate() {
        let start = item.slice.span.start;
        while here_headers
            .peek()
            .is_some_and(|here| here.newline.end <= end)
        {
            here_headers.next();
        }
        let pending_here = here_headers
            .peek()
            .is_some_and(|here| here.redirect.start < start && end < here.newline.end);
        let context = active.last();
        if item.newline() {
            newlines += 1;
            continue;
        }
        if !pending_here
            && context.is_some_and(|group| group.layout == Layout::Block)
            && semicolons.contains(&start)
            && !items[index + 1..]
                .iter()
                .find(|next| !next.semicolon())
                .is_some_and(|next| next.slice.kind == SliceKind::Comment)
        {
            statement_break = true;
            continue;
        }

        let opaque = context.is_some_and(|group| group.layout == Layout::Opaque);
        let closing = active
            .last()
            .filter(|group| group.group.close.start == start)
            .map(|group| group.layout);
        if closing.is_some() {
            active.pop();
        }
        let opening = groups.next_if(|(_, group)| group.open.start == start);
        let case_label = active
            .last()
            .is_some_and(|group| group.group.kind == GroupKind::Switch)
            && statement_starts.contains(&start)
            && matches!(item.token, Some(TokenKind::Word(word, false)) if word == b"case");
        if case_label {
            active.last_mut().unwrap().in_case = false;
        }

        let range = end..start;
        let comment = item.slice.kind == SliceKind::Comment;
        let empty_block = after_open == Some(Layout::Block) && closing == Some(Layout::Block);
        let block_edge = after_open == Some(Layout::Block) || closing == Some(Layout::Block);
        let block_break = !pending_here && block_edge && (!comment || newlines != 0);
        let after_here = previous.is_some_and(|item| item.slice.kind == SliceKind::HereTerminator);
        let verbatim = (item.verbatim_boundary()
            && !matches!(item.slice.kind, SliceKind::Continuation))
            || previous.is_some_and(|item| item.slice.kind == SliceKind::Continuation);

        if !opaque && !verbatim {
            if (empty_block && !pending_here)
                || (after_open == Some(Layout::InlineLambda)
                    && closing == Some(Layout::InlineLambda))
            {
                replace(source, &mut edits, range, &[]);
            } else if newlines > 0
                || statement_break
                || block_break
                || after_here
                || previous.is_none()
            {
                let mut replacement = Vec::new();
                if let Some(left) = previous {
                    let breaks = if after_here {
                        usize::from(newlines > 0)
                    } else if block_edge {
                        1
                    } else {
                        newlines.clamp(1, 2)
                    };
                    if breaks > 0 {
                        // A bare backslash immediately before LF introduces a continuation.
                        if left.ends_with_backslash(source) {
                            replacement.push(b' ');
                        }
                        // Only the last CR before LF is consumed as part of the line ending.
                        let first_ending = if left.comment_ends_with_cr(source) {
                            b"\r\n"
                        } else {
                            newline
                        };
                        replacement.extend_from_slice(first_ending);
                        for _ in 1..breaks {
                            replacement.extend_from_slice(newline);
                        }
                    }
                }
                let indent: usize = active
                    .iter()
                    .filter(|group| group.layout == Layout::Block)
                    .map(|group| 1 + usize::from(group.in_case))
                    .sum();
                replacement.resize(replacement.len() + indent * 4, b' ');
                replace(source, &mut edits, range, &replacement);
            } else if !comment
                && item.slice.kind != SliceKind::Continuation
                && (word_gaps.contains(&range)
                    || item.infix()
                    || previous.is_some_and(Item::infix)
                    || after_open == Some(Layout::InlineLambda)
                    || closing == Some(Layout::InlineLambda)
                    || opening.is_some_and(|(_, group)| {
                        matches!(
                            group.kind,
                            GroupKind::Block | GroupKind::Function | GroupKind::Switch
                        )
                    })
                    || (after_close == Some(Layout::Block)
                        && matches!(item.token, Some(TokenKind::Word(word, false)) if word == b"else")))
            {
                replace(source, &mut edits, range, b" ");
            }
        }

        if case_label {
            active.last_mut().unwrap().in_case = true;
        }
        after_close = closing;

        after_open = opening.map(|(group_index, group)| {
            let layout = if opaque {
                Layout::Opaque
            } else {
                group_layout(
                    group,
                    &parsed.groups[group_index + 1..],
                    &items[index + 1..],
                    &semicolons,
                )
            };
            active.push(ActiveGroup {
                group,
                layout,
                in_case: false,
            });
            layout
        });
        newlines = 0;
        statement_break = false;
        end = item.slice.span.end;
        previous = Some(item);
    }

    let range = end..source.len();
    match previous {
        None => replace(source, &mut edits, range, &[]),
        Some(item) if item.slice.kind == SliceKind::Continuation => {}
        Some(item) if item.verbatim_boundary() => {
            replace(source, &mut edits, range, &[]);
        }
        Some(item) if item.ends_with_backslash(source) && newlines == 0 => {}
        Some(item) if item.ends_with_backslash(source) => {
            let mut replacement = vec![b' '];
            replacement.extend_from_slice(newline);
            replace(source, &mut edits, range, &replacement);
        }
        Some(item) => {
            let ending = if item.comment_ends_with_cr(source) {
                b"\r\n"
            } else {
                newline
            };
            replace(source, &mut edits, range, ending);
        }
    }
    edits
}

fn group_layout(
    group: &Group,
    following_groups: &[Group],
    remaining: &[Item<'_>],
    semicolons: &HashSet<usize>,
) -> Layout {
    match group.kind {
        GroupKind::Block | GroupKind::Function | GroupKind::Switch => Layout::Block,
        GroupKind::Lambda => {
            let nested_block = following_groups
                .iter()
                .take_while(|nested| nested.open.start < group.close.start)
                .any(|nested| {
                    matches!(
                        nested.kind,
                        GroupKind::Block | GroupKind::Function | GroupKind::Switch
                    )
                });
            let multiline = nested_block
                || remaining
                    .iter()
                    .take_while(|item| item.slice.span.start < group.close.start)
                    .any(|item| {
                        item.newline()
                            || item.slice.kind == SliceKind::Comment
                            || semicolons.contains(&item.slice.span.start)
                    });
            if multiline {
                Layout::Block
            } else {
                Layout::InlineLambda
            }
        }
        GroupKind::Condition | GroupKind::ForHeader => Layout::Inline,
        kind if opaque_group(kind) => Layout::Opaque,
        _ => unreachable!(),
    }
}

fn opaque_group(kind: GroupKind) -> bool {
    matches!(
        kind,
        GroupKind::Result
            | GroupKind::Substitution
            | GroupKind::ProcessSubstitution
            | GroupKind::Unpack
            | GroupKind::WordList
            | GroupKind::Collection
            | GroupKind::Subscript
            | GroupKind::PathSubscript
    )
}

fn line_ending(source: &[u8], parsed: &FormatParse, items: &[Item<'_>]) -> &'static [u8] {
    let mut groups = parsed
        .groups
        .iter()
        .filter(|group| opaque_group(group.kind))
        .peekable();
    let mut opaque_end = 0;
    let mut saw_crlf = false;
    let mut saw_lf = false;
    for item in items.iter().copied().filter(|item| item.newline()) {
        while let Some(group) = groups.next_if(|group| group.open.end <= item.slice.span.start) {
            opaque_end = opaque_end.max(group.close.start);
        }
        if item.slice.span.start < opaque_end {
            continue;
        }
        if source[..item.slice.span.start].ends_with(b"\r") {
            saw_crlf = true;
        } else {
            saw_lf = true;
        }
    }
    if saw_crlf && !saw_lf { b"\r\n" } else { b"\n" }
}

fn replace(source: &[u8], edits: &mut Vec<Edit>, range: Range<usize>, replacement: &[u8]) {
    if source[range.clone()] != *replacement {
        edits.push(Edit {
            range,
            replacement: replacement.to_vec(),
        });
    }
}
