use super::{Capture, starship};
use rcrs::core::Shell;
use rcrs::data::Value;
use rcrs::editor::{Prompt, PromptLayout, render_prompt_nodes};
use rcrs::themes::{ColorCapability, EditorMode, PromptContext, PromptResult, Slot, Theme};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Appearance {
    pub color: ColorCapability,
    pub no_color: bool,
    pub powerline: bool,
}

impl Appearance {
    pub fn new(shell: &Shell, color: ColorCapability, no_color: bool) -> Self {
        let powerline = shell
            .variable(b"rcrs_prompt_glyphs")
            .is_some_and(|value| value == ["powerline"]);
        Self {
            color,
            no_color,
            powerline,
        }
    }

    pub fn prompt(self, result: Option<&PromptResult>, left: String, right: String) -> Prompt {
        Prompt {
            left,
            right,
            layout: result.map(|result| PromptLayout {
                primary: result.primary.clone(),
                right: result.right.clone(),
                continuation: self.slot(Some(result), Slot::Continuation),
                right_line: result.right_line,
                color: self.color,
                no_color: self.no_color,
                powerline: self.powerline,
            }),
        }
    }

    pub fn slot(self, result: Option<&PromptResult>, slot: Slot) -> Option<String> {
        let result = result?;
        let nodes = match slot {
            Slot::Primary => &result.primary,
            Slot::Right => &result.right,
            Slot::Continuation => &result.continuation,
        };
        nodes
            .as_ref()
            .map(|nodes| render_prompt_nodes(nodes, self.color, self.no_color, self.powerline))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Snapshot {
    viewport: (usize, usize),
    mode: Option<EditorMode>,
    jobs: usize,
    stopped: usize,
}

#[derive(Default)]
pub(super) struct Evaluation {
    snapshot: Option<Snapshot>,
    resize_until: Option<Instant>,
    capture: Option<Capture>,
    external: Option<starship::Render>,
    pub result: Option<PromptResult>,
    pub error: Option<String>,
}

pub(super) struct Input<'a> {
    pub context: &'a PromptContext,
    pub status_words: &'a [OsString],
    pub appearance: Appearance,
    pub viewport: (usize, usize),
    pub preview: bool,
}

impl Evaluation {
    pub fn refresh(&mut self, shell: &mut Shell, theme: &Theme, input: Input<'_>) {
        if !theme.uses_starship() && (!shell.structured_data() || theme.prompt_function().is_none())
        {
            return;
        }
        let next = Snapshot {
            viewport: input.viewport,
            mode: input.context.mode,
            jobs: input.context.jobs,
            stopped: input.context.stopped_jobs,
        };
        if self.snapshot != Some(next) {
            self.capture = None;
            self.external = None;
            self.error = None;
            self.resize_until = self.snapshot.and_then(|previous| {
                (previous.viewport != next.viewport)
                    .then(|| Instant::now() + Duration::from_millis(75))
            });
            self.snapshot = Some(next);
            if self.resize_until.is_none() {
                self.result = None;
                self.start(shell, theme, input);
            }
        } else if self
            .resize_until
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.resize_until = None;
            self.start(shell, theme, input);
        }

        if let Some(result) = self.external.as_mut().and_then(starship::Render::poll) {
            self.external = None;
            self.result = result;
        }

        if let Some(result) = self.capture.as_mut().and_then(Capture::poll_prompt) {
            self.capture = None;
            match result
                .map_err(|error| error.to_string())
                .and_then(|value| theme.decode_prompt(&value))
            {
                Ok(result) => self.result = Some(result),
                Err(error) => {
                    self.result = None;
                    self.error = Some(error);
                }
            }
        }
    }

    pub fn pending(&self) -> bool {
        self.capture.is_some() || self.external.is_some() || self.resize_until.is_some()
    }

    fn start(&mut self, shell: &mut Shell, theme: &Theme, input: Input<'_>) {
        if theme.uses_starship() {
            self.external = starship::Render::start(shell, &input);
            if self.external.is_none() {
                self.result = None;
            }
            return;
        }
        let request = theme.prompt_function().expect("registered prompt function");
        match Capture::start_prompt(
            shell,
            request,
            input.context.status,
            input.status_words,
            input.value(),
        ) {
            Ok(capture) => self.capture = Some(capture),
            Err(error) => {
                self.result = None;
                self.error = Some(error.to_string());
            }
        }
    }
}

impl Input<'_> {
    pub(super) fn value(&self) -> Value {
        fn dict<const N: usize>(values: [(&str, Value); N]) -> Value {
            Value::Dict(
                values
                    .into_iter()
                    .map(|(key, value)| (key.into(), value))
                    .collect(),
            )
        }
        fn number(value: impl ToString) -> Value {
            Value::Number(value.to_string())
        }
        fn word(value: &OsStr) -> Value {
            match value.to_str() {
                Some(word) => Value::String(word.to_owned()),
                None => Value::Bytes(value.as_bytes().to_vec()),
            }
        }
        fn optional(value: Option<&OsStr>) -> Value {
            value.map_or(Value::Null, word)
        }
        let context = self.context;
        let mode = match context.mode {
            None => "emacs",
            Some(EditorMode::Insert) => "vi-insert",
            Some(EditorMode::Normal) => "vi-normal",
        };
        let color = match (self.appearance.color, self.appearance.no_color) {
            (ColorCapability::Plain, _) | (_, true) => "none",
            (ColorCapability::Ansi16, false) => "ansi16",
            (ColorCapability::Indexed256, false) => "ansi256",
            (ColorCapability::TrueColor, false) => "truecolor",
        };
        let glyphs = if self.appearance.powerline {
            "powerline"
        } else {
            "plain"
        };
        dict([
            ("cwd", word(context.cwd.as_os_str())),
            (
                "home",
                optional(context.home.as_ref().map(|path| path.as_os_str())),
            ),
            ("user", optional(context.user.as_deref())),
            ("host", optional(context.host.as_deref())),
            (
                "git_branch",
                optional(context.git.as_deref().map(OsStr::from_bytes)),
            ),
            (
                "status",
                dict([
                    ("code", number(context.status)),
                    ("failed", Value::Bool(context.failed)),
                    (
                        "words",
                        Value::Vector(self.status_words.iter().map(|arg| word(arg)).collect()),
                    ),
                ]),
            ),
            (
                "duration_ms",
                context
                    .duration
                    .map_or(Value::Null, |duration| number(duration.as_millis())),
            ),
            (
                "jobs",
                dict([
                    ("active", number(context.jobs)),
                    ("stopped", number(context.stopped_jobs)),
                ]),
            ),
            ("mode", Value::String(mode.into())),
            ("columns", number(self.viewport.0)),
            ("rows", number(self.viewport.1)),
            ("preview", Value::Bool(self.preview)),
            ("color", Value::String(color.into())),
            ("glyphs", Value::String(glyphs.into())),
        ])
    }
}
