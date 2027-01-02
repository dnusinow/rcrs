use super::actions::{
    ActionEffect, accept_suggestion, apply_editor_action, insert_mode, offer_menu_completion,
    probe_key, submit, vi,
};
use super::bindings::{BindingMap, ChordState, Dispatch, PREFIX_HINT_DELAY};
use super::input::{self, Event};
use super::menu::{self, CompletionMenu, MenuAction};
use super::picker::{self, PickerKind};
use super::render;
use super::state::{History, Search, State};
use super::{BindingRun, Editor, EditorAction, Highlight, Hooks, Keymap, Mode, Outcome, Prompt};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Write};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

enum FrameStep {
    Continue,
    Ready { map: BindingMap, can_suggest: bool },
}

enum DispatchStep {
    Event(Event),
    ContinueEditing,
    Finish(Outcome),
}

enum MenuDispatchStep {
    ContinueEditing,
    ContinueDispatch,
    Fallthrough(Dispatch),
}

pub(super) struct ReadSession<'a, H: Hooks> {
    editor: &'a mut Editor,
    hooks: &'a mut H,
    terminal: input::Terminal,
    display: render::Display,
    choosing: bool,
    choosing_value: bool,
    preview: Option<(String, String)>,
    state: State,
    history: History,
    search: Option<Search>,
    menu: Option<CompletionMenu>,
    delete_pending: bool,
    delete_started: Option<Instant>,
    prompt_count: usize,
    prompts: Vec<String>,
    right: String,
    chord: ChordState,
    dispatches: VecDeque<Dispatch>,
    buffered_input: VecDeque<(Event, bool)>,
    force_prompt_redraw: bool,
}

impl<H: Hooks> Drop for ReadSession<'_, H> {
    fn drop(&mut self) {
        self.editor.kill_ring = std::mem::take(&mut self.state.kill_ring);
    }
}

impl<'a, H: Hooks> ReadSession<'a, H> {
    pub(super) fn new(
        editor: &'a mut Editor,
        hooks: &'a mut H,
        initial_menu: Option<CompletionMenu>,
    ) -> io::Result<Self> {
        let choosing = initial_menu.is_some();
        let preview = initial_menu.as_ref().and_then(|menu| {
            let PickerKind::MenuPreview { draft, context, .. } = &menu.picker.as_ref()?.kind else {
                return None;
            };
            let frontend = menu.frontend.as_ref()?;
            let mut hints = vec![
                "Enter test selection".to_owned(),
                "Esc back".into(),
                "Ctrl-F filter".into(),
            ];
            hints.extend(
                frontend
                    .bindings
                    .iter()
                    .filter(|(_, operation)| {
                        operation.first().is_some_and(|name| name == "foreground")
                    })
                    .map(|(keys, _)| format!("{keys} foreground")),
            );
            Some((
                draft.clone(),
                format!(
                    "Menu preview: {} [{}]\n{}\nSample> ",
                    render::visible(&frontend.name),
                    render::visible(context),
                    hints.join("  ·  ")
                ),
            ))
        });
        let choosing_value = initial_menu
            .as_ref()
            .and_then(|menu| menu.picker.as_ref())
            .is_some_and(|picker| {
                matches!(
                    picker.kind,
                    PickerKind::PreferenceValue(_) | PickerKind::MenuPreview { .. }
                )
            });
        if preview.is_none() {
            hooks.prompt_open(false);
        }
        let terminal = input::Terminal::new(libc::STDIN_FILENO)?;
        let (mut state, history) = editor
            .stashed
            .pop()
            .unwrap_or_else(|| (State::new(editor.keymap), History::default()));
        state.mode = match (editor.keymap, state.mode) {
            (Keymap::Emacs, _) => Mode::Emacs,
            (Keymap::Vi, Mode::Emacs) => Mode::ViInsert,
            (Keymap::Vi, mode) => mode,
        };
        state.kill_ring = std::mem::take(&mut editor.kill_ring);
        if let Some((draft, _)) = &preview {
            state.load(draft.clone());
        }
        Ok(Self {
            editor,
            hooks,
            terminal,
            display: render::Display::default(),
            choosing,
            choosing_value,
            preview,
            state,
            history,
            search: None,
            menu: initial_menu,
            delete_pending: false,
            delete_started: None,
            prompt_count: 0,
            prompts: Vec::new(),
            right: String::new(),
            chord: ChordState::default(),
            dispatches: VecDeque::new(),
            buffered_input: VecDeque::new(),
            force_prompt_redraw: false,
        })
    }

    pub(super) fn run(&mut self) -> io::Result<Outcome> {
        let mut output = Some(io::stderr().lock());
        loop {
            if let Some(outcome) = self.sync_host_state(out(&mut output))? {
                return Ok(outcome);
            }
            let viewport = self.terminal.viewport();
            let (map, can_suggest) = match self.render_frame(viewport, out(&mut output))? {
                FrameStep::Continue => continue,
                FrameStep::Ready { map, can_suggest } => (map, can_suggest),
            };
            if self.poll_pending_menu_lifecycle()? {
                continue;
            }
            let event = match self.next_key_event(map, viewport, &mut output)? {
                DispatchStep::ContinueEditing => continue,
                DispatchStep::Finish(outcome) => return Ok(outcome),
                DispatchStep::Event(event) => event,
            };
            match self.handle_picker_event(&event, out(&mut output))? {
                ControlStep::Handled => continue,
                ControlStep::Finish(outcome) => return Ok(outcome),
                ControlStep::Unhandled => {}
            }
            self.history.last_word = None;
            self.state.yank_cycle = None;
            match self.handle_control_event(&event, out(&mut output))? {
                ControlStep::Handled => continue,
                ControlStep::Finish(outcome) => return Ok(outcome),
                ControlStep::Unhandled => {}
            }
            if self.handle_search_event(&event) {
                continue;
            }
            if self.handle_stock_menu_event(&event) {
                continue;
            }
            if let Some(outcome) =
                self.handle_editing_event(event, can_suggest, out(&mut output))?
            {
                return Ok(outcome);
            }
        }
    }

    fn run_outside_terminal<T>(
        &mut self,
        output: &mut Option<io::StderrLock<'static>>,
        should_resume: impl FnOnce(&io::Result<T>) -> bool,
        run: impl FnOnce(&mut H, &mut State) -> io::Result<T>,
    ) -> io::Result<T> {
        {
            let locked = out(output);
            self.display.erase(locked)?;
            self.terminal.leave(locked)?;
        }
        output.take();
        let result = run(self.hooks, &mut self.state);
        *output = Some(io::stderr().lock());
        if should_resume(&result) {
            self.terminal.resume(out(output))?;
        }
        result
    }

    fn sync_host_state(&mut self, output: &mut impl Write) -> io::Result<Option<Outcome>> {
        if self.choosing && self.menu.is_none() {
            self.hooks.close_menu();
            self.display.erase(output)?;
            return Ok(Some(Outcome::Interrupted));
        }
        if !self.choosing && self.hooks.refresh_preferences() {
            self.hooks.cancel_completion();
            self.hooks.close_menu();
            self.menu = None;
            self.chord.discard();
        }
        if !self.choosing
            && let Some(keymap) = self.hooks.active_keymap()
            && keymap != self.editor.keymap
        {
            self.editor.keymap = keymap;
            self.state.mode = if keymap == Keymap::Vi {
                Mode::ViInsert
            } else {
                Mode::Emacs
            };
            self.delete_pending = false;
            self.delete_started = None;
            self.search = None;
            self.menu = None;
            self.chord.discard();
        }
        let notifications = self.hooks.notifications();
        if !notifications.is_empty() {
            if self
                .hooks
                .handle_job_notices(&mut self.state, &notifications)
            {
                self.force_prompt_redraw = true;
            }
            self.display.erase(output)?;
            if self.preview.is_none() && self.hooks.semantic_prompt() {
                // End the input region at a newline without starting a foreground command.
                output.write_all(b"\x1b]133;I\x07\r\n")?;
            }
            for notice in notifications {
                writeln!(output, "{}\r", render::visible(&notice))?;
            }
        }
        if self.hooks.take_redraw_request() {
            self.force_prompt_redraw = true;
        }
        Ok(None)
    }

    fn render_frame(
        &mut self,
        viewport: (usize, usize),
        output: &mut impl Write,
    ) -> io::Result<FrameStep> {
        let logical_lines = self
            .state
            .source()
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count();
        if logical_lines != self.prompt_count {
            self.prompt_count = logical_lines;
            self.prompts.truncate(self.prompt_count + 1);
            if self.preview.is_none() {
                self.hooks.prompt_open(self.prompt_count > 0);
            }
        }
        self.hooks.prompt_viewport(viewport);
        let prompt = if let Some((_, heading)) = &self.preview {
            Prompt {
                left: heading.clone(),
                ..Prompt::default()
            }
        } else {
            self.hooks.prompt(self.prompt_count > 0, self.state.mode())
        };
        if self.prompt_count == 0 {
            self.right = prompt.right;
        }
        if self.prompts.len() <= self.prompt_count {
            self.prompts
                .resize(self.prompt_count + 1, prompt.left.clone());
        }
        self.prompts[self.prompt_count] = prompt.left;
        let forced = std::mem::take(&mut self.force_prompt_redraw);
        if self.prompt_count > 0 {
            if forced && self.preview.is_none() {
                let primary = self.hooks.prompt(false, self.state.mode());
                self.prompts[0] = primary.left;
                self.right = primary.right;
                let (earlier, current) = self.prompts.split_at_mut(self.prompt_count);
                for line in &mut earlier[1..] {
                    line.clone_from(&current[0]);
                }
            } else if let Some((primary, updated_right)) = self.hooks.redraw_primary() {
                self.prompts[0] = primary;
                self.right = updated_right;
                let (earlier, current) = self.prompts.split_at_mut(self.prompt_count);
                for line in &mut earlier[1..] {
                    line.clone_from(&current[0]);
                }
            }
        }
        let mut highlights = self.hooks.highlight(self.state.source());
        if let Some(range) = self.state.selection() {
            let style = self
                .hooks
                .style("selection")
                .unwrap_or_else(|| "\x1b[7m".into());
            highlights.insert(0, Highlight { range, style });
        }
        let mut custom_rows = None;
        if let Some(active) = &mut self.menu {
            if active.frontend.is_none() {
                active.frontend = Some(self.hooks.menu_frontend(&active.context));
            }
            self.hooks
                .open_menu(active.session_id, active.frontend.as_ref().unwrap());
            match active.program_rows(&self.state, self.hooks, viewport) {
                Ok(rows) => {
                    custom_rows = rows.map(|rows| {
                        rows.into_iter()
                            .map(|row| {
                                row.into_iter()
                                    .map(|span| {
                                        let style = span
                                            .role
                                            .as_deref()
                                            .and_then(|role| self.hooks.style(role));
                                        (span.text, style)
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .collect::<Vec<_>>()
                    })
                }
                Err(error) => {
                    self.hooks.cancel_menu_callback();
                    self.display.erase(output)?;
                    if self.choosing_value {
                        return Err(io::Error::other(error));
                    }
                    active.restore_stock();
                    writeln!(output, "menu: {}\r", render::visible(&error))?;
                }
            }
        } else {
            self.hooks.close_menu();
        }
        if self.menu.as_ref().is_some_and(|active| active.closing) {
            self.menu = None;
            self.chord.discard();
            self.hooks.cancel_completion();
            self.hooks.cancel_menu_callback();
            return Ok(FrameStep::Continue);
        }
        let menu_styles = if self.menu.is_some() {
            (
                self.hooks.style("completion_selected"),
                self.hooks.style("completion_description"),
            )
        } else {
            (None, None)
        };
        let can_suggest = self.search.is_none()
            && self.menu.is_none()
            && self.state.mode != Mode::ViNormal
            && self.state.cursor == self.state.text.len()
            && !self.state.text.trim().is_empty();
        let suggestion = can_suggest
            .then(|| self.hooks.suggestion(self.state.source()))
            .flatten();
        let map = if self.search.is_some() {
            BindingMap::HistorySearch
        } else if self.menu.is_some() {
            BindingMap::Completion
        } else {
            BindingMap::from(self.state.mode())
        };
        let mut frame = render::Frame::build(
            &self.state,
            render::Prompts {
                left: &self.prompts,
                right: &self.right,
                layout: prompt.layout.as_ref(),
                semantic: self.preview.is_none() && self.hooks.semantic_prompt(),
            },
            &highlights,
            self.search.as_ref(),
            self.menu.as_ref().map(|menu| render::Menu {
                state: menu,
                custom_rows: custom_rows.as_deref(),
                selection_style: menu_styles.0.as_deref(),
                description_style: menu_styles.1.as_deref(),
            }),
            suggestion,
            viewport,
        );
        if let Some(message) = self.state.pending_syntax.take() {
            frame.add_hints(vec![message], viewport);
        }
        if self.hooks.prefix_hints() {
            let configured = self.hooks.bindings().map(RefCell::borrow);
            let bindings = configured.as_deref().unwrap_or(&self.editor.bindings);
            let effective = self
                .menu
                .as_ref()
                .and_then(|active| active.effective_bindings(bindings));
            let bindings = effective.as_ref().unwrap_or(bindings);
            if let Some(hint) = self.chord.prefix_hint(bindings, map, Instant::now()) {
                frame.add_hints(hint, viewport);
            } else if map == BindingMap::ViNormal
                && self.delete_pending
                && self
                    .delete_started
                    .is_some_and(|time: Instant| time.elapsed() >= PREFIX_HINT_DELAY)
            {
                frame.add_hints(
                    bindings.prefix_hint(map, &[Event::Text("d".into())]),
                    viewport,
                );
            }
        }
        self.display.draw(output, frame)?;
        if self.preview.is_none() {
            self.hooks.editing_map(map);
        }
        Ok(FrameStep::Ready { map, can_suggest })
    }

    fn poll_pending_menu_lifecycle(&mut self) -> io::Result<bool> {
        let waiting = self.menu.as_ref().is_some_and(|active| {
            !active.lifecycle.is_empty()
                && active
                    .frontend
                    .as_ref()
                    .is_some_and(|frontend| frontend.definition.update.is_some())
        }) && self.hooks.menu_callback_pending();
        if !waiting {
            return Ok(false);
        }
        let event = self
            .terminal
            .read_event_until(Some(Instant::now() + Duration::from_millis(5)))?;
        match event {
            Event::Tick => Ok(true),
            Event::Interrupt | Event::End | Event::Ctrl(b'z') => {
                self.hooks.cancel_menu_callback();
                self.dispatches.push_front(Dispatch::Retry(event));
                Ok(false)
            }
            event => {
                self.buffered_input
                    .push_back((event, self.menu.as_ref().is_none_or(CompletionMenu::ready)));
                Ok(true)
            }
        }
    }

    fn next_key_event(
        &mut self,
        map: BindingMap,
        viewport: (usize, usize),
        output: &mut Option<io::StderrLock<'static>>,
    ) -> io::Result<DispatchStep> {
        let mut raw_event = None;
        let mut arrived_ready = true;
        loop {
            if self.dispatches.is_empty() {
                let expired = {
                    let configured = self.hooks.bindings().map(RefCell::borrow);
                    let bindings = configured.as_deref().unwrap_or(&self.editor.bindings);
                    let effective = self
                        .menu
                        .as_ref()
                        .and_then(|active| active.effective_bindings(bindings));
                    self.chord
                        .expire(effective.as_ref().unwrap_or(bindings), Instant::now())
                };
                if let Some(expired) = expired {
                    self.dispatches.push_back(expired);
                } else {
                    let deadline = if self.hooks.menu_callback_pending() {
                        let poll = Instant::now() + Duration::from_millis(5);
                        Some(
                            self.chord
                                .deadline()
                                .map_or(poll, |deadline| deadline.min(poll)),
                        )
                    } else {
                        self.chord.deadline()
                    };
                    let (event, ready) = if let Some(input) = self.buffered_input.pop_front() {
                        input
                    } else {
                        let watch_fds = if self.preview.is_none()
                            && self.chord.deadline().is_none()
                            && !self.choosing
                        {
                            self.hooks.watch_fds()
                        } else {
                            Vec::new()
                        };
                        (
                            self.terminal.read_event_watching(deadline, &watch_fds)?,
                            self.menu.as_ref().is_none_or(CompletionMenu::ready),
                        )
                    };
                    arrived_ready = ready;
                    if let Event::Watch(events) = event {
                        if self.hooks.handle_watch_events(&mut self.state, &events) {
                            self.force_prompt_redraw = true;
                        }
                        return Ok(DispatchStep::ContinueEditing);
                    }
                    if event == Event::Tick {
                        if self.preview.is_none()
                            && self.chord.deadline().is_none()
                            && let Some(result) = self.hooks.poll_menu_results()
                        {
                            if let Some(active) =
                                self.menu.as_mut().filter(|menu| menu.picker.is_some())
                            {
                                active.receive_choices(result.map(|result| result.completion));
                                active.lifecycle.push_back("results");
                            } else if let Some(completion) = result {
                                self.menu =
                                    offer_menu_completion(&mut self.state, completion, self.hooks);
                            }
                        }
                        return Ok(DispatchStep::ContinueEditing);
                    }
                    if self.menu.as_ref().is_none_or(|menu| menu.picker.is_none()) {
                        self.hooks.cancel_completion();
                    }
                    self.dispatches.push_back(Dispatch::Retry(event));
                }
            }

            let mut dispatch = self.dispatches.pop_front().expect("editor dispatch queued");
            match self.handle_menu_dispatch(
                dispatch,
                arrived_ready,
                &mut raw_event,
                viewport,
                output,
            )? {
                MenuDispatchStep::ContinueEditing => return Ok(DispatchStep::ContinueEditing),
                MenuDispatchStep::ContinueDispatch => continue,
                MenuDispatchStep::Fallthrough(next) => dispatch = next,
            }

            match dispatch {
                Dispatch::Retry(Event::Interrupt) => {
                    self.chord.discard();
                    return Ok(DispatchStep::Event(Event::Interrupt));
                }
                Dispatch::Retry(event) => {
                    raw_event = Some(event.clone());
                    let configured = self.hooks.bindings().map(RefCell::borrow);
                    let bindings = configured.as_deref().unwrap_or(&self.editor.bindings);
                    let effective = self
                        .menu
                        .as_ref()
                        .and_then(|active| active.effective_bindings(bindings));
                    self.dispatches.extend(self.chord.feed(
                        effective.as_ref().unwrap_or(bindings),
                        map,
                        event,
                        Instant::now(),
                        self.hooks.chord_timeout(),
                    ));
                    continue;
                }
                Dispatch::Key(Event::Enter) if !arrived_ready => {
                    return Ok(DispatchStep::ContinueEditing);
                }
                Dispatch::Key(Event::Tab | Event::BackTab)
                    if !arrived_ready
                        && self.menu.as_ref().is_some_and(|menu| menu.picker.is_some()) =>
                {
                    return Ok(DispatchStep::ContinueEditing);
                }
                Dispatch::Key(event) => return Ok(DispatchStep::Event(event)),
                Dispatch::Action(action) => {
                    return self.handle_binding_dispatch(
                        Some(action),
                        Vec::new(),
                        arrived_ready,
                        &raw_event,
                        map,
                        output,
                    );
                }
                Dispatch::Command(words) => {
                    return self.handle_binding_dispatch(
                        None,
                        words,
                        arrived_ready,
                        &raw_event,
                        map,
                        output,
                    );
                }
            }
        }
    }

    fn handle_menu_dispatch(
        &mut self,
        mut dispatch: Dispatch,
        arrived_ready: bool,
        raw_event: &mut Option<Event>,
        viewport: (usize, usize),
        output: &mut Option<io::StderrLock<'static>>,
    ) -> io::Result<MenuDispatchStep> {
        let should_handle = self.menu.as_ref().is_some_and(|active| {
            menu::is_local_binding(&dispatch)
                || active
                    .frontend
                    .as_ref()
                    .is_some_and(|frontend| frontend.definition.update.is_some())
        });
        if !should_handle {
            return Ok(MenuDispatchStep::Fallthrough(dispatch));
        }
        let Some((event, default)) = menu::input_event(&dispatch)? else {
            return Ok(MenuDispatchStep::Fallthrough(dispatch));
        };

        let mut action = default;
        let mut new_state = None;
        let update = self
            .menu
            .as_ref()
            .and_then(|active| active.frontend.as_ref())
            .and_then(|frontend| frontend.definition.update.clone());
        if let Some(name) = update {
            let active = self.menu.as_mut().expect("active menu");
            let mut snapshot = active.snapshot(&self.state, self.hooks.menu_cwd(), viewport);
            menu::set_event(&mut snapshot, event);
            let session_id = active.session_id;
            let reply = loop {
                if let Some(reply) = self
                    .hooks
                    .menu_callback(session_id, &name, snapshot.clone())
                {
                    break reply.and_then(|value| MenuAction::from_value(&value));
                }
                if !self.hooks.menu_callback_pending() {
                    break Err("menu update unavailable".into());
                }
                let pending = self
                    .terminal
                    .read_event_until(Some(Instant::now() + Duration::from_millis(5)))?;
                match pending {
                    Event::Tick => (),
                    Event::Interrupt | Event::End | Event::Ctrl(b'z') => {
                        self.hooks.cancel_menu_callback();
                        self.dispatches.push_front(Dispatch::Retry(pending));
                        return Ok(MenuDispatchStep::ContinueDispatch);
                    }
                    pending => self.buffered_input.push_back((pending, active.ready())),
                }
            };
            self.hooks.cancel_menu_callback();
            match reply {
                Ok((returned, state)) => {
                    if returned != MenuAction::Default {
                        action = returned;
                    }
                    new_state = state;
                }
                Err(error) => {
                    self.display.erase(out(output))?;
                    if self.choosing_value {
                        return Err(io::Error::other(error));
                    }
                    active.restore_stock();
                    writeln!(out(output), "menu: {}\r", render::visible(&error))?;
                    return Ok(MenuDispatchStep::ContinueEditing);
                }
            }
        }

        let is_key = !matches!(dispatch, Dispatch::Key(Event::Text(_) | Event::Paste(_)));
        let ready = arrived_ready && self.menu.as_ref().expect("active menu").ready();
        if matches!(action, MenuAction::Accept(_) | MenuAction::Foreground(_))
            && (!is_key || !ready)
        {
            return Ok(MenuDispatchStep::ContinueEditing);
        }
        if let MenuAction::Foreground(name) = &action {
            let active = self.menu.as_ref().expect("active menu");
            if active.matches.is_empty() {
                return Ok(MenuDispatchStep::ContinueEditing);
            }
            self.chord.discard();
            let snapshot = active.snapshot(&self.state, self.hooks.menu_cwd(), viewport);
            self.hooks.cancel_menu_callback();
            let name = name.clone();
            let result = self.run_outside_terminal(
                output,
                |_| true,
                |hooks, _| hooks.run_menu_foreground(&name, snapshot),
            );
            action = match result {
                Ok(Some(value)) => match MenuAction::from_value(&value) {
                    Ok((
                        action @ (MenuAction::Stay | MenuAction::Cancel | MenuAction::Accept(_)),
                        None,
                    )) => action,
                    _ if self.choosing_value => {
                        return Err(io::Error::other("Invalid foreground menu action"));
                    }
                    _ => MenuAction::Stay,
                },
                Ok(None) => MenuAction::Stay,
                Err(error) => {
                    if self.choosing_value {
                        return Err(error);
                    }
                    writeln!(
                        out(output),
                        "menu: {}\r",
                        render::visible(&error.to_string())
                    )?;
                    MenuAction::Stay
                }
            };
        }
        let active = self.menu.as_mut().expect("active menu");
        if let MenuAction::Select(id) | MenuAction::Accept(Some(id)) = action
            && !active.select_id(id)
        {
            return Ok(MenuDispatchStep::ContinueEditing);
        }
        if let Some(value) = new_state {
            active.private_state = value;
        }
        match action {
            MenuAction::Default => {
                if menu::is_local_binding(&dispatch) {
                    return Ok(MenuDispatchStep::ContinueEditing);
                }
            }
            MenuAction::Stay | MenuAction::Select(_) => {
                return Ok(MenuDispatchStep::ContinueEditing);
            }
            MenuAction::Next | MenuAction::Previous => {
                active.navigate(action == MenuAction::Next);
                return Ok(MenuDispatchStep::ContinueEditing);
            }
            MenuAction::Filter => {
                active.query.get_or_insert_with(String::new);
                return Ok(MenuDispatchStep::ContinueEditing);
            }
            MenuAction::Query(query) => {
                active.query = Some(query);
                active.update_matches();
                if let Some(picker) = &active.picker
                    && !picker.kind.is_local()
                {
                    self.hooks.cancel_completion();
                    let pending = self.hooks.start_picker(
                        &picker.kind,
                        self.state.source(),
                        self.state.cursor(),
                        active.query.as_deref().unwrap(),
                    );
                    active.reset_choices(pending);
                }
                return Ok(MenuDispatchStep::ContinueEditing);
            }
            MenuAction::Mark => {
                if ready {
                    active.toggle_current_mark();
                }
                return Ok(MenuDispatchStep::ContinueEditing);
            }
            MenuAction::Accept(id) => {
                if id.is_some()
                    && let Some(picker) = &mut active.picker
                {
                    picker.marked.clear();
                }
                dispatch = Dispatch::Key(Event::Enter);
            }
            MenuAction::Cancel | MenuAction::Replay => {
                self.menu = None;
                self.hooks.cancel_completion();
                self.hooks.cancel_menu_callback();
                self.chord.discard();
                if action == MenuAction::Replay
                    && let Some(event) = raw_event.take()
                {
                    self.dispatches.push_front(Dispatch::Retry(event));
                }
                return Ok(MenuDispatchStep::ContinueEditing);
            }
            MenuAction::Foreground(_) => unreachable!(),
        }
        Ok(MenuDispatchStep::Fallthrough(dispatch))
    }

    fn handle_binding_dispatch(
        &mut self,
        preset: Option<EditorAction>,
        words: Vec<OsString>,
        arrived_ready: bool,
        raw_event: &Option<Event>,
        map: BindingMap,
        output: &mut Option<io::StderrLock<'static>>,
    ) -> io::Result<DispatchStep> {
        if !arrived_ready
            && preset.or_else(|| self.hooks.binding_action(&words))
                == Some(EditorAction::CompletionAccept)
        {
            return Ok(DispatchStep::ContinueEditing);
        }
        if self.preview.is_some() {
            let action = preset.or_else(|| self.hooks.binding_action(&words));
            if action == Some(EditorAction::CompletionFilter) {
                if let Some(active) = &mut self.menu {
                    active.query.get_or_insert_with(String::new);
                }
            } else if let Some(event) = action.and_then(picker::bound_event).flatten() {
                // Preserve the marking behavior of a multiple-choice sample.
                let event = if self
                    .menu
                    .as_ref()
                    .and_then(|menu| menu.picker.as_ref())
                    .is_some_and(|picker| picker.kind.supports_multiple())
                {
                    match (&event, raw_event) {
                        (Event::Down, Some(Event::Tab)) => Event::Tab,
                        (Event::Up, Some(Event::BackTab)) => Event::BackTab,
                        _ => event,
                    }
                } else {
                    event
                };
                return Ok(DispatchStep::Event(event));
            }
            return Ok(DispatchStep::ContinueEditing);
        }
        self.delete_pending = false;
        if let Some(name) = self.hooks.picker_binding(&words) {
            let kind = PickerKind::Provider(Some(name));
            if self
                .hooks
                .start_picker(&kind, self.state.source(), self.state.cursor(), "")
            {
                self.search = None;
                self.menu = Some(CompletionMenu::picker(kind));
            }
            self.history.last_word = None;
            return Ok(DispatchStep::ContinueEditing);
        }
        let run = if let Some(action) = preset.or_else(|| self.hooks.binding_action(&words)) {
            BindingRun {
                actions: vec![action],
                ..BindingRun::default()
            }
        } else {
            self.state.yank_cycle = None;
            self.run_outside_terminal(
                output,
                |result| !result.as_ref().is_ok_and(|run: &BindingRun| run.exited),
                |hooks, state| hooks.run_binding(Some(state), &words, map),
            )?
        };
        if run.exited {
            return Ok(DispatchStep::Finish(Outcome::Eof));
        }
        if run.refresh {
            self.hooks.cancel_completion();
            if run.reset_overlays {
                self.menu = None;
                self.search = None;
            }
            let prompt = self.hooks.prompt(false, self.state.mode());
            self.prompts[0] = prompt.left;
            self.right = prompt.right;
        }
        for action in run.actions {
            if self.menu.as_ref().is_some_and(|menu| menu.picker.is_some())
                && let Some(event) = picker::bound_event(action)
            {
                if let Some(event) = event {
                    return Ok(DispatchStep::Event(event));
                }
                continue;
            }
            let outcome = self.execute_action_effect(action, map, output)?;
            self.delete_started = self.delete_pending.then(Instant::now);
            if let Some(outcome) = outcome {
                return Ok(DispatchStep::Finish(outcome));
            }
        }
        Ok(DispatchStep::ContinueEditing)
    }

    fn execute_action_effect(
        &mut self,
        action: EditorAction,
        map: BindingMap,
        output: &mut Option<io::StderrLock<'static>>,
    ) -> io::Result<Option<Outcome>> {
        let effect = apply_editor_action(
            action,
            &mut self.state,
            &mut self.history,
            &mut self.search,
            &mut self.menu,
            &mut self.delete_pending,
            self.hooks,
        );
        Ok(match effect {
            ActionEffect::None => None,
            ActionEffect::Submit => {
                submit(&mut self.state, &mut self.display, out(output), self.hooks)?
            }
            ActionEffect::ReplayNext => {
                let outcome = submit(&mut self.state, &mut self.display, out(output), self.hooks)?;
                if matches!(outcome, Some(Outcome::Submitted(_)))
                    && let Some(source) = self.history.next_replay()
                {
                    let mut next = State::new(self.editor.keymap);
                    next.load(source);
                    self.editor
                        .stashed
                        .push((next, std::mem::take(&mut self.history)));
                }
                outcome
            }
            ActionEffect::Interrupted => {
                let locked = out(output);
                self.display.erase(locked)?;
                write!(locked, "^C\r\n")?;
                locked.flush()?;
                Some(Outcome::Interrupted)
            }
            ActionEffect::Eof => {
                self.display.erase(out(output))?;
                Some(Outcome::Eof)
            }
            ActionEffect::BrowseEditorActions => {
                let map = self.state.mode().into();
                let shortcuts = {
                    let configured = self.hooks.bindings().map(RefCell::borrow);
                    configured
                        .as_deref()
                        .unwrap_or(&self.editor.bindings)
                        .action_keys(map, |words| self.hooks.binding_action(words))
                };
                self.hooks.cancel_completion();
                self.search = None;
                self.menu = Some(CompletionMenu::editor_actions(map, &shortcuts));
                None
            }
            ActionEffect::NavigateDirectory(older) => {
                if self.hooks.navigate_directory(older)? {
                    self.hooks.cancel_completion();
                    self.search = None;
                    self.menu = None;
                }
                None
            }
            ActionEffect::InspectThroughCursor => {
                let result = self.run_outside_terminal(
                    output,
                    |_| true,
                    |hooks, state| hooks.inspect_through_cursor(state),
                );
                if let Err(error) = result {
                    writeln!(
                        out(output),
                        "editor: {}\r",
                        render::visible(&error.to_string())
                    )?;
                }
                None
            }
            ActionEffect::EditBuffer
            | ActionEffect::HistoryFzf
            | ActionEffect::HelpAtCursor
            | ActionEffect::BrowseHelp
            | ActionEffect::Preferences => {
                let source = self.state.source().to_owned();
                let cursor = self.state.cursor();
                let result = self.run_outside_terminal(
                    output,
                    |_| true,
                    |hooks, _| match action {
                        EditorAction::HistoryFzf => hooks.history_fzf(&source[..cursor]),
                        EditorAction::EditBuffer => hooks.edit_buffer(&source, cursor),
                        EditorAction::HelpAtCursor => {
                            hooks.help_at_cursor(&source, cursor).map(|()| None)
                        }
                        EditorAction::Preferences => hooks.browse_preferences().map(|()| None),
                        _ => hooks.browse_help().map(|()| None),
                    },
                );
                if action == EditorAction::Preferences {
                    if let Some(keymap) = self.hooks.active_keymap() {
                        self.state.mode = match (keymap, self.state.mode) {
                            (Keymap::Emacs, _) => Mode::Emacs,
                            (Keymap::Vi, Mode::Emacs) => Mode::ViInsert,
                            (Keymap::Vi, mode) => mode,
                        };
                        self.editor.keymap = keymap;
                    }
                    self.search = None;
                    self.menu = None;
                    self.hooks.cancel_completion();
                    self.hooks.prompt_open(self.state.source().contains('\n'));
                }
                match result {
                    Ok(Some(revised)) if revised != self.state.text => {
                        self.state.replace(0..self.state.text.len(), &revised);
                        self.search = None;
                        self.menu = None;
                    }
                    Ok(Some(_)) if action == EditorAction::HistoryFzf => {
                        self.state.cursor = self.state.text.len();
                    }
                    Ok(_) => {}
                    Err(error) => writeln!(
                        out(output),
                        "editor: {}\r",
                        render::visible(&error.to_string())
                    )?,
                }
                None
            }
            ActionEffect::DescribeKey | ActionEffect::PrefixHints => {
                let mut bindings = self
                    .hooks
                    .bindings()
                    .map_or_else(|| self.editor.bindings.clone(), |b| b.borrow().clone());
                if let Some(effective) = self
                    .menu
                    .as_ref()
                    .and_then(|active| active.effective_bindings(&bindings))
                {
                    bindings = effective;
                }
                bindings.set_base_map(self.state.mode().into());
                let locked = out(output);
                self.display.erase(locked)?;
                if action == EditorAction::DescribeKey {
                    if let Some(report) = probe_key(
                        &self.terminal,
                        locked,
                        &bindings,
                        map,
                        self.hooks.chord_timeout(),
                        self.menu.as_ref().is_some_and(|menu| menu.query.is_some()),
                    )? {
                        writeln!(locked, "{}\r", render::visible(&report))?;
                    }
                } else {
                    let continuations = bindings.continuations(map, &[]);
                    if continuations.is_empty() {
                        writeln!(locked, "No ordinary prefixes in {}\r", map.name())?;
                    }
                    for continuation in continuations {
                        writeln!(locked, "{}\r", render::visible(&continuation))?;
                    }
                }
                locked.flush()?;
                None
            }
            ActionEffect::Stash => {
                if !self.state.text.is_empty() {
                    let kill = std::mem::take(&mut self.state.kill_ring);
                    let draft = std::mem::replace(&mut self.state, State::new(self.editor.keymap));
                    self.editor.stashed.push((draft, History::default()));
                    self.state.kill_ring = kill;
                    self.history = History::default();
                    self.delete_pending = false;
                    self.search = None;
                    self.menu = None;
                    self.chord.discard();
                    self.hooks.prompt_open(false);
                }
                None
            }
        })
    }

    fn handle_picker_event(
        &mut self,
        event: &Event,
        output: &mut impl Write,
    ) -> io::Result<ControlStep> {
        if matches!(event, Event::End | Event::Ctrl(b'z')) {
            return Ok(ControlStep::Unhandled);
        }
        let Some(active) = self.menu.as_mut().filter(|menu| menu.picker.is_some()) else {
            return Ok(ControlStep::Unhandled);
        };
        let change = match active.picker_event(event.clone(), &mut self.state) {
            picker::Effect::Stay => return Ok(ControlStep::Handled),
            picker::Effect::QueryChanged => {
                self.hooks.cancel_completion();
                let query = active.query.as_deref().unwrap_or_default();
                let selection = active.picker.as_ref().unwrap();
                let started = self.hooks.start_picker(
                    &selection.kind,
                    self.state.source(),
                    self.state.cursor(),
                    query,
                );
                active.reset_choices(started);
                return Ok(ControlStep::Handled);
            }
            picker::Effect::Close => None,
            picker::Effect::Selected(id) => {
                self.hooks.close_menu();
                self.display.erase(output)?;
                return Ok(ControlStep::Finish(Outcome::Submitted(id)));
            }
            picker::Effect::ChangeDirectory(path) => Some(path),
            picker::Effect::RunAction(action) => {
                self.dispatches.push_front(Dispatch::Action(action));
                None
            }
        };
        self.menu = None;
        self.hooks.cancel_completion();
        if let Some(path) = change {
            self.display.erase(output)?;
            match self.hooks.pick_directory(&path) {
                Ok(()) => {
                    let prompt = self.hooks.prompt(false, self.state.mode());
                    self.prompts[0] = prompt.left;
                    self.right = prompt.right;
                }
                Err(error) => {
                    writeln!(output, "picker: {}\r", render::visible(&error.to_string()))?
                }
            }
        }
        Ok(ControlStep::Handled)
    }

    fn handle_control_event(
        &mut self,
        event: &Event,
        output: &mut impl Write,
    ) -> io::Result<ControlStep> {
        match event {
            Event::Ctrl(b'z') => {
                self.display.erase(output)?;
                self.terminal.suspend(output)?;
                Ok(ControlStep::Handled)
            }
            Event::Interrupt => {
                self.display.erase(output)?;
                write!(output, "^C\r\n")?;
                output.flush()?;
                Ok(ControlStep::Finish(Outcome::Interrupted))
            }
            Event::End => {
                self.display.finish(output)?;
                Ok(ControlStep::Finish(Outcome::Eof))
            }
            _ => Ok(ControlStep::Unhandled),
        }
    }

    fn handle_search_event(&mut self, event: &Event) -> bool {
        let Some(search_state) = &mut self.search else {
            return false;
        };
        match event {
            Event::Escape | Event::Ctrl(b'g') => self.search = None,
            Event::Enter | Event::Left | Event::Right => {
                self.history
                    .accept_search(&mut self.search, &mut self.state);
            }
            Event::Down | Event::Ctrl(b'n' | b'r') => search_state.navigate(true),
            Event::Up | Event::Ctrl(b'p') => search_state.navigate(false),
            Event::Backspace => {
                if let Some((last, _)) = search_state.query.grapheme_indices(true).next_back() {
                    search_state.query.truncate(last);
                    search_state.update_matches();
                }
            }
            Event::Text(text) | Event::Paste(text) => {
                search_state.query.push_str(text);
                search_state.update_matches();
            }
            _ => {}
        }
        true
    }

    fn handle_stock_menu_event(&mut self, event: &Event) -> bool {
        let Some(active_menu) = &mut self.menu else {
            return false;
        };
        match event {
            Event::Tab | Event::Down => active_menu.navigate(true),
            Event::BackTab | Event::Up => active_menu.navigate(false),
            Event::Enter => {
                if !active_menu.matching
                    && let Some(index) = active_menu
                        .selected_id()
                        .and_then(|id| active_menu.match_index(id))
                {
                    self.state.apply_completion(&active_menu.completion, index);
                    self.menu = None;
                }
            }
            Event::Escape | Event::Ctrl(b'g') => self.menu = None,
            Event::Ctrl(b'f') => {
                active_menu.query.get_or_insert_with(String::new);
            }
            Event::Text(text) | Event::Paste(text) if active_menu.query.is_some() => {
                let query = active_menu.query.as_mut().unwrap();
                query.push_str(text);
                active_menu.update_matches();
            }
            Event::Backspace if active_menu.query.is_some() => {
                let query = active_menu.query.as_mut().unwrap();
                if let Some((last, _)) = query.grapheme_indices(true).next_back() {
                    query.truncate(last);
                    active_menu.update_matches();
                }
            }
            other => {
                self.menu = None;
                self.dispatches.push_front(Dispatch::Retry(other.clone()));
            }
        }
        true
    }

    fn handle_editing_event(
        &mut self,
        event: Event,
        can_suggest: bool,
        output: &mut impl Write,
    ) -> io::Result<Option<Outcome>> {
        match event {
            Event::Enter => submit(&mut self.state, &mut self.display, output, self.hooks),
            Event::Ctrl(b'd') if self.state.text.is_empty() => {
                self.display.erase(output)?;
                Ok(Some(Outcome::Eof))
            }
            Event::Tab if self.state.mode != Mode::ViNormal => {
                if let Some(completion) = self
                    .hooks
                    .complete_menu(&self.state.text, self.state.cursor)
                {
                    self.menu = offer_menu_completion(&mut self.state, completion, self.hooks);
                }
                Ok(None)
            }
            Event::Up | Event::Ctrl(b'p') => {
                self.history.move_to(&mut self.state, true, self.hooks);
                Ok(None)
            }
            Event::Down | Event::Ctrl(b'n') => {
                self.history.move_to(&mut self.state, false, self.hooks);
                Ok(None)
            }
            Event::Ctrl(b'r') => {
                self.search = Some(Search::new(self.hooks.history()));
                Ok(None)
            }
            Event::Text(text) if text == " " && self.state.mode != Mode::ViNormal => {
                if let Some((range, mut expansion)) = self
                    .hooks
                    .abbreviation(self.state.source(), self.state.cursor())
                {
                    expansion.push(' ');
                    self.state.replace(range, &expansion);
                } else {
                    self.state.insert(" ");
                }
                Ok(None)
            }
            Event::Paste(text) => {
                self.state.insert(&text);
                Ok(None)
            }
            Event::Ctrl(b'g') if self.state.mark.is_some() => {
                self.state.mark = None;
                Ok(None)
            }
            other if self.state.mode == Mode::ViNormal => {
                vi(&mut self.state, &mut self.delete_pending, other);
                self.delete_started = self.delete_pending.then(Instant::now);
                Ok(None)
            }
            other => {
                let suffix = match other {
                    Event::Right | Event::Ctrl(b'f') | Event::Alt(b'f') if can_suggest => {
                        self.hooks.suggestion(self.state.source())
                    }
                    _ => None,
                };
                if !accept_suggestion(&mut self.state, &other, suffix) {
                    insert_mode(&mut self.state, other);
                }
                Ok(None)
            }
        }
    }
}

enum ControlStep {
    Handled,
    Finish(Outcome),
    Unhandled,
}

fn out<'b>(output: &'b mut Option<io::StderrLock<'static>>) -> &'b mut io::StderrLock<'static> {
    output.as_mut().expect("stderr locked")
}
