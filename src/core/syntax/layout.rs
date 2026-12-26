use super::{
    Command, Dialect, ProfileScanner, SourceMode, SyntaxError, Token, parse_source,
    validate_profile_blocks,
};
use std::ops::Range;

// These annotations are consumed by the source formatter, independently of
// the ordinary parser and stored-function printer.
#[allow(dead_code)]
pub(crate) struct FormatParse {
    pub tree: Command,
    pub tokens: Vec<Token>,
    pub slices: Vec<SourceSlice>,
    pub groups: Vec<Group>,
    pub stages: Vec<Stage>,
    pub statements: Vec<Statement>,
    pub control_bodies: Vec<Range<usize>>,
    pub simple_commands: Vec<Vec<SimplePart>>,
    pub redirects: Vec<Range<usize>>,
    pub here_documents: Vec<HereDocument>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SliceKind {
    Lexeme,
    Whitespace,
    Comment,
    Continuation,
    Profile,
    HereBody,
    HereTerminator,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SourceSlice {
    pub span: Range<usize>,
    pub kind: SliceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupKind {
    Block,
    Function,
    Switch,
    Condition,
    ForHeader,
    Result,
    Lambda,
    Substitution,
    ProcessSubstitution,
    Unpack,
    WordList,
    Collection,
    Subscript,
    PathSubscript,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub kind: GroupKind,
    pub open: Range<usize>,
    pub close: Range<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stage {
    pub left: Range<usize>,
    pub operator: Range<usize>,
    pub right: Range<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Statement {
    pub span: Range<usize>,
    pub separator: Option<Range<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PartKind {
    Word,
    Redirect,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SimplePart {
    pub kind: PartKind,
    pub span: Range<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HereDocument {
    pub redirect: Range<usize>,
    pub delimiter: Range<usize>,
    pub newline: Range<usize>,
    pub body: Range<usize>,
    pub terminator: Range<usize>,
}

#[derive(Default)]
pub(super) struct Capture {
    pub trivia: Vec<SourceSlice>,
    pub groups: Vec<Group>,
    pub stages: Vec<Stage>,
    pub statements: Vec<Statement>,
    pub control_bodies: Vec<Range<usize>>,
    pub simple_commands: Vec<Vec<SimplePart>>,
    pub redirects: Vec<Range<usize>>,
    pub here_documents: Vec<HereDocument>,
}

pub(super) struct Checkpoint {
    groups: usize,
    stages: usize,
    statements: usize,
    control_bodies: usize,
    simple_commands: usize,
    redirects: usize,
}

impl Capture {
    pub fn attach_stage_redirects(&mut self, start: usize, first_word: usize) {
        let Some(parts) = self.simple_commands.iter_mut().rev().find(|parts| {
            parts
                .iter()
                .find(|part| part.kind == PartKind::Word)
                .is_some_and(|part| part.span.start == first_word)
        }) else {
            return;
        };
        let previous_start = parts[0].span.start;
        let mut end = previous_start;
        let mut leading = Vec::new();
        // A redirect operand can contain redirects of its own. The enclosing
        // redirect was recorded after those nested spans, so walk backwards
        // and skip spans inside each redirect already selected.
        for span in self
            .redirects
            .iter()
            .rev()
            .take_while(|span| span.end > start)
        {
            if span.start >= start && span.end <= end {
                end = span.start;
                leading.push(SimplePart {
                    kind: PartKind::Redirect,
                    span: span.clone(),
                });
            }
        }
        parts.splice(..0, leading.into_iter().rev());
        for stage in self
            .stages
            .iter_mut()
            .rev()
            .take_while(|stage| stage.operator.start >= start)
        {
            if stage.left.start == previous_start {
                stage.left.start = start;
            }
        }
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            groups: self.groups.len(),
            stages: self.stages.len(),
            statements: self.statements.len(),
            control_bodies: self.control_bodies.len(),
            simple_commands: self.simple_commands.len(),
            redirects: self.redirects.len(),
        }
    }

    pub fn rewind(&mut self, checkpoint: Checkpoint) {
        self.groups.truncate(checkpoint.groups);
        self.stages.truncate(checkpoint.stages);
        self.statements.truncate(checkpoint.statements);
        self.control_bodies.truncate(checkpoint.control_bodies);
        self.simple_commands.truncate(checkpoint.simple_commands);
        self.redirects.truncate(checkpoint.redirects);
    }
}

#[allow(dead_code)]
pub(crate) fn parse_for_format(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
    profile_scanner: Option<ProfileScanner<'_>>,
) -> Result<FormatParse, SyntaxError> {
    let parsed = parse_source(
        source,
        dialect,
        structured_data,
        SourceMode::Format,
        profile_scanner,
    );
    if let Some(error) = parsed.lex_errors.into_iter().next() {
        return Err(error);
    }
    let tree = parsed.tree?;
    validate_profile_blocks(&tree, &parsed.profile_blocks)?;
    let mut capture = parsed.capture.expect("format mode captures layout");
    let profile = parsed
        .profile_blocks
        .into_iter()
        .next()
        .map(|(span, _)| span);
    let mut marked = capture.trivia;
    marked.extend(
        parsed
            .tokens
            .iter()
            .filter(|token| {
                !profile
                    .as_ref()
                    .is_some_and(|span| span.contains(&token.span.start))
            })
            .map(|token| SourceSlice {
                span: token.span.clone(),
                kind: SliceKind::Lexeme,
            }),
    );
    if let Some(span) = profile {
        marked.retain(|slice| !span.contains(&slice.span.start));
        marked.push(SourceSlice {
            span,
            kind: SliceKind::Profile,
        });
    }
    for here in &capture.here_documents {
        if !here.body.is_empty() {
            marked.push(SourceSlice {
                span: here.body.clone(),
                kind: SliceKind::HereBody,
            });
        }
        marked.push(SourceSlice {
            span: here.terminator.clone(),
            kind: SliceKind::HereTerminator,
        });
    }
    marked.sort_unstable_by_key(|slice| slice.span.start);
    let mut slices = Vec::with_capacity(marked.len());
    let mut end = 0;
    for slice in marked {
        debug_assert!(end <= slice.span.start);
        if end < slice.span.start {
            slices.push(SourceSlice {
                span: end..slice.span.start,
                kind: SliceKind::Whitespace,
            });
        }
        end = slice.span.end;
        slices.push(slice);
    }
    if end < source.len() {
        slices.push(SourceSlice {
            span: end..source.len(),
            kind: SliceKind::Whitespace,
        });
    }
    capture
        .groups
        .sort_unstable_by_key(|group| group.open.start);
    capture
        .stages
        .sort_unstable_by_key(|stage| stage.operator.start);
    capture
        .simple_commands
        .sort_unstable_by_key(|parts| parts[0].span.start);
    capture.redirects.sort_unstable_by_key(|span| span.start);
    capture
        .statements
        .sort_unstable_by_key(|statement| statement.span.start);
    capture
        .control_bodies
        .sort_unstable_by_key(|span| span.start);
    Ok(FormatParse {
        tree,
        tokens: parsed.tokens,
        slices,
        groups: capture.groups,
        stages: capture.stages,
        statements: capture.statements,
        control_bodies: capture.control_bodies,
        simple_commands: capture.simple_commands,
        redirects: capture.redirects,
        here_documents: capture.here_documents,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_simple_braced_profile(bytes: &[u8]) -> Result<usize, String> {
        if !bytes.starts_with(b"{{") {
            return Err("expected profile dictionary".into());
        }
        bytes
            .windows(2)
            .position(|pair| pair == b"}}")
            .map(|index| index + 2)
            .ok_or_else(|| "unterminated profile dictionary".into())
    }

    #[test]
    fn partitions_lexemes_trivia_and_queued_here_documents() {
        let source = b"echo '#quoted' <<'ONE' \\\n <<TWO # real\r\nfirst # body\nONE\nsecond\nTWO\necho done\n";
        let parsed = parse_for_format(source, Dialect::Plan9Port, true, None).unwrap();
        let mut end = 0;
        for slice in &parsed.slices {
            assert_eq!(slice.span.start, end);
            end = slice.span.end;
        }
        assert_eq!(end, source.len());
        let marked = |kind| {
            parsed
                .slices
                .iter()
                .filter(move |slice| slice.kind == kind)
                .map(|slice| &source[slice.span.clone()])
                .collect::<Vec<_>>()
        };
        assert_eq!(marked(SliceKind::Comment), [b"# real".as_slice()]);
        assert_eq!(marked(SliceKind::Continuation), [b"\\\n".as_slice()]);
        let here = &parsed.here_documents;
        assert_eq!(here.len(), 2);
        assert_eq!(&source[here[0].body.clone()], b"first # body\n");
        assert_eq!(&source[here[0].terminator.clone()], b"ONE\n");
        assert_eq!(&source[here[1].body.clone()], b"second\n");
        assert_eq!(&source[here[1].terminator.clone()], b"TWO\n");
        assert_eq!(&source[here[0].redirect.clone()], b"<<");
        assert_eq!(&source[here[0].newline.clone()], b"\r\n");
    }

    #[test]
    fn discards_annotations_for_reparsed_namespace_arguments() {
        let source = b"namespace lam{ echo >file hello } trailing";
        let parsed = parse_for_format(source, Dialect::Plan9Port, true, None).unwrap();
        assert_eq!(parsed.groups.len(), 1);
        assert_eq!(parsed.groups[0].kind, GroupKind::Lambda);
        assert_eq!(parsed.redirects.len(), 1);
        assert_eq!(parsed.statements.len(), 2);
    }

    #[test]
    fn records_leading_and_interleaved_redirects_on_both_data_stages() {
        let source = b"<in cat >out extra |> <filter grep >log word";
        let parsed = parse_for_format(source, Dialect::Plan9Port, true, None).unwrap();
        assert_eq!(
            &source[parsed.stages[0].left.clone()],
            b"<in cat >out extra"
        );
        assert_eq!(
            &source[parsed.stages[0].right.clone()],
            b"<filter grep >log word"
        );
        let parts = |stage: usize| {
            parsed.simple_commands[stage]
                .iter()
                .map(|part| (part.kind, &source[part.span.clone()]))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parts(0),
            [
                (PartKind::Redirect, b"<in".as_slice()),
                (PartKind::Word, b"cat"),
                (PartKind::Redirect, b">out"),
                (PartKind::Word, b"extra"),
            ]
        );
        assert_eq!(
            parts(1),
            [
                (PartKind::Redirect, b"<filter".as_slice()),
                (PartKind::Word, b"grep"),
                (PartKind::Redirect, b">log"),
                (PartKind::Word, b"word"),
            ]
        );
    }

    #[test]
    fn keeps_the_complete_passive_profile_statement() {
        let source = b"# heading\nconfig  preferences {{version: 2}}\necho   done\n";
        let parsed = parse_for_format(
            source,
            Dialect::Plan9Port,
            true,
            Some(&scan_simple_braced_profile),
        )
        .unwrap();
        let profile = parsed
            .slices
            .iter()
            .find(|slice| slice.kind == SliceKind::Profile)
            .unwrap();
        assert_eq!(
            &source[profile.span.clone()],
            b"config  preferences {{version: 2}}"
        );
    }

    #[test]
    fn records_only_the_accepted_group_and_subscript_classifications() {
        let source = b"{{echo a,b:c}}; echo $cfg(server, ports)(1 2) >out extra |> cat\n";
        let parsed = parse_for_format(source, Dialect::Plan9Port, true, None).unwrap();
        let groups = &parsed.groups;
        assert_eq!(
            groups.iter().filter(|g| g.kind == GroupKind::Block).count(),
            2
        );
        assert_eq!(
            groups
                .iter()
                .filter(|g| g.kind == GroupKind::Collection)
                .count(),
            0
        );
        assert_eq!(
            groups
                .iter()
                .filter(|g| g.kind == GroupKind::PathSubscript)
                .count(),
            1
        );
        assert_eq!(
            groups
                .iter()
                .filter(|g| g.kind == GroupKind::Subscript)
                .count(),
            1
        );
        assert_eq!(parsed.stages.len(), 1);
        let stage = &parsed.stages[0];
        assert_eq!(&source[stage.operator.clone()], b"|>");
        assert_eq!(&source[stage.right.clone()], b"cat");
        let parts = &parsed.simple_commands[1];
        assert_eq!(
            parts
                .iter()
                .map(|part| &source[part.span.clone()])
                .collect::<Vec<_>>(),
            [
                b"echo".as_slice(),
                b"$cfg(server, ports)(1 2)",
                b">out",
                b"extra"
            ]
        );
    }
}
