mod catalog;

use self::catalog::Doc;
use rcrs::core::Shell;
use rcrs::data::Value;
use rcrs::editor::{HelpTopic, browse_help};
use rcrs::themes::display_text;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, IsTerminal};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(crate) fn builtin_names(shell: &Shell, interactive: bool) -> Vec<OsString> {
    catalog::commands(shell, interactive)
        .map(|doc| doc.name.into())
        .collect()
}

pub(crate) fn cursor_page(
    shell: &Shell,
    command: &str,
    subcommand: Option<&str>,
) -> Option<HelpTopic> {
    let docs = catalog::commands(shell, true)
        .map(|doc| (doc.name, doc))
        .collect();
    let topic = describe(shell, OsStr::new(command), &docs)?;
    if topic.kind == "external" {
        return None;
    }
    if let Some(subcommand) = subcommand
        && let Some(subtopic) = topic.subtopics.iter().find(|entry| {
            entry
                .name
                .strip_prefix(command)
                .and_then(|rest| rest.strip_prefix(' '))
                == Some(subcommand)
        })
    {
        return Some(subtopic.page());
    }
    Some(topic.page())
}

pub(crate) fn command(shell: &mut Shell, arguments: &[OsString]) -> i32 {
    session_command(shell, arguments, false, |_, topics| {
        browse_help(topics, None)
    })
}

pub(crate) fn session_command(
    shell: &mut Shell,
    arguments: &[OsString],
    interactive: bool,
    browse: impl FnOnce(&mut Shell, &[HelpTopic]) -> io::Result<()>,
) -> i32 {
    if !shell.structured_data() {
        eprintln!("help: structured data is unavailable in rc compatibility mode");
        return 1;
    }
    match request(shell, arguments, interactive, browse) {
        Ok(Response::Topic(topic)) => {
            let display = interactive.then(|| {
                let page = topic.page();
                format!("{}\n\n{}", page.name, page.details.join("\n"))
            });
            shell.set_data_result_with_display(topic.value(), display);
            0
        }
        Ok(Response::Inventory(topics)) => {
            shell.set_data_result(Value::Vector(topics.iter().map(Topic::value).collect()));
            0
        }
        Ok(Response::Browser) if shell.exited() => shell.status(),
        Ok(Response::Browser) => 0,
        Err(error) => {
            eprintln!("help: {error}");
            1
        }
    }
}

enum Response {
    Topic(Topic),
    Inventory(Vec<Topic>),
    Browser,
}

fn request(
    shell: &mut Shell,
    args: &[OsString],
    interactive: bool,
    browse: impl FnOnce(&mut Shell, &[HelpTopic]) -> io::Result<()>,
) -> Result<Response, String> {
    let (name, subtopic) = match args {
        [] => return Err("usage: help list | help browse | help NAME [SUBTOPIC ...]".into()),
        [name] if name == "list" => {
            return Ok(Response::Inventory(inventory(shell, interactive)));
        }
        [name] if name == "browse" => {
            if shell.is_subshell()
                || !interactive
                || !io::stdin().is_terminal()
                || !io::stderr().is_terminal()
            {
                return Err("browse requires an interactive terminal".into());
            }
            let topics = inventory(shell, interactive);
            let mut pages = Vec::new();
            for topic in topics {
                pages.extend(topic.subtopics.iter().map(Topic::page));
                pages.push(topic.page());
            }
            pages.sort_by(|left, right| left.name.cmp(&right.name));
            browse(shell, &pages).map_err(|error| error.to_string())?;
            return Ok(Response::Browser);
        }
        [name, subtopic @ ..] => (name, subtopic),
    };
    if !subtopic.is_empty() {
        let label = display_text(OsStr::new(&subtopic.join(OsStr::new(" "))).as_bytes());
        let command = display_text(name.as_bytes());
        return subtopics(&command)
            .into_iter()
            .find(|topic| topic.name == format!("{command} {label}"))
            .map(Response::Topic)
            .ok_or_else(|| format!("unknown topic {command} {label}"));
    }

    let interactive_docs = catalog::commands(shell, interactive)
        .map(|doc| (doc.name, doc))
        .collect();
    describe(shell, name, &interactive_docs)
        .map(Response::Topic)
        .ok_or_else(|| format!("unknown command {}", display_text(name.as_bytes())))
}

fn inventory(shell: &Shell, interactive: bool) -> Vec<Topic> {
    let docs: BTreeMap<_, _> = catalog::commands(shell, interactive)
        .map(|doc| (doc.name, doc))
        .collect();
    let mut names: BTreeSet<_> = catalog::commands(shell, true)
        .map(|doc| OsString::from(doc.name))
        .chain(
            shell
                .functions()
                .map(|name| OsStr::from_bytes(name).to_owned()),
        )
        .collect();
    let path = shell.variable(b"path").unwrap_or_default();
    for directory in &path {
        let directory = if directory.is_empty() {
            Path::new(".")
        } else {
            Path::new(directory)
        };
        if let Ok(entries) = fs::read_dir(directory) {
            names.extend(entries.flatten().map(|entry| entry.file_name()));
        }
    }
    names
        .into_iter()
        .filter_map(|name| describe(shell, &name, &docs))
        .collect()
}

fn describe(shell: &Shell, name: &OsStr, docs: &BTreeMap<&str, Doc>) -> Option<Topic> {
    let label = display_text(name.as_bytes());
    let builtin = name.to_str().and_then(|word| docs.get(word).copied());
    let subtopics = subtopics(&label);
    let mut resolutions = Vec::new();
    if let Some(definition) = shell.function_definition(name.as_bytes()) {
        let mut entry = Topic::new(label.clone(), "function", "User-defined rc function.");
        entry.definition = Some(display_text(definition.as_bytes()));
        resolutions.push(entry);
    }
    if let Some(doc) = builtin {
        resolutions.push(Topic::from_doc(doc, None));
    }
    resolutions.extend(shell.command_paths(name.as_bytes()).map(|path| {
        let mut entry = Topic::new(label.clone(), "external", "Executable command.");
        entry.path = Some(display_text(path.as_os_str().as_bytes()));
        entry
    }));
    if builtin.is_none()
        && let Some(doc) = name.to_str().and_then(catalog::session_doc)
    {
        let mut entry = Topic::from_doc(doc, None);
        entry.available = false;
        resolutions.push(entry);
    }
    let mut resolutions = resolutions.into_iter();
    let mut topic = resolutions.next()?;
    topic.subtopics = subtopics;
    topic.shadowed = resolutions.collect();
    Some(topic)
}

fn subtopics(root: &str) -> Vec<Topic> {
    let mut entries: Vec<_> = catalog::subtopics(root)
        .map(|doc| {
            Topic::from_doc(
                doc,
                (root == "editor" && !doc.name.contains(' ')).then_some(root),
            )
        })
        .collect();
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    entries
}

struct Topic {
    name: String,
    kind: &'static str,
    summary: &'static str,
    usage: Option<String>,
    examples: &'static [&'static str],
    available: bool,
    definition: Option<String>,
    path: Option<String>,
    subtopics: Vec<Topic>,
    shadowed: Vec<Topic>,
}

impl Topic {
    fn new(name: String, kind: &'static str, summary: &'static str) -> Self {
        Self {
            name,
            kind,
            summary,
            usage: None,
            examples: &[],
            available: true,
            definition: None,
            path: None,
            subtopics: Vec::new(),
            shadowed: Vec::new(),
        }
    }

    fn from_doc(doc: Doc, prefix: Option<&str>) -> Self {
        let qualify =
            |text: &str| prefix.map_or_else(|| text.into(), |prefix| format!("{prefix} {text}"));
        Self {
            usage: Some(qualify(doc.usage)),
            examples: doc.examples,
            ..Self::new(qualify(doc.name), "builtin", doc.summary)
        }
    }

    fn value(&self) -> Value {
        let text = |value: &str| Value::String(value.into());
        let optional = |value: Option<&str>| value.map_or(Value::Null, text);
        Value::Dict(
            [
                ("name", text(&self.name)),
                ("kind", text(self.kind)),
                ("summary", text(self.summary)),
                ("usage", optional(self.usage.as_deref())),
                (
                    "examples",
                    Value::Vector(self.examples.iter().map(|example| text(example)).collect()),
                ),
                ("available", Value::Bool(self.available)),
                ("definition", optional(self.definition.as_deref())),
                ("path", optional(self.path.as_deref())),
                (
                    "subtopics",
                    Value::Vector(self.subtopics.iter().map(Self::value).collect()),
                ),
                (
                    "shadowed",
                    Value::Vector(self.shadowed.iter().map(Self::value).collect()),
                ),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
        )
    }

    fn page(&self) -> HelpTopic {
        let mut details = vec![self.summary.into()];
        if let Some(usage) = &self.usage {
            details.push(String::new());
            details.push(format!("Usage  {usage}"));
        }
        if let Some(definition) = &self.definition {
            details.push(String::new());
            details.push(definition.clone());
        }
        if let Some(path) = &self.path {
            details.push(format!("Path  {path}"));
        }
        if !self.examples.is_empty() {
            details.extend([String::new(), "Examples".into()]);
            details.extend(self.examples.iter().map(|example| format!("  {example}")));
        }
        if !self.subtopics.is_empty() {
            details.extend([String::new(), "Related topics".into()]);
            details.extend(
                self.subtopics
                    .iter()
                    .map(|topic| format!("  {}", topic.name)),
            );
        }
        if !self.shadowed.is_empty() {
            details.extend([String::new(), "Shadowed definitions".into()]);
            for entry in &self.shadowed {
                details.push(
                    match entry.path.as_deref().or(entry.definition.as_deref()) {
                        Some(location) => format!("  {}  {location}", entry.kind),
                        None => format!("  {}  {}", entry.kind, entry.name),
                    },
                );
            }
        }
        HelpTopic {
            name: self.name.clone(),
            details,
        }
    }
}
