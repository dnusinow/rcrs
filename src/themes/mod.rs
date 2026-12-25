use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod style;
pub use style::{ColorCapability, Style, ansi};
mod git;
pub use git::git_branch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Primary,
    Continuation,
    Right,
}

impl Slot {
    fn parse(word: &OsStr) -> Result<Self, String> {
        match word.to_str() {
            Some("primary") => Ok(Self::Primary),
            Some("continuation") => Ok(Self::Continuation),
            Some("right") => Ok(Self::Right),
            _ => Err(format!("unknown slot {:?}", word)),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FunctionRequest {
    pub name: OsString,
    pub args: Vec<OsString>,
}

#[derive(Clone, Debug, Default)]
pub struct PromptContext {
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub user: Option<OsString>,
    pub host: Option<OsString>,
    pub status: i32,
    pub failed: bool,
    pub duration: Option<Duration>,
    pub mode: Option<EditorMode>,
    pub jobs: usize,
    pub stopped_jobs: usize,
    pub git: Option<Vec<u8>>,
    pub primary: OsString,
    pub continuation: OsString,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorMode {
    Insert,
    Normal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StyledRun {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PromptNode {
    Text(StyledRun),
    LineBreak,
    Fill { glyph: String, style: Style },
    Separator { glyph: String, fallback: String },
}

#[derive(Clone, Debug)]
enum Kind {
    Text(OsString),
    LineBreak,
    RcPrompt,
    Cwd {
        home_abbrev: bool,
        components: Option<usize>,
    },
    User,
    Host {
        full: bool,
    },
    Status,
    Duration {
        minimum: Duration,
    },
    Mode,
    Jobs,
    StoppedJobs,
    Git,
    Function(FunctionRequest),
}

#[derive(Clone, Copy, Debug, Default)]
enum Predicate {
    #[default]
    Always,
    Failure,
    Vi,
    Jobs,
    Git,
}

impl Predicate {
    fn matches(self, context: &PromptContext) -> bool {
        match self {
            Self::Always => true,
            Self::Failure => context.failed,
            Self::Vi => context.mode.is_some(),
            Self::Jobs => context.jobs > 0,
            Self::Git => context.git.is_some(),
        }
    }
}

#[derive(Clone, Debug)]
struct Segment {
    kind: Kind,
    style: Option<String>,
    when: Predicate,
    prefix: OsString,
    suffix: OsString,
}

impl Segment {
    fn rc_prompt() -> Self {
        Self {
            kind: Kind::RcPrompt,
            style: None,
            when: Predicate::Always,
            prefix: OsString::new(),
            suffix: OsString::new(),
        }
    }

    fn value(
        &self,
        slot: Slot,
        context: &PromptContext,
        results: &HashMap<FunctionRequest, Vec<u8>>,
    ) -> Vec<u8> {
        match &self.kind {
            Kind::Text(text) => text.as_bytes().to_vec(),
            Kind::RcPrompt => match slot {
                Slot::Primary => context.primary.as_bytes().to_vec(),
                Slot::Continuation => context.continuation.as_bytes().to_vec(),
                Slot::Right => Vec::new(),
            },
            Kind::Cwd {
                home_abbrev,
                components,
            } => cwd_display(
                &context.cwd,
                context.home.as_deref().filter(|_| *home_abbrev),
                *components,
            ),
            Kind::User => context
                .user
                .as_ref()
                .map_or_else(Vec::new, |value| value.as_bytes().to_vec()),
            Kind::Host { full } => context.host.as_ref().map_or_else(Vec::new, |value| {
                let bytes = value.as_bytes();
                if *full {
                    bytes.to_vec()
                } else {
                    bytes
                        .split(|byte| *byte == b'.')
                        .next()
                        .unwrap_or_default()
                        .to_vec()
                }
            }),
            Kind::Status => context.status.to_string().into_bytes(),
            Kind::Duration { minimum } => context
                .duration
                .filter(|duration| duration >= minimum)
                .map_or_else(Vec::new, duration_display),
            Kind::Jobs if context.jobs > 0 => context.jobs.to_string().into_bytes(),
            Kind::StoppedJobs if context.stopped_jobs > 0 => {
                context.stopped_jobs.to_string().into_bytes()
            }
            Kind::Jobs | Kind::StoppedJobs | Kind::LineBreak => Vec::new(),
            Kind::Mode => match context.mode {
                Some(EditorMode::Insert) => b"INSERT".to_vec(),
                Some(EditorMode::Normal) => b"NORMAL".to_vec(),
                None => Vec::new(),
            },
            Kind::Git => context.git.clone().unwrap_or_default(),
            Kind::Function(request) => results.get(request).map_or_else(Vec::new, |output| {
                output.strip_suffix(b"\n").unwrap_or(output).to_vec()
            }),
        }
    }
}

fn duration_display(duration: Duration) -> Vec<u8> {
    let seconds = duration.as_secs();
    if seconds >= 3600 {
        format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60)
    } else if seconds >= 60 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else if seconds == 0 {
        format!("{}ms", duration.subsec_millis())
    } else {
        let tenths = duration.subsec_millis() / 100;
        if tenths == 0 {
            format!("{seconds}s")
        } else {
            format!("{seconds}.{tenths}s")
        }
    }
    .into_bytes()
}

fn cwd_display(cwd: &Path, home: Option<&Path>, limit: Option<usize>) -> Vec<u8> {
    let (head, path) = match home.and_then(|home| cwd.strip_prefix(home).ok()) {
        Some(rest) => (b"~".as_slice(), rest),
        None => (b"".as_slice(), cwd),
    };
    let parts: Vec<_> = path
        .components()
        .filter_map(|part| match part {
            std::path::Component::RootDir => None,
            _ => Some(part.as_os_str().as_bytes()),
        })
        .collect();
    if let Some(limit) = limit.filter(|limit| parts.len() > *limit) {
        let mut output = "…/".as_bytes().to_vec();
        output.extend(parts[parts.len() - limit..].join(&b'/'));
        return output;
    }
    if head.is_empty() {
        return cwd.as_os_str().as_bytes().to_vec();
    }
    let mut output = head.to_vec();
    if !path.as_os_str().is_empty() {
        output.push(b'/');
        output.extend(path.as_os_str().as_bytes());
    }
    output
}

pub use crate::core::display_text;

#[derive(Clone, Debug, Default)]
pub struct Theme {
    slots: [Option<Vec<Segment>>; 3],
    styles: BTreeMap<String, Style>,
    roles: BTreeMap<String, String>,
    legacy: bool,
    prompt: Option<FunctionRequest>,
    starship: bool,
}

impl Theme {
    pub fn uses_starship(&self) -> bool {
        self.starship
    }

    pub fn prompt_function(&self) -> Option<&FunctionRequest> {
        self.prompt.as_ref()
    }
    pub fn is_legacy(&self) -> bool {
        self.legacy
    }

    pub fn role(&self, role: &str) -> Option<&Style> {
        self.roles.get(role).and_then(|name| self.styles.get(name))
    }

    pub fn needs_git(&self) -> bool {
        [Slot::Primary, Slot::Continuation, Slot::Right]
            .into_iter()
            .any(|slot| self.slot_needs_git(slot))
    }

    pub fn slot_needs_git(&self, slot: Slot) -> bool {
        self.slots[slot as usize].iter().flatten().any(|segment| {
            matches!(segment.kind, Kind::Git) || matches!(segment.when, Predicate::Git)
        })
    }

    pub fn requests(&self, slot: Slot, context: &PromptContext) -> Vec<FunctionRequest> {
        let mut seen = HashSet::new();
        self.slots[slot as usize]
            .iter()
            .flatten()
            .filter_map(|segment| match &segment.kind {
                Kind::Function(request)
                    if segment.when.matches(context) && seen.insert(request) =>
                {
                    Some(request.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub fn render(
        &self,
        slot: Slot,
        context: &PromptContext,
        results: &HashMap<FunctionRequest, Vec<u8>>,
    ) -> Vec<StyledRun> {
        let fallback = [Segment::rc_prompt()];
        let segments = self.slots[slot as usize].as_deref().unwrap_or(match slot {
            Slot::Right => &[],
            _ => &fallback,
        });
        segments
            .iter()
            .filter(|segment| segment.when.matches(context))
            .filter_map(|segment| {
                if matches!(segment.kind, Kind::LineBreak) {
                    return Some(StyledRun {
                        text: "\n".into(),
                        style: Style::default(),
                    });
                }
                let value = segment.value(slot, context, results);
                if value.is_empty() {
                    return None;
                }
                let text = if self.legacy {
                    String::from_utf8_lossy(&value).into_owned()
                } else {
                    let mut text = display_text(segment.prefix.as_bytes());
                    text.push_str(&display_text(&value));
                    text.push_str(&display_text(segment.suffix.as_bytes()));
                    text
                };
                let style = segment
                    .style
                    .as_ref()
                    .and_then(|name| self.styles.get(name))
                    .cloned()
                    .unwrap_or_default();
                Some(StyledRun { text, style })
            })
            .collect()
    }
}

mod catalog;
pub use catalog::BUNDLED_PROMPT_PROGRAMS;
mod program;
pub use program::{PromptResult, external_prompt_nodes};
mod schema;
use schema::{apply_edit, apply_records, check_name};

#[derive(Debug, PartialEq, Eq)]
pub enum ThemeAction {
    None,
    Context,
    List(Vec<String>),
    Browse(Vec<String>),
    Preview(String),
    Licenses(&'static str),
}

#[derive(Clone)]
pub struct ThemeManager {
    active: String,
    generation: u64,
    themes: BTreeMap<String, Theme>,
}

impl Default for ThemeManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemeManager {
    pub fn new() -> Self {
        let mut workbench = Theme::default();
        let records: &[&[&str]] = &[
            &["style", "directory", "fg", "cyan", "attr", "bold"],
            &["style", "error", "fg", "bright-red"],
            &["style", "muted", "attr", "dim"],
            &["style", "branch", "fg", "magenta"],
            &[
                "segment", "primary", "mode", "prefix", "[", "suffix", "] ", "style", "muted",
            ],
            &[
                "segment",
                "primary",
                "cwd",
                "components",
                "3",
                "style",
                "directory",
            ],
            &[
                "segment", "primary", "git", "prefix", " git:", "style", "branch",
            ],
            &[
                "segment", "primary", "status", "when", "failure", "prefix", " !", "style", "error",
            ],
            &[
                "segment", "primary", "duration", "prefix", " ", "style", "muted",
            ],
            &[
                "segment",
                "primary",
                "stopped_jobs",
                "prefix",
                " [",
                "suffix",
                " stopped]",
                "style",
                "muted",
            ],
            &["segment", "primary", "rc_prompt", "prefix", " "],
            &[
                "segment",
                "continuation",
                "text",
                "value",
                "… ",
                "style",
                "muted",
            ],
        ];
        let words: Vec<_> = records
            .iter()
            .flat_map(|record| std::iter::once("--").chain(record.iter().copied()))
            .map(OsString::from)
            .collect();
        apply_records(&mut workbench, &words).expect("built-in workbench definition");
        Self {
            active: "rc".into(),
            generation: 0,
            themes: BTreeMap::from([
                (
                    "rc".into(),
                    Theme {
                        legacy: true,
                        ..Theme::default()
                    },
                ),
                (
                    "starship".into(),
                    Theme {
                        starship: true,
                        ..workbench.clone()
                    },
                ),
                ("workbench".into(), workbench),
            ]),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn active_name(&self) -> &str {
        &self.active
    }
    pub fn active(&self) -> &Theme {
        &self.themes[&self.active]
    }
    pub fn get(&self, name: &str) -> Option<&Theme> {
        self.themes.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.themes.keys().map(String::as_str)
    }

    pub fn valid_name(name: &str) -> bool {
        check_name(OsStr::new(name)).is_ok()
    }

    pub fn select(&mut self, name: &str) -> Result<(), String> {
        if !self.themes.contains_key(name) {
            return Err(format!("unknown theme {name}"));
        }
        self.active = name.into();
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }

    /// Register the bundled layouts before loading any user configuration.
    pub fn load_bundled(&mut self) -> Result<(), String> {
        for (name, theme) in catalog::load()? {
            self.themes.entry(name).or_insert(theme);
        }
        Ok(())
    }

    pub fn define_value(
        &mut self,
        name: &OsStr,
        layout: &crate::data::Value,
    ) -> Result<(), String> {
        let name = check_name(name)?;
        if matches!(name, "rc" | "workbench" | "starship") {
            return Err(format!("theme {name} is built in"));
        }
        let mut theme = Theme::default();
        schema::apply_structured(&mut theme, layout)
            .map_err(|error| format!("theme {name}: {error}"))?;
        self.install(name, theme);
        Ok(())
    }

    fn install(&mut self, name: &str, theme: Theme) {
        self.themes.insert(name.into(), theme);
        if name == self.active {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn command(&mut self, args: &[OsString]) -> Result<ThemeAction, String> {
        let Some(command) = args.first().and_then(|word| word.to_str()) else {
            return Err("theme expects a subcommand".into());
        };
        if command == "list" && args.len() == 1 {
            return Ok(ThemeAction::List(self.themes.keys().cloned().collect()));
        }
        if command == "context" {
            if args.len() != 1 {
                return Err("theme context takes no arguments".into());
            }
            return Ok(ThemeAction::Context);
        }
        if command == "browse" {
            if args.len() != 1 {
                return Err("theme browse takes no arguments".into());
            }
            return Ok(ThemeAction::Browse(self.themes.keys().cloned().collect()));
        }
        if command == "licenses" {
            if args.len() != 1 {
                return Err("theme licenses takes no arguments".into());
            }
            return Ok(ThemeAction::Licenses(catalog::LICENSES));
        }
        let name = args
            .get(1)
            .ok_or_else(|| format!("theme {command} expects a name"))?;
        let name = check_name(name)?;
        if matches!(command, "use" | "preview") {
            if args.len() != 2 {
                return Err(format!("theme {command} expects one name"));
            }
            if !self.themes.contains_key(name) {
                return Err(format!("unknown theme {name}"));
            }
            if command == "preview" {
                return Ok(ThemeAction::Preview(name.into()));
            }
            self.select(name)?;
            return Ok(ThemeAction::None);
        }
        if matches!(name, "rc" | "workbench" | "starship") {
            return Err(format!("theme {name} is built in"));
        }

        let theme = if command == "define" {
            let mut theme = Theme::default();
            apply_records(&mut theme, &args[2..])
                .map_err(|error| format!("theme {name}: {error}"))?;
            theme
        } else {
            let mut theme = self
                .themes
                .get(name)
                .ok_or_else(|| format!("unknown theme {name}"))?
                .clone();
            apply_edit(&mut theme, command, &args[2..])
                .map_err(|error| format!("theme {name}: {error}"))?;
            theme
        };
        self.install(name, theme);
        Ok(ThemeAction::None)
    }
}
