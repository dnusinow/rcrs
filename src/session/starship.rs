use super::{Capture, prompt_program::Input};
use rcrs::core::Shell;
use rcrs::editor::PromptNode;
use rcrs::themes::{EditorMode, PromptResult, external_prompt_nodes};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

pub(super) struct Render {
    captures: [Option<Capture>; 3],
    slots: [Option<Vec<PromptNode>>; 3],
}

impl Render {
    pub fn start(shell: &mut Shell, input: &Input<'_>) -> Option<Self> {
        let binary = shell.command_paths(b"starship").next()?;
        let context = input.context;
        let keymap = match context.mode {
            Some(EditorMode::Normal) => "vicmd",
            _ => "viins",
        };
        let environment: Vec<_> = shell
            .variables()
            .filter_map(|name| match shell.variable(name)?.as_slice() {
                [value]
                    if !name.contains(&0)
                        && !name.contains(&b'=')
                        && !value.as_bytes().contains(&0) =>
                {
                    Some((OsStr::from_bytes(name).to_owned(), value.clone()))
                }
                _ => None,
            })
            .collect();
        let captures = [None, Some("--right"), Some("--continuation")].map(|slot| {
            let mut command = Command::new(&binary);
            command
                .env_clear()
                .envs(environment.iter().map(|(name, value)| (name, value)))
                // Shell-specific wrappers would be counted as prompt text.
                .env_remove("STARSHIP_SHELL")
                .arg("prompt")
                .args(slot)
                .args(["--status", &context.status.to_string()])
                .args(["--jobs", &context.jobs.to_string()])
                .args(["--terminal-width", &input.viewport.0.to_string()])
                .args(["--keymap", keymap]);
            // This subprocess renders rcrs's prompt. Give it the selected
            // color policy without changing the environment of shell commands.
            if input.appearance.no_color {
                command.env("NO_COLOR", "1");
            } else {
                command.env_remove("NO_COLOR");
                if input.appearance.color == rcrs::themes::ColorCapability::TrueColor {
                    command.env("COLORTERM", "truecolor");
                }
            }
            if let Some(duration) = context.duration {
                command.args(["--cmd-duration", &duration.as_millis().to_string()]);
            }
            Capture::start_command(shell, command, context.status, input.status_words).ok()
        });
        Some(Self {
            captures,
            slots: Default::default(),
        })
    }

    pub fn poll(&mut self) -> Option<Option<PromptResult>> {
        for (capture, slot) in self.captures.iter_mut().zip(&mut self.slots) {
            if let Some(result) = capture.as_mut().and_then(Capture::poll) {
                *capture = None;
                *slot = result.ok().map(|output| external_prompt_nodes(&output));
            }
        }
        if self.captures.iter().any(Option::is_some) {
            return None;
        }
        let [primary, right, continuation] = std::mem::take(&mut self.slots);
        Some(
            primary
                .filter(|nodes| !nodes.is_empty())
                .map(|primary| PromptResult {
                    primary: Some(primary),
                    right,
                    continuation: continuation.filter(|nodes| !nodes.is_empty()),
                    ..PromptResult::default()
                }),
        )
    }
}
