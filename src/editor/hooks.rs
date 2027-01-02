use super::{
    BindingMap, BindingRun, Bindings, CategorizedCompletion, Completion, DEFAULT_CHORD_TIMEOUT,
    EditorAction, Highlight, Keymap, Mode, PickerKind, Prompt, ResolvedMenu, State, Validation,
    WatchEvent,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::io;
use std::ops::Range;
use std::os::fd::RawFd;
use std::time::Duration;

pub trait PromptHooks {
    fn prompt(&mut self, continuation: bool, mode: Mode) -> Prompt;

    fn prompt_open(&mut self, _continuation: bool) {}

    fn prompt_viewport(&mut self, _viewport: (usize, usize)) {}

    /// Refresh the primary and right fallbacks while editing continuation lines.
    fn redraw_primary(&mut self) -> Option<(String, String)> {
        None
    }

    fn semantic_prompt(&self) -> bool {
        false
    }

    fn notifications(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn style(&mut self, _role: &str) -> Option<String> {
        None
    }

    fn highlight(&mut self, _source: &str) -> Vec<Highlight> {
        Vec::new()
    }
}

pub trait MenuHooks {
    fn menu_frontend(&self, _context: &str) -> ResolvedMenu {
        ResolvedMenu::default()
    }

    fn open_menu(&mut self, _session_id: u64, _frontend: &ResolvedMenu) {}

    fn close_menu(&mut self) {
        self.cancel_menu_callback();
    }

    fn menu_cwd(&self) -> crate::data::Value {
        crate::data::Value::Null
    }

    fn menu_callback(
        &mut self,
        _session_id: u64,
        _name: &str,
        _snapshot: crate::data::Value,
    ) -> Option<Result<crate::data::Value, String>> {
        None
    }

    fn menu_callback_pending(&self) -> bool {
        false
    }

    fn cancel_menu_callback(&mut self) {}

    fn run_menu_foreground(
        &mut self,
        _name: &str,
        _snapshot: crate::data::Value,
    ) -> io::Result<Option<crate::data::Value>> {
        Err(io::Error::other("foreground menu functions unavailable"))
    }
}

pub trait CompletionHooks {
    /// Return immediate candidates or start a request that can be polled while editing.
    fn complete(&mut self, _source: &str, _cursor: usize) -> Option<Completion> {
        None
    }

    fn complete_menu(&mut self, source: &str, cursor: usize) -> Option<CategorizedCompletion> {
        self.complete(source, cursor).map(Into::into)
    }

    /// A completed request may have no candidates. An outer `None` means no reply is ready.
    fn poll_completion(&mut self) -> Option<Option<Completion>> {
        None
    }

    fn poll_menu_results(&mut self) -> Option<Option<CategorizedCompletion>> {
        self.poll_completion().map(|result| result.map(Into::into))
    }

    /// Invalidate any pending request before acting on another key.
    fn cancel_completion(&mut self) {}

    /// Start a picker request. Its result arrives through `poll_completion`.
    fn start_picker(
        &mut self,
        _kind: &PickerKind,
        _source: &str,
        _cursor: usize,
        _query: &str,
    ) -> bool {
        false
    }

    fn pick_directory(&mut self, _path: &str) -> io::Result<()> {
        Ok(())
    }

    fn picker_binding(&self, _words: &[OsString]) -> Option<OsString> {
        None
    }
}

pub trait EditingHooks {
    fn check(&mut self, source: &str) -> Validation;

    fn format_draft(&self, source: &str) -> Option<crate::core::source_format::Formatted> {
        crate::core::source_format::format_source(
            source.as_bytes(),
            crate::core::Dialect::Plan9Port,
            true,
        )
        .ok()
    }

    fn history(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn history_argument<'a>(&self, source: &'a str) -> Option<&'a str> {
        crate::core::syntax::last_argument(source, crate::core::Dialect::Plan9Port, true)
    }

    fn argument_pair(&self, source: &str, cursor: usize) -> Option<(Range<usize>, Range<usize>)> {
        crate::core::syntax::adjacent_arguments(
            source,
            cursor,
            crate::core::Dialect::Plan9Port,
            true,
        )
    }

    fn word_context(&self, source: &str, cursor: usize) -> Option<crate::core::cursor::Context> {
        crate::core::cursor::context(source, cursor, crate::core::Dialect::Plan9Port)
    }

    fn path_component_edit(&self, source: &str, cursor: usize) -> Option<(Range<usize>, String)> {
        crate::core::cursor::path_component_edit(
            source,
            cursor,
            crate::core::Dialect::Plan9Port,
            true,
        )
    }

    fn abbreviation(&self, _source: &str, _cursor: usize) -> Option<(Range<usize>, String)> {
        None
    }

    fn suggestion(&self, _prefix: &str) -> Option<&str> {
        None
    }
}

pub trait BindingHooks {
    fn bindings(&self) -> Option<&RefCell<Bindings>> {
        None
    }

    fn editing_map(&mut self, _map: BindingMap) {}

    fn chord_timeout(&self) -> Duration {
        DEFAULT_CHORD_TIMEOUT
    }

    fn prefix_hints(&self) -> bool {
        true
    }

    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
        match words {
            [editor, action] if editor == "editor" => EditorAction::parse(action),
            _ => None,
        }
    }

    fn run_binding(
        &mut self,
        _state: Option<&mut State>,
        _words: &[OsString],
        _map: BindingMap,
    ) -> io::Result<BindingRun> {
        Ok(BindingRun::default())
    }
}

pub trait SessionHooks {
    fn refresh_preferences(&mut self) -> bool {
        false
    }

    fn active_keymap(&self) -> Option<Keymap> {
        None
    }

    fn history_fzf(&mut self, _query: &str) -> io::Result<Option<String>> {
        Ok(None)
    }

    fn edit_buffer(&mut self, _source: &str, _cursor: usize) -> io::Result<Option<String>> {
        Ok(None)
    }

    fn inspect_through_cursor(&mut self, _state: &mut State) -> io::Result<()> {
        Ok(())
    }

    fn help_at_cursor(&mut self, _source: &str, _cursor: usize) -> io::Result<()> {
        Ok(())
    }

    fn browse_help(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn browse_preferences(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn navigate_directory(&mut self, _older: bool) -> io::Result<bool> {
        Ok(false)
    }

    fn watch_fds(&self) -> Vec<RawFd> {
        Vec::new()
    }

    /// Invoke watched-FD callbacks strictly between keystrokes. Returns true if
    /// the prompt should be refreshed in place.
    fn handle_watch_events(&mut self, _state: &mut State, _events: &[WatchEvent]) -> bool {
        false
    }

    /// Invoke any registered job-completion callback for finished/stopped job notices.
    /// Returns true if the prompt should be refreshed in place.
    fn handle_job_notices(&mut self, _state: &mut State, _notices: &[String]) -> bool {
        false
    }

    fn take_redraw_request(&mut self) -> bool {
        false
    }
}

pub trait Hooks:
    PromptHooks + MenuHooks + CompletionHooks + EditingHooks + BindingHooks + SessionHooks
{
}

impl<T> Hooks for T where
    T: PromptHooks + MenuHooks + CompletionHooks + EditingHooks + BindingHooks + SessionHooks
{
}
