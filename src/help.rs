use crate::session::KeymapConfig;
use rcrs::core::Shell;
use rcrs::data::Value;
use rcrs::editor::{EditorAction, HelpLink, HelpStart, HelpTopic};
use rcrs::help_catalog::{self as catalog, CatalogContext, Category, Doc, Entry, Setting};
use rcrs::themes::display_text;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, IsTerminal, Write};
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
    keys: &KeymapConfig,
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
        let mut subtopic = subtopic.clone();
        enrich_topic(shell, true, Some(keys), &mut subtopic).ok()?;
        return Some(subtopic.page());
    }
    let mut topic = topic;
    enrich_topic(shell, true, Some(keys), &mut topic).ok()?;
    Some(topic.page())
}

pub(crate) fn catalog_page(shell: &Shell, keys: &KeymapConfig, entry: Entry) -> HelpTopic {
    let mut topic = Topic::from_entry(entry);
    add_setting_context(shell, &mut topic);
    if let Ok(shortcuts) = keys.shortcuts(shell) {
        topic.add_shortcuts(&shortcuts);
    }
    topic.page()
}

pub(crate) fn command(shell: &mut Shell, arguments: &[OsString]) -> i32 {
    session_command(shell, arguments, false, None, |_, _, _| {
        Err(io::Error::other("browse requires an interactive terminal"))
    })
}

pub(crate) fn session_command(
    shell: &mut Shell,
    arguments: &[OsString],
    interactive: bool,
    keys: Option<&KeymapConfig>,
    browse: impl FnOnce(&mut Shell, &[HelpTopic], HelpStart<'_>) -> io::Result<()>,
) -> i32 {
    if !shell.structured_data() {
        eprintln!("help: structured data is unavailable in rc compatibility mode");
        return 1;
    }
    match request(shell, arguments, interactive, keys, browse) {
        Ok(Response::Topic(topic)) => {
            let display = interactive.then(|| {
                let page = topic.page();
                format!("{}\n\n{}", page.name, page.details.join("\n"))
            });
            shell.set_data_result_with_display(topic.value(), display);
            0
        }
        Ok(Response::Results { topics, compact }) => {
            let display = (interactive && compact).then(|| listing(&topics));
            shell.set_data_result_with_display(
                Value::Vector(topics.iter().map(Topic::value).collect()),
                display,
            );
            0
        }
        Ok(Response::Key(value)) => {
            let display = interactive.then(|| key_text(&value));
            shell.set_data_result_with_display(value, display);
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
    Topic(Box<Topic>),
    Results { topics: Vec<Topic>, compact: bool },
    Key(Value),
    Browser,
}

fn request(
    shell: &mut Shell,
    args: &[OsString],
    interactive: bool,
    keys: Option<&KeymapConfig>,
    browse: impl FnOnce(&mut Shell, &[HelpTopic], HelpStart<'_>) -> io::Result<()>,
) -> Result<Response, String> {
    let browser_available = || {
        interactive
            && !shell.is_subshell()
            && !shell.in_data_pipe()
            && io::stdin().is_terminal()
            && io::stderr().is_terminal()
    };
    match args {
        [] => {
            if browser_available() && shell.is_standalone_command() && io::stdout().is_terminal() {
                let pages = browser_pages(shell, keys)?;
                browse(shell, &pages, HelpStart::Home).map_err(|error| error.to_string())?;
                return Ok(Response::Browser);
            }
            let topics: Vec<_> = catalog::home().into_iter().map(Topic::from_entry).collect();
            if shell.in_data_pipe() {
                return Ok(Response::Results {
                    topics,
                    compact: true,
                });
            }
            let mut output = io::stdout().lock();
            writeln!(
                output,
                "rcrs help\n\n{}\n\nUse help search WORD ... or help NAME for a topic.",
                listing(&topics)
            )
            .and_then(|()| output.flush())
            .map_err(|error| error.to_string())?;
            Ok(Response::Browser)
        }
        [name] if name == "list" => Ok(Response::Results {
            topics: inventory(shell, interactive),
            compact: false,
        }),
        [name, words @ ..] if name == "browse" => {
            if !browser_available() {
                return Err("browse requires an interactive terminal".into());
            }
            let pages = browser_pages(shell, keys)?;
            let query = join_words(words);
            let start = if query.is_empty() {
                HelpStart::Browse
            } else {
                HelpStart::Search(&query)
            };
            browse(shell, &pages, start).map_err(|error| error.to_string())?;
            Ok(Response::Browser)
        }
        [name, words @ ..] if name == "search" && !words.is_empty() => {
            let query = join_words(words);
            let mut topics = all_topics(shell, interactive, keys)?;
            topics.retain_mut(|topic| {
                topic.search_rank =
                    catalog::rank(&query, &topic.name, topic.summary, topic.keywords);
                topic.search_rank.is_some()
            });
            topics.sort_by(|left, right| {
                (left.search_rank, &left.name, left.category.as_str()).cmp(&(
                    right.search_rank,
                    &right.name,
                    right.category.as_str(),
                ))
            });
            Ok(Response::Results {
                topics,
                compact: true,
            })
        }
        [kind, name] if kind == "setting" || kind == "syntax" => {
            let category = if kind == "setting" {
                Category::Setting
            } else {
                Category::Syntax
            };
            let context = CatalogContext::for_shell(shell, interactive);
            let name = display_text(name.as_bytes());
            let Some(entry) = catalog::lookup(context, category, &name) else {
                return Err(format!("unknown {kind:?} topic {name}"));
            };
            let mut topic = Topic::from_entry(entry);
            add_setting_context(shell, &mut topic);
            Ok(Response::Topic(Box::new(topic)))
        }
        [name, sequence] if name == "key" => {
            let keys = keys.ok_or("key inspection requires an interactive shell session")?;
            let mut value = keys.describe(shell, sequence)?;
            if let Value::Dict(fields) = &mut value
                && let Some(target) = binding_words(fields)
                && let Some((command, subtopic)) = target.split_first()
                && let Ok(mut topic) = command_topic(shell, interactive, command, subtopic)
                    .or_else(|_| command_topic(shell, interactive, command, &[]))
            {
                fields.push(("topic".into(), Value::String(topic.name.clone())));
                enrich_topic(shell, interactive, Some(keys), &mut topic)?;
                fields.push(("documentation".into(), topic.value()));
            }
            Ok(Response::Key(value))
        }
        [prefix, name, subtopic @ ..] if prefix == "command" => {
            let mut topic = command_topic(shell, interactive, name, subtopic)?;
            enrich_topic(shell, interactive, keys, &mut topic)?;
            Ok(Response::Topic(Box::new(topic)))
        }
        [name, subtopic @ ..] => {
            let mut topic = command_topic(shell, interactive, name, subtopic)?;
            enrich_topic(shell, interactive, keys, &mut topic)?;
            Ok(Response::Topic(Box::new(topic)))
        }
    }
}

fn join_words(words: &[OsString]) -> String {
    display_text(words.join(OsStr::new(" ")).as_bytes())
}

fn command_topic(
    shell: &Shell,
    interactive: bool,
    name: &OsStr,
    subtopic: &[OsString],
) -> Result<Topic, String> {
    if !subtopic.is_empty() {
        let label = join_words(subtopic);
        let command = display_text(name.as_bytes());
        return subtopics(&command)
            .into_iter()
            .find(|topic| topic.name == format!("{command} {label}"))
            .ok_or_else(|| format!("unknown topic {command} {label}"));
    }

    let docs = catalog::commands(shell, interactive)
        .map(|doc| (doc.name, doc))
        .collect();
    describe(shell, name, &docs)
        .ok_or_else(|| format!("unknown command {}", display_text(name.as_bytes())))
}

fn listing(topics: &[Topic]) -> String {
    if topics.is_empty() {
        return "No matching help topics.".into();
    }
    topics
        .iter()
        .map(|topic| format!("  {}  {}", topic.name, topic.summary))
        .collect::<Vec<_>>()
        .join("\n")
}

fn binding_words(fields: &[(String, Value)]) -> Option<Vec<OsString>> {
    let (_, Value::Vector(words)) = fields.iter().find(|(key, _)| key == "command")? else {
        return None;
    };
    words
        .iter()
        .map(|word| match word {
            Value::String(text) => Some(text.into()),
            Value::Bytes(bytes) => Some(OsStr::from_bytes(bytes).to_owned()),
            _ => None,
        })
        .collect()
}

fn key_text(value: &Value) -> String {
    let Value::Dict(fields) = value else {
        return String::new();
    };
    let field = |name| {
        fields.iter().find_map(|(key, value)| {
            if key == name
                && let Value::String(text) = value
            {
                Some(text.as_str())
            } else {
                None
            }
        })
    };
    let keys = field("keys").unwrap_or_default();
    let map = field("map").unwrap_or_default();
    let detail = binding_words(fields).map_or_else(
        || field("kind").unwrap_or("unbound").to_owned(),
        |words| join_words(&words),
    );
    let source = field("source").map_or(String::new(), |source| format!(" ({source})"));
    let fallback =
        field("fallback_for").map_or(String::new(), |map| format!("  fallback for {map}"));
    let mut display = format!("{keys} → {detail}  [{map}]{source}{fallback}");
    if let Some((_, Value::Dict(topic))) = fields.iter().find(|(key, _)| key == "documentation")
        && let Some((_, Value::String(summary))) = topic.iter().find(|(key, _)| key == "summary")
    {
        display.push_str(&format!("\n{summary}"));
    }
    display
}

pub(crate) fn browser_pages(
    shell: &Shell,
    keys: Option<&KeymapConfig>,
) -> Result<Vec<HelpTopic>, String> {
    Ok(all_topics(shell, true, keys)?
        .iter()
        .map(Topic::page)
        .collect())
}

fn enrich_topic(
    shell: &Shell,
    interactive: bool,
    keys: Option<&KeymapConfig>,
    topic: &mut Topic,
) -> Result<(), String> {
    if let Some(entry) = catalog::lookup(
        CatalogContext::for_shell(shell, interactive),
        topic.category,
        &topic.name,
    ) {
        topic.add_documentation(&entry);
    }
    if let Some(keys) = keys {
        let shortcuts = keys.shortcuts(shell)?;
        topic.add_shortcuts(&shortcuts);
    }
    Ok(())
}

fn all_topics(
    shell: &Shell,
    interactive: bool,
    keys: Option<&KeymapConfig>,
) -> Result<Vec<Topic>, String> {
    let mut topics = Vec::new();
    for topic in inventory(shell, interactive) {
        topics.extend(topic.subtopics.iter().cloned());
        topics.push(topic);
    }
    let context = CatalogContext::for_shell(shell, interactive);
    let shortcuts = keys
        .map(|keys| keys.shortcuts(shell))
        .transpose()?
        .unwrap_or_default();
    let mut entries: BTreeMap<_, _> = catalog::entries(context)
        .into_iter()
        .map(|entry| ((entry.category.as_str(), entry.name.clone()), entry))
        .collect();
    for topic in &mut topics {
        if let Some(entry) = entries.remove(&(topic.category.as_str(), topic.name.clone())) {
            topic.add_documentation(&entry);
        }
        topic.add_shortcuts(&shortcuts);
    }
    for entry in entries.into_values() {
        let mut topic = Topic::from_entry(entry);
        add_setting_context(shell, &mut topic);
        topics.push(topic);
    }
    topics.sort_by(|left, right| {
        (&left.name, left.category.as_str()).cmp(&(&right.name, right.category.as_str()))
    });
    Ok(topics)
}

fn add_setting_context(shell: &Shell, topic: &mut Topic) {
    let Some(setting) = topic.setting else { return };
    let enabled = |name: &[u8], value: &str| shell.variable(name).is_some_and(|v| v == [value]);
    let toggle = |enabled| if enabled { "1".into() } else { "0".into() };
    topic.effective = match topic.name.as_str() {
        "rcrs_keymap" => Some(
            if enabled(b"rcrs_keymap", "vi") {
                "vi"
            } else {
                "emacs"
            }
            .into(),
        ),
        "rcrs_prompt_glyphs" => Some(
            if enabled(b"rcrs_prompt_glyphs", "powerline") {
                "powerline"
            } else {
                "plain"
            }
            .into(),
        ),
        "rcrs_prefix_hints" => Some(toggle(crate::session::prefix_hints_enabled(shell))),
        "rcrs_history_private" => Some(toggle(enabled(b"rcrs_history_private", "1"))),
        "rcrs_chord_timeout_ms" => Some(
            crate::session::editor_chord_timeout(shell)
                .as_millis()
                .to_string(),
        ),
        "RCRS_DIALECT" => Some(
            match shell.dialect() {
                rcrs::core::Dialect::Plan9Port => "plan9port",
                rcrs::core::Dialect::Rakitzis => "rakitzis",
            }
            .into(),
        ),
        "RCRS_COMPAT" => Some(toggle(!shell.structured_data())),
        "RCRS_HISTORY_SIZE" => Some(
            rcrs::history::HistoryConfig::from_env()
                .capacity
                .to_string(),
        ),
        name if setting.timing == "session" => shell.variable(name.as_bytes()).map(|words| {
            if words.is_empty() {
                "()".into()
            } else {
                join_words(&words)
            }
        }),
        _ => None,
    };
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
        && let Some(doc) = name
            .to_str()
            .and_then(|word| catalog::session_doc(word, shell.structured_data()))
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

#[derive(Clone)]
struct Topic {
    name: String,
    kind: &'static str,
    summary: &'static str,
    category: Category,
    details: &'static str,
    keywords: &'static str,
    related: &'static [(&'static str, &'static str)],
    setting: Option<Setting>,
    effective: Option<String>,
    search_rank: Option<u8>,
    shortcuts: Vec<String>,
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
            category: Category::Command,
            details: "",
            keywords: "",
            related: &[],
            setting: None,
            effective: None,
            search_rank: None,
            shortcuts: Vec::new(),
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
            category: if prefix.is_some() {
                Category::Action
            } else {
                Category::Command
            },
            ..Self::new(qualify(doc.name), "builtin", doc.summary)
        }
    }

    fn from_entry(entry: Entry) -> Self {
        let kind = match entry.category {
            Category::Command | Category::Action => "builtin",
            category => category.as_str(),
        };
        let mut topic = Self::new(entry.name.clone(), kind, entry.summary);
        topic.add_documentation(&entry);
        topic.usage = entry.usage;
        topic.examples = entry.examples;
        topic.available = entry.available;
        topic.category = entry.category;
        topic.setting = entry.setting;
        topic
    }

    fn add_documentation(&mut self, entry: &Entry) {
        self.details = entry.details;
        self.keywords = entry.keywords;
        self.related = entry.related;
    }

    fn add_shortcuts(&mut self, shortcuts: &HashMap<EditorAction, Vec<String>>) {
        if self.category == Category::Action
            && let Some(name) = self.name.strip_prefix("editor ")
            && let Some(action) = EditorAction::parse(OsStr::new(name))
            && let Some(keys) = shortcuts.get(&action)
        {
            self.shortcuts.clone_from(keys);
        }
    }

    fn links(&self) -> Vec<HelpLink> {
        let mut seen = BTreeSet::new();
        self.subtopics
            .iter()
            .map(|topic| (topic.category.as_str(), topic.name.as_str()))
            .chain(self.related.iter().copied())
            .filter(|link| seen.insert(*link))
            .map(|(category, name)| HelpLink {
                category: category.into(),
                name: name.into(),
            })
            .collect()
    }

    fn value(&self) -> Value {
        let text = |value: &str| Value::String(value.into());
        let optional = |value: Option<&str>| value.map_or(Value::Null, text);
        let mut fields = vec![
            ("name", text(&self.name)),
            ("kind", text(self.kind)),
            ("summary", text(self.summary)),
            ("category", text(self.category.as_str())),
            (
                "details",
                optional((!self.details.is_empty()).then_some(self.details)),
            ),
            (
                "shortcuts",
                Value::Vector(self.shortcuts.iter().map(|key| text(key)).collect()),
            ),
            (
                "related",
                Value::Vector(
                    self.links()
                        .into_iter()
                        .map(|link| {
                            Value::Dict(vec![
                                ("category".into(), Value::String(link.category)),
                                ("name".into(), Value::String(link.name)),
                            ])
                        })
                        .collect(),
                ),
            ),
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
        ];
        if let Some(setting) = self.setting {
            fields.extend([
                ("default", text(setting.default)),
                ("effective", optional(self.effective.as_deref())),
                ("accepted", text(setting.accepted)),
                ("timing", text(setting.timing)),
            ]);
        }
        Value::Dict(
            fields
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    fn page(&self) -> HelpTopic {
        let mut details = vec![self.summary.into()];
        if !self.available {
            details.push("Unavailable in this shell mode.".into());
        }
        if !self.details.is_empty() {
            details.extend([String::new(), self.details.into()]);
        }
        if !self.shortcuts.is_empty() {
            details.push(format!("Keys  {}", self.shortcuts.join(", ")));
        }
        if let Some(setting) = self.setting {
            details.extend([String::new(), format!("Default  {}", setting.default)]);
            if let Some(effective) = &self.effective {
                details.push(format!("Effective  {effective}"));
            }
            details.push(format!("Accepted  {}", setting.accepted));
            details.push(format!(
                "Read  {}",
                match setting.timing {
                    "launch" => "when the shell launches",
                    "startup" => "during shell startup",
                    _ => "during the session",
                }
            ));
        }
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
        let related = self.links();
        if !related.is_empty() {
            details.extend([String::new(), "Related topics".into()]);
            details.extend(related.iter().map(|topic| format!("  {}", topic.name)));
        }
        if !self.shadowed.is_empty() {
            details.extend([String::new(), "Shadowed definitions".into()]);
            for entry in &self.shadowed {
                details.push(
                    match entry.path.as_deref().or(entry.definition.as_deref()) {
                        Some(location) => format!("  {}  {location}", entry.kind),
                        None => format!(
                            "  {}  {}",
                            entry.kind,
                            entry.usage.as_deref().unwrap_or(&entry.name)
                        ),
                    },
                );
                if entry.kind == "builtin" {
                    details.push(format!("    {}", entry.summary));
                }
            }
        }
        HelpTopic {
            name: self.name.clone(),
            category: self.category.as_str().into(),
            summary: self.summary.into(),
            keywords: vec![self.keywords.into()],
            related,
            details,
        }
    }
}
