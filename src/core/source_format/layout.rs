use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use unicode_width::UnicodeWidthStr;

use super::super::syntax::{FormatParse, Group, GroupKind, Op, SliceKind, SourceSlice, TokenKind};
use super::Edit;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Block,
    Inline,
    InlineLambda,
    InlineCollection,
    VerticalCollection,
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

    fn punctuation(self, op: Op) -> bool {
        self.token == Some(&TokenKind::Op(op))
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
    let targets = wrap_targets(parsed, &items, source);
    let mut vertical: HashSet<_> = targets
        .iter()
        .filter(|target| target.vertical)
        .map(WrapTarget::key)
        .collect();
    loop {
        let wrapping = Wrapping::new(&targets, &vertical);
        let edits = render(source, parsed, &items, &wrapping);
        if targets
            .iter()
            .all(|target| vertical.contains(&target.key()))
        {
            return edits;
        }
        let measured = Measurement::new(source, &edits);
        let mut rerender_through = 0;
        let mut changed = false;
        for target in &targets {
            if target.range.start < rerender_through || vertical.contains(&target.key()) {
                continue;
            }
            if measured.overflows(&target.range) {
                vertical.insert(target.key());
                changed = true;
                // Give descendants the new starting column before deciding their layout.
                rerender_through = target.range.end;
            }
        }
        if !changed {
            return edits;
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum WrapKind {
    Pipeline,
    Collection,
    Lambda,
}

struct WrapTarget {
    kind: WrapKind,
    range: Range<usize>,
    operators: Vec<usize>,
    continuation_start: usize,
    vertical: bool,
}

impl WrapTarget {
    fn key(&self) -> (usize, WrapKind) {
        (self.range.start, self.kind)
    }
}

fn wrap_targets(parsed: &FormatParse, items: &[Item<'_>], source: &[u8]) -> Vec<WrapTarget> {
    let mut groups = parsed.groups.iter().enumerate().peekable();
    let mut active: Vec<(usize, &Group)> = Vec::new();
    let mut chains: HashMap<Option<usize>, Vec<WrapTarget>> = HashMap::new();

    for stage in &parsed.stages {
        let operator = stage.operator.start;
        while let Some(group) = groups.next_if(|(_, group)| group.open.start < operator) {
            active.retain(|(_, outer)| outer.close.start > group.1.open.start);
            active.push(group);
        }
        active.retain(|(_, group)| group.close.start > operator);
        if active.iter().any(|(_, group)| opaque_group(group.kind)) {
            continue;
        }
        let chains = chains
            .entry(active.last().map(|(index, _)| *index))
            .or_default();
        let vertical = source[stage.operator.end..stage.right.start].contains(&b'\n');
        if let Some(chain) = chains
            .last_mut()
            .filter(|chain| chain.range.end > stage.left.start)
        {
            chain.range.start = chain.range.start.min(stage.left.start);
            chain.range.end = chain.range.end.max(stage.right.end);
            chain.operators.push(operator);
            chain.vertical |= vertical;
        } else {
            chains.push(WrapTarget {
                kind: WrapKind::Pipeline,
                range: stage.left.start..stage.right.end,
                operators: vec![operator],
                continuation_start: stage.operator.end,
                vertical,
            });
        }
    }

    let mut targets: Vec<_> = chains.into_values().flatten().collect();
    let mut opaque_end = 0;
    for (index, group) in parsed.groups.iter().enumerate() {
        if group.open.start < opaque_end {
            continue;
        }
        if opaque_group(group.kind) {
            opaque_end = group.close.end;
            continue;
        }
        let kind = match group.kind {
            GroupKind::Collection => WrapKind::Collection,
            GroupKind::Lambda => WrapKind::Lambda,
            _ => continue,
        };
        let first = items.partition_point(|item| item.slice.span.start < group.open.end);
        if items[first].slice.span.start >= group.close.start {
            continue;
        }
        let mut nested = parsed.groups[index + 1..].iter().peekable();
        let mut nested_end = 0;
        let vertical = items[first..]
            .iter()
            .take_while(|item| item.slice.span.start < group.close.start)
            .any(|item| {
                let start = item.slice.span.start;
                while let Some(group) = nested.next_if(|group| group.open.start <= start) {
                    nested_end = nested_end.max(group.close.end);
                }
                start >= nested_end && item.newline()
            });
        targets.push(WrapTarget {
            kind,
            range: group.open.start..group.close.end,
            operators: Vec::new(),
            continuation_start: 0,
            vertical,
        });
    }
    targets.sort_by_key(|target| (target.range.start, std::cmp::Reverse(target.range.end)));
    targets
}

struct Wrapping {
    after_pipe: HashSet<usize>,
    continuations: Vec<Range<usize>>,
    collections: HashSet<usize>,
    lambdas: HashSet<usize>,
    breaks: Vec<usize>,
}

impl Wrapping {
    fn new(targets: &[WrapTarget], vertical: &HashSet<(usize, WrapKind)>) -> Self {
        let mut wrapping = Self {
            after_pipe: HashSet::new(),
            continuations: Vec::new(),
            collections: HashSet::new(),
            lambdas: HashSet::new(),
            breaks: Vec::new(),
        };
        for target in targets
            .iter()
            .filter(|target| vertical.contains(&target.key()))
        {
            let start = target.range.start;
            match target.kind {
                WrapKind::Pipeline => {
                    wrapping.after_pipe.extend(&target.operators);
                    wrapping
                        .continuations
                        .push(target.continuation_start..target.range.end);
                    wrapping.breaks.extend(&target.operators);
                }
                WrapKind::Collection => {
                    wrapping.collections.insert(start);
                    wrapping.breaks.push(start);
                }
                WrapKind::Lambda => {
                    wrapping.lambdas.insert(start);
                    wrapping.breaks.push(start);
                }
            }
        }
        wrapping
            .continuations
            .sort_unstable_by_key(|range| range.start);
        wrapping.breaks.sort_unstable();
        wrapping
    }
}

struct Measurement {
    output: Vec<u8>,
    offsets: Vec<(usize, usize)>,
}

impl Measurement {
    fn new(source: &[u8], edits: &[Edit]) -> Self {
        let mut output = Vec::with_capacity(source.len());
        let mut offsets = Vec::with_capacity(edits.len());
        let mut end = 0;
        for edit in edits {
            output.extend_from_slice(&source[end..edit.range.start]);
            output.extend_from_slice(&edit.replacement);
            end = edit.range.end;
            offsets.push((end, output.len()));
        }
        output.extend_from_slice(&source[end..]);
        Self { output, offsets }
    }

    fn offset(&self, original: usize, include_insertion: bool) -> usize {
        let index = self
            .offsets
            .partition_point(|&(end, _)| end < original || (end == original && include_insertion));
        let (before, after) = index.checked_sub(1).map_or((0, 0), |i| self.offsets[i]);
        after + original - before
    }

    fn overflows(&self, range: &Range<usize>) -> bool {
        let start = self.offset(range.start, true);
        let end = self.offset(range.end, false);
        let line_start = self.output[..start]
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |index| index + 1);
        self.output[line_start..end]
            .split(|&byte| byte == b'\n')
            .any(|line| {
                line.strip_suffix(b"\r")
                    .unwrap_or(line)
                    .utf8_chunks()
                    .map(|chunk| chunk.valid().width() + chunk.invalid().len())
                    .sum::<usize>()
                    > 100
            })
    }
}

fn render(
    source: &[u8],
    parsed: &FormatParse,
    items: &[Item<'_>],
    wrapping: &Wrapping,
) -> Vec<Edit> {
    let newline = line_ending(source, parsed, items);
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

    let background_separators: HashSet<_> = parsed
        .statements
        .iter()
        .filter_map(|stmt| stmt.separator.as_ref())
        .filter(|range| source[(*range).clone()] == *b"&")
        .map(|range| range.start)
        .collect();
    let background_breaks: HashSet<_> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| background_separators.contains(&item.slice.span.start))
        .filter_map(|(index, _)| items[index + 1..].iter().find(|next| !next.semicolon()))
        .map(|next| next.slice.span.start)
        .filter(|start| statement_starts.contains(start))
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
    let mut continuations = wrapping.continuations.iter().peekable();
    let mut pipeline_ends = Vec::new();
    let mut body_spans = parsed.control_bodies.iter().peekable();
    let mut body_ends = Vec::new();

    for (index, item) in items.iter().copied().enumerate() {
        let start = item.slice.span.start;
        pipeline_ends.retain(|&finish| finish > start);
        while let Some(range) = continuations.next_if(|range| range.start <= start) {
            if start < range.end {
                pipeline_ends.push(range.end);
            }
        }
        body_ends.retain(|&finish| finish > start);
        while let Some(range) = body_spans.next_if(|range| range.start <= start) {
            if start < range.end {
                body_ends.push(range.end);
            }
        }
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

        let collection = context.filter(|group| {
            matches!(
                group.layout,
                Layout::InlineCollection | Layout::VerticalCollection
            )
        });
        let collection_open = collection.is_some_and(|group| group.group.open.end == end);
        let collection_close = collection.is_some_and(|group| group.group.close.start == start);
        let comma = item.punctuation(Op::Comma) && collection.is_some();
        let colon = item.punctuation(Op::Colon) && collection.is_some();
        let after_comma =
            collection.is_some() && previous.is_some_and(|item| item.punctuation(Op::Comma));
        let after_colon =
            collection.is_some() && previous.is_some_and(|item| item.punctuation(Op::Colon));
        let vertical_collection =
            collection.is_some_and(|group| group.layout == Layout::VerticalCollection);
        let opaque = context.is_some_and(|group| group.layout == Layout::Opaque);
        let background_break = context.is_some_and(|group| group.layout == Layout::Block)
            && background_breaks.contains(&start);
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
        let collection_break =
            vertical_collection && (collection_open || collection_close || after_comma);
        let pipe_break =
            previous.is_some_and(|item| wrapping.after_pipe.contains(&item.slice.span.start));
        let continuation = item.slice.kind == SliceKind::Continuation;
        let wrap_break =
            !pending_here && !comment && !continuation && (pipe_break || collection_break);
        let join_punctuation = newlines != 0
            && !wrap_break
            && !pending_here
            && !comment
            && !continuation
            && previous.is_some_and(|left| left.slice.kind != SliceKind::Comment)
            && (comma || colon || (after_colon && !collection_close));
        let block_break =
            !pending_here && ((block_edge && (!comment || newlines != 0)) || background_break);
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
            } else if join_punctuation {
                let separator: &[u8] = if comma || colon { b"" } else { b" " };
                replace(source, &mut edits, range, separator);
            } else if newlines > 0
                || wrap_break
                || statement_break
                || block_break
                || after_here
                || previous.is_none()
            {
                let mut replacement = Vec::new();
                if let Some(left) = previous {
                    let breaks = if after_here {
                        usize::from(newlines > 0)
                    } else if block_edge || wrap_break {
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
                        } else if let Some(here) = here_headers.peek().filter(|here| {
                            pending_here
                                && range.start <= here.newline.start
                                && here.newline.end <= range.end
                        }) {
                            &source[here.newline.clone()]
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
                    .filter(|group| {
                        matches!(group.layout, Layout::Block | Layout::VerticalCollection)
                    })
                    .map(|group| 1 + usize::from(group.in_case))
                    .sum();
                replacement.resize(
                    replacement.len() + (indent + pipeline_ends.len() + body_ends.len()) * 4,
                    b' ',
                );
                replace(source, &mut edits, range, &replacement);
            } else if !comment && (comma || colon || collection_open || collection_close) {
                replace(source, &mut edits, range, &[]);
            } else if !comment
                && item.slice.kind != SliceKind::Continuation
                && (after_comma
                    || after_colon
                    || word_gaps.contains(&range)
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
                    &background_breaks,
                    wrapping,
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
    background_breaks: &HashSet<usize>,
    wrapping: &Wrapping,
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
            let first_break = wrapping
                .breaks
                .partition_point(|&start| start <= group.open.start);
            let nested_wrap = wrapping
                .breaks
                .get(first_break)
                .is_some_and(|&start| start < group.close.start);
            let multiline = nested_block
                || nested_wrap
                || wrapping.lambdas.contains(&group.open.start)
                || remaining
                    .iter()
                    .take_while(|item| item.slice.span.start < group.close.start)
                    .any(|item| {
                        item.newline()
                            || item.slice.kind == SliceKind::Comment
                            || semicolons.contains(&item.slice.span.start)
                            || background_breaks.contains(&item.slice.span.start)
                    });
            if multiline {
                Layout::Block
            } else {
                Layout::InlineLambda
            }
        }
        GroupKind::Condition | GroupKind::ForHeader => Layout::Inline,
        GroupKind::Collection if wrapping.collections.contains(&group.open.start) => {
            Layout::VerticalCollection
        }
        GroupKind::Collection => Layout::InlineCollection,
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
