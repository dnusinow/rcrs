use super::capture::Capture;
use super::prompt_program::{Appearance, Evaluation, Input as PromptInput};
use rcrs::core::Shell;
use rcrs::editor::{Prompt, render_prompt, terminal_viewport};
use rcrs::themes::{
    ColorCapability, FunctionRequest, PromptContext, Slot, Theme, ansi, display_text,
};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::time::Duration;

#[derive(Default)]
pub(super) struct PromptHost {
    captures: HashMap<FunctionRequest, Capture>,
    results: HashMap<FunctionRequest, Vec<u8>>,
    program: Evaluation,
}

impl PromptHost {
    pub(super) fn reset(&mut self) {
        self.captures.clear();
        self.results.clear();
        self.program = Evaluation::default();
    }

    pub(super) fn clear_captures(&mut self) {
        self.captures.clear();
        self.results.clear();
    }

    pub(super) fn render_slot(
        &mut self,
        shell: &mut Shell,
        theme: &Theme,
        slot: Slot,
        context: &PromptContext,
        status_words: &[OsString],
        appearance: Appearance,
    ) -> String {
        for request in theme.requests(slot, context) {
            if !self.results.contains_key(&request) && !self.captures.contains_key(&request) {
                match Capture::start(shell, &request, context.status, status_words) {
                    Ok(capture) => {
                        self.captures.insert(request, capture);
                    }
                    Err(_) => {
                        self.results.insert(request, Vec::new());
                    }
                }
            }
        }
        self.captures.retain(|request, capture| {
            if let Some(output) = capture.poll() {
                self.results
                    .insert(request.clone(), output.unwrap_or_default());
                false
            } else {
                true
            }
        });
        let runs = theme.render(slot, context, &self.results);
        ansi(&runs, appearance.color, appearance.no_color)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prompt(
        &mut self,
        shell: &mut Shell,
        theme: &Theme,
        continuation: bool,
        context: &PromptContext,
        status_words: &[OsString],
        appearance: Appearance,
        viewport: (usize, usize),
    ) -> Prompt {
        self.program.refresh(
            shell,
            theme,
            PromptInput {
                context,
                status_words,
                appearance,
                viewport,
                preview: false,
            },
        );
        if continuation {
            let left = self.render_slot(
                shell,
                theme,
                Slot::Continuation,
                context,
                status_words,
                appearance,
            );
            appearance.prompt(self.program.result.as_ref(), left, String::new())
        } else {
            let left = self.render_slot(
                shell,
                theme,
                Slot::Primary,
                context,
                status_words,
                appearance,
            );
            let right =
                self.render_slot(shell, theme, Slot::Right, context, status_words, appearance);
            appearance.prompt(self.program.result.as_ref(), left, right)
        }
    }

    pub(super) fn redraw_primary(
        &mut self,
        shell: &mut Shell,
        theme: &Theme,
        context: &PromptContext,
        status_words: &[OsString],
        appearance: Appearance,
    ) -> Option<(String, String)> {
        if !shell.structured_data() || theme.prompt_function().is_none() {
            return None;
        }
        Some((
            self.render_slot(
                shell,
                theme,
                Slot::Primary,
                context,
                status_words,
                appearance,
            ),
            self.render_slot(shell, theme, Slot::Right, context, status_words, appearance),
        ))
    }
}

pub(super) fn preview_theme(
    shell: &mut Shell,
    name: &str,
    theme: &Theme,
    duration: Option<Duration>,
    color: ColorCapability,
    no_color: bool,
) -> i32 {
    let mut context = super::prompt_context(shell, shell.status(), duration);
    context.mode = super::configured_editor_mode(shell);
    let viewport = terminal_viewport();
    let appearance = Appearance::new(shell, color, no_color);
    let status_words = shell.variable(b"status").unwrap_or_default();
    let input = || PromptInput {
        context: &context,
        status_words: &status_words,
        appearance,
        viewport,
        preview: true,
    };
    let mut program = Evaluation::default();
    program.refresh(shell, theme, input());
    while program.pending() {
        std::thread::sleep(Duration::from_millis(5));
        program.refresh(shell, theme, input());
    }
    let mut failed = false;
    if let Some(error) = &program.error {
        eprintln!("theme: {name}: {}", display_text(error.as_bytes()));
        failed = true;
    }

    let slots = [
        ("primary", Slot::Primary),
        ("continuation", Slot::Continuation),
        ("right", Slot::Right),
    ];
    let result = program.result.as_ref();
    let fallback_slots = slots
        .iter()
        .map(|&(_, slot)| slot)
        .filter(|&slot| !result.is_some_and(|value| value.overrides(slot)))
        .collect::<Vec<_>>();
    let requests: HashSet<_> = fallback_slots
        .into_iter()
        .flat_map(|slot| theme.requests(slot, &context))
        .collect();
    let mut captures = HashMap::new();
    let mut results = HashMap::new();
    for request in requests {
        match Capture::start(shell, &request, context.status, &status_words) {
            Ok(capture) => {
                captures.insert(request, capture);
            }
            Err(error) => {
                eprintln!("theme: {:?}: {error}", request.name);
                failed = true;
            }
        }
    }
    while !captures.is_empty() {
        captures.retain(|request, capture| match capture.poll() {
            Some(Ok(output)) => {
                results.insert(request.clone(), output);
                false
            }
            Some(Err(error)) => {
                eprintln!("theme: {:?}: {error}", request.name);
                failed = true;
                false
            }
            None => true,
        });
        if !captures.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    let fallback = |slot| ansi(&theme.render(slot, &context, &results), color, no_color);
    if result.is_some() {
        let prompt = appearance.prompt(result, fallback(Slot::Primary), fallback(Slot::Right));
        println!("primary: {}", render_prompt(&prompt, viewport.0).join("\n"));
        println!(
            "continuation: {}",
            appearance
                .slot(result, Slot::Continuation)
                .unwrap_or_else(|| fallback(Slot::Continuation))
        );
    } else {
        for (label, slot) in slots {
            println!("{label}: {}", fallback(slot));
        }
    }
    i32::from(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcrs::core::Dialect;
    use rcrs::themes::{PromptResult, ThemeManager};

    fn sample_request() -> FunctionRequest {
        FunctionRequest {
            name: OsString::from("prompt_segment"),
            args: Vec::new(),
        }
    }

    #[test]
    fn reset_clears_captures_results_and_program() {
        let mut host = PromptHost::default();
        host.results.insert(sample_request(), b"cached".to_vec());
        host.program.result = Some(PromptResult::default());

        host.reset();

        assert!(host.results.is_empty());
        assert!(host.captures.is_empty());
        assert!(host.program.result.is_none());
    }

    #[test]
    fn clear_captures_preserves_program_state() {
        let mut host = PromptHost::default();
        host.results.insert(sample_request(), b"cached".to_vec());
        host.program.result = Some(PromptResult::default());

        host.clear_captures();

        assert!(host.results.is_empty());
        assert!(host.captures.is_empty());
        assert!(host.program.result.is_some());
    }

    #[test]
    fn redraw_primary_requires_structured_data_and_prompt_function() {
        let mut manager = ThemeManager::new();
        manager
            .command(&[
                "define".into(),
                "plain".into(),
                "--".into(),
                "segment".into(),
                "primary".into(),
                "text".into(),
                "value".into(),
                "ok> ".into(),
            ])
            .unwrap();
        manager
            .command(&[
                "define".into(),
                "prog".into(),
                "--".into(),
                "prompt".into(),
                "my_prompt".into(),
            ])
            .unwrap();
        let plain = manager.get("plain").unwrap().clone();
        let prog = manager.get("prog").unwrap().clone();

        let context = PromptContext::default();
        let appearance = Appearance {
            color: ColorCapability::Plain,
            no_color: true,
            powerline: false,
        };
        let mut host = PromptHost::default();

        let mut classic = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        assert!(
            host.redraw_primary(&mut classic, &prog, &context, &[], appearance)
                .is_none()
        );

        let mut native = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        native.set_structured_data(true);
        assert!(
            host.redraw_primary(&mut native, &plain, &context, &[], appearance)
                .is_none()
        );
        assert!(
            host.redraw_primary(&mut native, &prog, &context, &[], appearance)
                .is_some()
        );
    }
}
