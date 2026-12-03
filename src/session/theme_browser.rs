use super::{Capture, prompt_context};
use rcrs::core::Shell;
use rcrs::editor::{Prompt, ThemePreview, browse_themes};
use rcrs::themes::{
    ColorCapability, EditorMode, GitPoll, GitRequest, GitWorker, Slot, ThemeManager, ansi,
};
use std::collections::{HashMap, HashSet};
use std::io;
use std::time::Duration;

pub(super) fn choose(
    shell: &mut Shell,
    themes: &ThemeManager,
    names: &[String],
    duration: Option<Duration>,
    color: ColorCapability,
    no_color: bool,
) -> io::Result<Option<usize>> {
    let active = names
        .iter()
        .position(|name| name == themes.active_name())
        .unwrap_or(0);
    let mut context = prompt_context(shell, shell.status(), duration);
    if shell
        .variable(b"rcrs_keymap")
        .is_some_and(|keymap| keymap == ["vi"])
    {
        context.mode = Some(EditorMode::Insert);
    }
    let status_words = shell.variable(b"status").unwrap_or_default();
    let mut git = GitWorker::new();
    let mut git_started = false;
    let mut captures = HashMap::new();
    let mut results = HashMap::new();
    let mut previous = None;

    browse_themes(names, active, |index| {
        let git_ready = match git.poll() {
            GitPoll::Ready(_, data) => {
                context.git = data;
                true
            }
            _ => false,
        };
        let Some(index) = index else {
            previous = None;
            captures.clear();
            return None;
        };
        let theme = themes.get(&names[index]).expect("registered theme");
        if theme.needs_git() && !git_started {
            git_started = true;
            git.start(GitRequest {
                cwd: context.cwd.clone(),
                theme_generation: themes.generation(),
                prompt_generation: 0,
            });
        }
        if git_ready || previous != Some(index) {
            previous = Some(index);
            let requests: HashSet<_> = [Slot::Primary, Slot::Continuation, Slot::Right]
                .into_iter()
                .flat_map(|slot| theme.requests(slot, &context))
                .collect();
            captures.retain(|request, _| requests.contains(request));
            for request in requests {
                if results.contains_key(&request) || captures.contains_key(&request) {
                    continue;
                }
                match Capture::start(shell, &request, context.status, &status_words) {
                    Ok(capture) => {
                        captures.insert(request, capture);
                    }
                    Err(_) => {
                        results.insert(request, Vec::new());
                    }
                }
            }
        }
        captures.retain(|request, capture| match capture.poll() {
            Some(output) => {
                results.insert(request.clone(), output.unwrap_or_default());
                false
            }
            None => true,
        });
        let layout = |slot| ansi(&theme.render(slot, &context, &results), color, no_color);
        Some(ThemePreview {
            prompt: Prompt {
                left: layout(Slot::Primary),
                right: layout(Slot::Right),
            },
            continuation: layout(Slot::Continuation),
        })
    })
}
