use super::bindings::{self, BindingMap, Bindings, ChordState, Dispatch};
use super::input;
use super::menu::{CompletionMenu, ResolvedMenu};
use super::picker::PickerKind;
use super::render;
use super::state::{History, Search, State};
use super::{
    CategorizedCompletion, Completion, CompletionHooks, EditingHooks, EditorAction, MenuHooks,
    Mode, Outcome, PromptHooks, Validation,
};
use std::io::{self, Write};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn submit(
    state: &mut State,
    display: &mut render::Display,
    output: &mut impl Write,
    hooks: &mut (impl EditingHooks + PromptHooks),
) -> io::Result<Option<Outcome>> {
    // Let the lexer see the newline supplied by Enter when a backslash may
    // escape it. A blank line following an escaped newline also needs its
    // own newline to terminate the command.
    let source = state.source();
    let terminated =
        (source.ends_with('\\') || source.ends_with("\\\n")).then(|| format!("{source}\n"));
    Ok(match hooks.check(terminated.as_deref().unwrap_or(source)) {
        validation @ (Validation::Incomplete | Validation::Pending(_)) => {
            if let Validation::Pending(reason) = validation {
                state.pending_syntax = Some(reason);
            }
            state.cursor = state.text.len();
            state.insert("\n");
            None
        }
        Validation::Complete => {
            display.finish(output)?;
            Some(Outcome::Submitted(
                terminated.unwrap_or_else(|| std::mem::take(&mut state.text)),
            ))
        }
        Validation::Error(message) => {
            display.finish(output)?;
            let style = hooks.style("diagnostic").unwrap_or_default();
            writeln!(output, "{style}{}\x1b[0m\r", render::visible(&message))?;
            Some(Outcome::Rejected)
        }
    })
}

pub(super) fn probe_key(
    terminal: &input::Terminal,
    output: &mut impl Write,
    bindings: &Bindings,
    map: BindingMap,
    timeout: Duration,
    completion_filter: bool,
) -> io::Result<Option<String>> {
    use bindings::BindingMatch;
    use input::Event;

    writeln!(output, "Describe key ({})  Ctrl-G cancels\r", map.name())?;
    output.flush()?;
    let mut chord = ChordState::default();
    let mut keys = Vec::new();
    let mut dispatch_map = map;
    loop {
        let event = terminal.read_event_until(chord.deadline())?;
        let now = Instant::now();
        let ordinary = match event {
            Event::Ctrl(b'g') | Event::End => return Ok(None),
            Event::Paste(_) => return Ok(Some("paste: insert pasted text".into())),
            Event::Tick if chord.expire(bindings, now).is_some() => true,
            Event::Tick => continue,
            Event::Escape if !keys.is_empty() && chord.deadline().is_none() => return Ok(None),
            event => {
                if map == BindingMap::Completion
                    && keys.is_empty()
                    && bindings.lookup(map, std::slice::from_ref(&event)) == BindingMatch::Unbound
                {
                    match event {
                        Event::Text(_) if completion_filter => {
                            let canonical = bindings::key_sequence(&[event]);
                            return Ok(Some(format!(
                                "{canonical}: filter completions (completion, preset)"
                            )));
                        }
                        Event::Tab
                        | Event::Down
                        | Event::BackTab
                        | Event::Up
                        | Event::Enter
                        | Event::Escape
                        | Event::Ctrl(b'f' | b'z')
                        | Event::Interrupt => {}
                        Event::Backspace if completion_filter => {}
                        _ => dispatch_map = bindings.base_map(),
                    }
                }
                keys.push(event.clone());
                let timed = chord.deadline().is_some();
                let dispatches = chord.feed(bindings, dispatch_map, event, now, timeout);
                if dispatches.is_empty() {
                    continue;
                }
                if timed && matches!(dispatches.last(), Some(Dispatch::Retry(_))) {
                    true
                } else if keys.len() == 1
                    && !bindings.continuations(dispatch_map, &keys).is_empty()
                    && matches!(dispatches.as_slice(), [Dispatch::Key(_)])
                {
                    // Vi's preset motion prefix is handled by the editor's
                    // fallback event path.
                    continue;
                } else {
                    false
                }
            }
        };
        if ordinary {
            keys.truncate(1);
        }
        let canonical = bindings::key_sequence(&keys);
        let result = if map != dispatch_map {
            bindings.show_fallback(&keys, !ordinary)
        } else if ordinary {
            bindings.show_ordinary(dispatch_map, &keys[0])
        } else {
            bindings.show(map, &keys)
        };
        let Ok(crate::data::Value::Dict(fields)) = result else {
            return Ok(Some(format!("{canonical}: unbound in {}", map.name())));
        };
        let get = |field: &str| {
            fields
                .iter()
                .find(|(key, _)| key == field)
                .map(|(_, value)| value)
        };
        let get_string = |field| match get(field) {
            Some(crate::data::Value::String(value)) => value.as_str(),
            _ => "",
        };
        let command = match get("command") {
            Some(crate::data::Value::Vector(words)) => words
                .iter()
                .map(|word| match word {
                    crate::data::Value::String(word)
                        if !word.is_empty()
                            && word.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || b"-_/.?".contains(&byte)
                            }) =>
                    {
                        word.clone()
                    }
                    crate::data::Value::String(word) => format!("'{}'", word.replace('\'', "''")),
                    other => format!("{other:?}"),
                })
                .collect::<Vec<_>>()
                .join(" "),
            _ => get_string("kind").into(),
        };
        let from = get_string("map");
        let source = get_string("source");
        let fallback = get_string("fallback_for");
        return Ok(Some(if fallback.is_empty() {
            format!("{canonical}: {command} ({from}, {source})")
        } else {
            format!("{canonical}: {command} ({fallback} fallback to {from}, {source})")
        }));
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ActionEffect {
    None,
    BrowseEditorActions,
    Submit,
    ReplayNext,
    EditBuffer,
    InspectThroughCursor,
    HistoryFzf,
    HelpAtCursor,
    BrowseHelp,
    Preferences,
    DescribeKey,
    PrefixHints,
    Interrupted,
    Eof,
    Stash,
    NavigateDirectory(bool),
}

pub(super) fn apply_editor_action(
    action: EditorAction,
    state: &mut State,
    history: &mut History,
    search: &mut Option<Search>,
    menu: &mut Option<CompletionMenu>,
    delete_pending: &mut bool,
    hooks: &mut (impl EditingHooks + CompletionHooks + MenuHooks),
) -> ActionEffect {
    use EditorAction::*;
    if !matches!(
        action,
        YankPop | BrowseKillRing | BrowseEditorActions | DescribeKey | PrefixHints | Preferences
    ) {
        state.yank_cycle = None;
    }
    if !matches!(
        action,
        InsertLastWord | BrowseEditorActions | DescribeKey | PrefixHints | Preferences
    ) {
        history.last_word = None;
    }
    let completion_input = (menu.is_some() && action != Complete)
        .then(|| (state.text.clone(), state.cursor, state.mode));
    match action {
        Submit => return ActionEffect::Submit,
        ReplayNextHistory => return ActionEffect::ReplayNext,
        PushLine => return ActionEffect::Stash,
        PickFile | PickDirectory | PickProvider => {
            let kind = match action {
                PickFile => PickerKind::File,
                PickDirectory => PickerKind::Directory,
                _ => PickerKind::Provider(None),
            };
            if hooks.start_picker(&kind, state.source(), state.cursor(), "") {
                *search = None;
                *menu = Some(CompletionMenu::picker(kind));
            }
            return ActionEffect::None;
        }
        DirectoryBack | DirectoryForward if state.text.is_empty() => {
            return ActionEffect::NavigateDirectory(action == DirectoryBack);
        }
        DirectoryBack | DirectoryForward if state.mode == Mode::ViNormal => {}
        DirectoryBack => state.cursor = state.word_back(),
        HistoryFzf => return ActionEffect::HistoryFzf,
        EditBuffer => return ActionEffect::EditBuffer,
        InspectThroughCursor => return ActionEffect::InspectThroughCursor,
        HelpAtCursor => return ActionEffect::HelpAtCursor,
        BrowseHelp => return ActionEffect::BrowseHelp,
        Preferences => return ActionEffect::Preferences,
        DescribeKey => return ActionEffect::DescribeKey,
        PrefixHints => return ActionEffect::PrefixHints,
        InsertLastWord => history.insert_last_word(state, hooks),
        BackwardChar => state.left(),
        ForwardChar => state.right(),
        BackwardWord => state.cursor = state.word_back(),
        ForwardWord => state.cursor = state.word_forward(),
        BeginningOfLine => state.cursor = state.line_start(),
        EndOfLine => state.cursor = state.line_end(),
        BackwardDelete => {
            state.backspace();
        }
        ForwardDelete => state.delete(),
        KillLine => {
            let end = state.line_end();
            state.kill(
                state.cursor..if end == state.cursor {
                    state.next()
                } else {
                    end
                },
            );
        }
        BackwardKillLine => state.kill(state.line_start()..state.cursor),
        KillWord => state.kill(state.cursor..state.word_forward()),
        BackwardKillWord => state.kill(state.word_back()..state.cursor),
        Yank => state.yank(),
        YankPop => state.yank_pop(),
        BrowseKillRing => {
            hooks.cancel_completion();
            *search = None;
            *menu = Some(CompletionMenu::kill_ring(state));
        }
        BrowseEditorActions => return ActionEffect::BrowseEditorActions,
        SetMark => state.mark = state.mark.is_none().then_some(state.cursor),
        QuoteRegion => state.quote_region(),
        DeletePathComponent => {
            if let Some((range, replacement)) =
                hooks.path_component_edit(state.source(), state.cursor())
            {
                state.kill_and_replace(range, &replacement);
            }
        }
        InsertLiteralSpace => state.insert(" "),
        FormatDraft => state.format_draft(hooks),
        Undo => state.undo(),
        TransposeChars => state.transpose_chars(),
        TransposeArguments => {
            if let Some((left, right)) = hooks.argument_pair(state.source(), state.cursor()) {
                state.transpose(left, right);
            }
        }
        HistoryPrevious | HistoryNext => {
            if let Some(search) = search {
                search.navigate(action == HistoryNext);
            } else {
                history.move_to(state, action == HistoryPrevious, hooks);
            }
        }
        HistorySearch => {
            *menu = None;
            *search = Some(Search::new(hooks.history()));
        }
        HistoryAccept => history.accept_search(search, state),
        Complete => {
            *search = None;
            *menu = None;
            if let Some(completion) = hooks.complete_menu(state.source(), state.cursor()) {
                *menu = offer_menu_completion(state, completion, hooks);
            }
        }
        CompletionNext | CompletionPrevious => {
            if let Some(menu) = menu {
                menu.navigate(action == CompletionNext);
            }
        }
        CompletionAccept => {
            if let Some(active) = menu
                && !active.matching
                && let Some(index) = active.selected_id().and_then(|id| active.match_index(id))
            {
                state.apply_completion(&active.completion, index);
                *menu = None;
            }
        }
        CompletionFilter => {
            if let Some(menu) = menu {
                menu.query.get_or_insert_with(String::new);
            }
        }
        SearchBackwardDelete => {
            if let Some(search) = search
                && let Some((last, _)) = search.query.grapheme_indices(true).next_back()
            {
                search.query.truncate(last);
                search.update_matches();
            }
            if let Some(menu) = menu
                && let Some(query) = &mut menu.query
                && let Some((last, _)) = query.grapheme_indices(true).next_back()
            {
                query.truncate(last);
                menu.update_matches();
            }
        }
        AcceptSuggestion | AcceptSuggestionWord => {
            if state.cursor() == state.source().len()
                && let Some(suffix) = hooks.suggestion(state.source())
            {
                let text = if action == AcceptSuggestionWord {
                    suggestion_word(state.source(), suffix)
                } else {
                    suffix
                };
                state.insert(text);
            }
        }
        ForwardCharOrSuggestion | ForwardWordOrSuggestion | DirectoryForward => {
            let suffix = (state.mode != Mode::ViNormal
                && state.cursor() == state.source().len()
                && !state.source().trim().is_empty()
                && search.is_none()
                && menu.is_none())
            .then(|| hooks.suggestion(state.source()))
            .flatten();
            if action == ForwardCharOrSuggestion {
                if !accept_suggestion(state, &input::Event::Right, suffix) {
                    state.right();
                }
            } else if !accept_suggestion(state, &input::Event::Alt(b'f'), suffix) {
                state.cursor = state.word_forward();
            }
        }
        ViNormal => enter_vi_normal(state),
        ViInsert => state.mode = Mode::ViInsert,
        ViAppend => {
            state.right();
            state.mode = Mode::ViInsert;
        }
        ViInsertAtBeginning => {
            state.cursor = state.line_start();
            state.mode = Mode::ViInsert;
        }
        ViAppendAtEnd => {
            state.cursor = state.line_end();
            state.mode = Mode::ViInsert;
        }
        ViNextWord => state.cursor = state.vi_next_word(),
        ViDeletePrefix => *delete_pending = true,
        ViCancelMotion => *delete_pending = false,
        ViDeleteLine => state.kill(state.cursor..state.line_end()),
        ViDeleteEntireLine => state.kill(state.line_start()..state.line_end()),
        ViKillWord => state.kill(state.cursor..state.vi_next_word()),
        ViYankAfter => {
            state.right();
            state.yank();
        }
        Cancel => {
            if search.take().is_none() && menu.take().is_none() {
                return ActionEffect::Interrupted;
            }
        }
        EofOrDelete if state.text.is_empty() => return ActionEffect::Eof,
        EofOrDelete => state.delete(),
        BrowserNext
        | BrowserPrevious
        | BrowserFirst
        | BrowserLast
        | BrowserAccept
        | BrowserSearch
        | PreferencesActions
        | PreferencesAdd
        | PreferencesPreview
        | PreferencesNextPane
        | PreferencesPreviousPane
        | PreferencesToggle
        | PreferencesHelp
        | PreferencesClose
        | Ignore => {}
    }
    if let Some((text, cursor, mode)) = completion_input
        && (state.text != text || state.cursor != cursor || state.mode != mode)
    {
        *menu = None;
    }
    ActionEffect::None
}

pub(super) fn enter_vi_normal(state: &mut State) {
    if state.mode != Mode::ViNormal && state.cursor > state.line_start() {
        state.left();
    }
    state.mode = Mode::ViNormal;
}

pub(super) fn offer_menu_completion(
    state: &mut State,
    result: CategorizedCompletion,
    hooks: &impl MenuHooks,
) -> Option<CompletionMenu> {
    let frontend = hooks.menu_frontend(&result.context);
    let mut menu = offer_completion(state, result.completion, &frontend)?;
    menu.context = result.context;
    menu.frontend = Some(frontend);
    Some(menu)
}

pub(super) fn offer_completion(
    state: &mut State,
    completion: Completion,
    frontend: &ResolvedMenu,
) -> Option<CompletionMenu> {
    if frontend.definition.query && !completion.choices.is_empty() {
        let mut menu = CompletionMenu::new(completion);
        menu.query = Some(String::new());
        return Some(menu);
    }
    match completion.choices.len() {
        0 => {}
        1 => state.apply_completion(&completion, 0),
        _ => {
            if let Some(common) = completion.common {
                state.replace_completion(completion.replace, &common);
            } else {
                return Some(CompletionMenu::new(completion));
            }
        }
    }
    None
}

pub(super) fn accept_suggestion(
    state: &mut State,
    event: &input::Event,
    suffix: Option<&str>,
) -> bool {
    use input::Event;
    let Some(suffix) = suffix.filter(|suffix| !suffix.is_empty()) else {
        return false;
    };
    match event {
        Event::Right | Event::Ctrl(b'f') => state.insert(suffix),
        Event::Alt(b'f') => {
            state.insert(suggestion_word(&state.text, suffix));
        }
        _ => return false,
    }
    true
}

fn suggestion_word<'a>(prefix: &str, suffix: &'a str) -> &'a str {
    use crate::core::{
        Dialect,
        syntax::{Op, TokenKind, lex_with_data},
    };

    let mut source = String::with_capacity(prefix.len() + suffix.len());
    source.push_str(prefix);
    source.push_str(suffix);
    if let Ok(tokens) = lex_with_data(source.as_bytes(), Dialect::Plan9Port, true) {
        let word_part = |kind: &TokenKind| {
            matches!(
                kind,
                TokenKind::Word(..) | TokenKind::Op(Op::Concat | Op::Var | Op::Count | Op::Join)
            )
        };
        let mut tokens = tokens.iter().filter(|token| token.span.end > prefix.len());
        if let Some(first) = tokens.next() {
            let mut end = first.span.end;
            if word_part(&first.kind) {
                for token in tokens {
                    if token.span.start != end || !word_part(&token.kind) {
                        break;
                    }
                    end = token.span.end;
                }
            }
            return &suffix[..end - prefix.len()];
        }
    }
    // Imported or incomplete source can contain syntax the rc lexer cannot read.
    let text = suffix.trim_start_matches(char::is_whitespace);
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    &suffix[..suffix.len() - text.len() + end]
}

pub(super) fn insert_mode(state: &mut State, event: input::Event) {
    use input::Event;
    match event {
        Event::Text(text) => state.insert(&text),
        Event::Escape if state.mode == Mode::ViInsert => enter_vi_normal(state),
        Event::Left | Event::Ctrl(b'b') => state.left(),
        Event::Right | Event::Ctrl(b'f') => state.right(),
        Event::Home | Event::Ctrl(b'a') => state.cursor = state.line_start(),
        Event::LineEnd | Event::Ctrl(b'e') => state.cursor = state.line_end(),
        Event::Alt(b'b') => state.cursor = state.word_back(),
        Event::Alt(b'f') => state.cursor = state.word_forward(),
        Event::Backspace => {
            state.backspace();
        }
        Event::Delete | Event::Ctrl(b'd') => state.delete(),
        Event::Ctrl(b'k') => {
            let end = state.line_end();
            let end = if end == state.cursor {
                state.next()
            } else {
                end
            };
            state.kill(state.cursor..end);
        }
        Event::Ctrl(b'u') => state.kill(state.line_start()..state.cursor),
        Event::Ctrl(b'w') | Event::Alt(127) => state.kill(state.word_back()..state.cursor),
        Event::Alt(b'd') => state.kill(state.cursor..state.word_forward()),
        Event::Ctrl(b'y') => state.yank(),
        Event::Ctrl(b'_') => state.undo(),
        _ => {}
    }
}

pub(super) fn vi(state: &mut State, pending: &mut bool, event: input::Event) {
    use input::Event;
    match event {
        Event::Text(text) => {
            if std::mem::take(pending) {
                match text.as_str() {
                    "d" => state.kill(state.line_start()..state.line_end()),
                    "w" => state.kill(state.cursor..state.vi_next_word()),
                    "b" => state.kill(state.word_back()..state.cursor),
                    "$" => state.kill(state.cursor..state.line_end()),
                    _ => {}
                }
                return;
            }
            match text.as_str() {
                "i" => state.mode = Mode::ViInsert,
                "a" => {
                    state.right();
                    state.mode = Mode::ViInsert;
                }
                "I" => {
                    state.cursor = state.line_start();
                    state.mode = Mode::ViInsert;
                }
                "A" => {
                    state.cursor = state.line_end();
                    state.mode = Mode::ViInsert;
                }
                "h" => state.left(),
                "l" => state.right(),
                "0" => state.cursor = state.line_start(),
                "$" => state.cursor = state.line_end(),
                "b" => state.cursor = state.word_back(),
                "w" => state.cursor = state.vi_next_word(),
                "d" => *pending = true,
                "D" => state.kill(state.cursor..state.line_end()),
                "x" => state.delete(),
                "u" => state.undo(),
                "p" => {
                    state.right();
                    state.yank();
                }
                _ => {}
            }
        }
        Event::Escape => *pending = false,
        other => insert_mode(state, other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Choice, Keymap, Prompt};

    struct StubHooks {
        check_fn: Box<dyn FnMut(&str) -> Validation>,
        seen_checks: Vec<String>,
    }

    impl StubHooks {
        fn new(check_fn: impl FnMut(&str) -> Validation + 'static) -> Self {
            Self {
                check_fn: Box::new(check_fn),
                seen_checks: Vec::new(),
            }
        }
    }

    impl PromptHooks for StubHooks {
        fn prompt(&mut self, _continuation: bool, _mode: Mode) -> Prompt {
            Prompt::default()
        }
    }

    impl EditingHooks for StubHooks {
        fn check(&mut self, source: &str) -> Validation {
            self.seen_checks.push(source.to_owned());
            (self.check_fn)(source)
        }
    }

    impl MenuHooks for StubHooks {}
    impl CompletionHooks for StubHooks {}

    fn sample_menu() -> CompletionMenu {
        CompletionMenu::new(Completion {
            replace: 0..0,
            choices: vec![
                Choice {
                    value: "alpha".into(),
                    display: "alpha".into(),
                    description: None,
                    group: None,
                },
                Choice {
                    value: "beta".into(),
                    display: "beta".into(),
                    description: None,
                    group: None,
                },
            ],
            common: None,
        })
    }

    #[test]
    fn partial_suggestions_accept_a_whole_quoted_or_concatenated_word() {
        assert_eq!(suggestion_word("echo ", "'snow 雪' next"), "'snow 雪'");
        assert_eq!(suggestion_word("echo 'sn", "ow 雪' next"), "ow 雪'");
        assert_eq!(
            suggestion_word("echo a", "lpha^$suffix|cat"),
            "lpha^$suffix"
        );
    }

    #[test]
    fn apply_editor_action_cancel_closes_overlays_before_interrupting() {
        let mut state = State::new(Keymap::Emacs);
        let mut history = History::default();
        let mut search = Some(Search::new(vec!["echo hi".into()]));
        let mut menu = Some(sample_menu());
        let mut delete_pending = false;
        let mut hooks = StubHooks::new(|_| Validation::Complete);

        assert_eq!(
            apply_editor_action(
                EditorAction::Cancel,
                &mut state,
                &mut history,
                &mut search,
                &mut menu,
                &mut delete_pending,
                &mut hooks,
            ),
            ActionEffect::None
        );
        assert!(search.is_none());
        assert!(menu.is_some());

        assert_eq!(
            apply_editor_action(
                EditorAction::Cancel,
                &mut state,
                &mut history,
                &mut search,
                &mut menu,
                &mut delete_pending,
                &mut hooks,
            ),
            ActionEffect::None
        );
        assert!(menu.is_none());

        assert_eq!(
            apply_editor_action(
                EditorAction::Cancel,
                &mut state,
                &mut history,
                &mut search,
                &mut menu,
                &mut delete_pending,
                &mut hooks,
            ),
            ActionEffect::Interrupted
        );
    }

    #[test]
    fn submit_handles_trailing_backslash_pending_error_and_complete_validation() {
        let mut display = render::Display::default();

        // Complete input submits immediately.
        let mut state = State::new(Keymap::Emacs);
        state.insert("echo hi");
        let mut output = Vec::new();
        let mut hooks = StubHooks::new(|_| Validation::Complete);
        assert_eq!(
            submit(&mut state, &mut display, &mut output, &mut hooks).unwrap(),
            Some(Outcome::Submitted("echo hi".into()))
        );
        assert_eq!(hooks.seen_checks, vec!["echo hi"]);

        // Trailing backslash appends a newline for validation and sets pending_syntax.
        let mut state = State::new(Keymap::Emacs);
        state.insert("echo \\");
        let mut output = Vec::new();
        let mut hooks = StubHooks::new(|_| Validation::Pending("continued".into()));
        assert_eq!(
            submit(&mut state, &mut display, &mut output, &mut hooks).unwrap(),
            None
        );
        assert_eq!(hooks.seen_checks, vec!["echo \\\n"]);
        assert_eq!(state.source(), "echo \\\n");
        assert_eq!(state.pending_syntax.as_deref(), Some("continued"));

        // Validation error rejects the draft and writes the diagnostic.
        let mut state = State::new(Keymap::Emacs);
        state.insert("echo 'unterminated");
        let mut output = Vec::new();
        let mut hooks = StubHooks::new(|_| Validation::Error("bad syntax".into()));
        assert_eq!(
            submit(&mut state, &mut display, &mut output, &mut hooks).unwrap(),
            Some(Outcome::Rejected)
        );
        assert!(String::from_utf8_lossy(&output).contains("bad syntax"));
    }

    #[test]
    fn apply_editor_action_clears_menu_on_buffer_or_cursor_change_except_complete() {
        let mut state = State::new(Keymap::Emacs);
        state.insert("ab");
        state.cursor = 1;
        let mut history = History::default();
        let mut search = None;
        let mut menu = Some(sample_menu());
        let mut delete_pending = false;
        let mut hooks = StubHooks::new(|_| Validation::Complete);

        // Navigating completion keeps the menu open.
        apply_editor_action(
            EditorAction::CompletionNext,
            &mut state,
            &mut history,
            &mut search,
            &mut menu,
            &mut delete_pending,
            &mut hooks,
        );
        assert!(menu.is_some());

        // Moving the cursor dismisses the menu.
        apply_editor_action(
            EditorAction::ForwardChar,
            &mut state,
            &mut history,
            &mut search,
            &mut menu,
            &mut delete_pending,
            &mut hooks,
        );
        assert!(menu.is_none());

        // Deleting text also dismisses the menu.
        menu = Some(sample_menu());
        apply_editor_action(
            EditorAction::BackwardDelete,
            &mut state,
            &mut history,
            &mut search,
            &mut menu,
            &mut delete_pending,
            &mut hooks,
        );
        assert!(menu.is_none());
    }
}
