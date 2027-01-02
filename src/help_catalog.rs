//! Text and availability for help topics shared by shell interfaces.

use crate::core::{Dialect, Shell};

#[cfg(test)]
mod tests;
mod topics;

use topics::{SETTINGS, SYNTAX, annotations};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category {
    Command,
    Action,
    Setting,
    Syntax,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Action => "action",
            Self::Setting => "setting",
            Self::Syntax => "syntax",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CatalogContext {
    pub dialect: Dialect,
    pub native: bool,
    pub interactive: bool,
}

impl CatalogContext {
    pub fn for_shell(shell: &Shell, interactive: bool) -> Self {
        Self {
            dialect: shell.dialect(),
            native: shell.structured_data(),
            interactive,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setting {
    pub default: &'static str,
    pub accepted: &'static str,
    pub timing: &'static str,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub category: Category,
    pub summary: &'static str,
    pub usage: Option<String>,
    pub details: &'static str,
    pub examples: &'static [&'static str],
    pub available: bool,
    pub setting: Option<Setting>,
    pub related: &'static [(&'static str, &'static str)],
    pub keywords: &'static str,
}

impl Entry {
    fn from_doc(doc: Doc, category: Category, available: bool, prefix: Option<&str>) -> Self {
        let qualify =
            |text: &str| prefix.map_or_else(|| text.into(), |prefix| format!("{prefix} {text}"));
        let name = qualify(doc.name);
        let (details, keywords, related) = annotations(&name);
        Self {
            name,
            category,
            summary: doc.summary,
            usage: Some(qualify(doc.usage)),
            details,
            examples: doc.examples,
            available,
            setting: None,
            related,
            keywords,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Doc {
    pub name: &'static str,
    pub usage: &'static str,
    pub summary: &'static str,
    pub examples: &'static [&'static str],
}

const fn doc(name: &'static str, usage: &'static str, summary: &'static str) -> Doc {
    Doc {
        name,
        usage,
        summary,
        examples: &[],
    }
}

const fn example(
    name: &'static str,
    usage: &'static str,
    summary: &'static str,
    text: &'static [&'static str],
) -> Doc {
    Doc {
        name,
        usage,
        summary,
        examples: text,
    }
}

const CORE: &[Doc] = &[
    doc(
        ".",
        ". [-i] FILE [ARG ...]",
        "Read and run an rc file in the current shell.",
    ),
    doc(
        "builtin",
        "builtin COMMAND [ARG ...]",
        "Run the named builtin even if a function has the same name.",
    ),
    doc("cd", "cd [DIRECTORY]", "Change the working directory."),
    doc(
        "eval",
        "eval [WORD ...]",
        "Join words and evaluate them as rc source.",
    ),
    doc(
        "exec",
        "exec COMMAND [ARG ...]",
        "Replace the shell with an executable.",
    ),
    doc("exit", "exit [STATUS]", "Exit the shell."),
    doc("false", "false", "Set a failure status."),
    doc("flag", "flag FLAG [ + | - ]", "Read or set a shell flag."),
    doc(
        "shift",
        "shift [COUNT]",
        "Remove leading positional arguments.",
    ),
    doc("true", "true", "Set a success status."),
    doc("wait", "wait [PID ...]", "Wait for background commands."),
    doc(
        "whatis",
        "whatis [NAME ...]",
        "Describe command and variable definitions.",
    ),
];

const CONTROL: &[Doc] = &[
    doc("break", "break", "Leave the current loop."),
    doc(
        "continue",
        "continue",
        "Continue at the next loop iteration.",
    ),
    doc(
        "return",
        "return [STATUS]",
        "Leave the current function and optionally set its status.",
    ),
    doc(
        "umask",
        "umask [MASK]",
        "Read or change the file creation mask.",
    ),
];

const PLAN9: &[Doc] = &[doc(
    "rfork",
    "rfork [FLAGS]",
    "Adjust Plan 9 process groups and namespaces.",
)];

const RAKITZIS: &[Doc] = &[doc(
    "echo",
    "echo [-n] [WORD ...]",
    "Write words separated by spaces.",
)];

const JOBS: &[Doc] = &[
    doc("bg", "bg [JOB]", "Resume a stopped job in the background."),
    doc("fg", "fg [JOB]", "Move a job into the foreground."),
    doc("jobs", "jobs", "List background and stopped jobs."),
];

const SESSION: &[Doc] = &[
    doc(
        "tutorial",
        "tutorial [beginner | experienced]",
        "Learn rcrs through interactive lessons and practice.",
    ),
    example(
        "bind",
        "bind MAP KEYS COMMAND [ARG ...]",
        "Configure or inspect key bindings.",
        &[
            "bind emacs ctrl-o editor submit",
            "bind list all |> :to json",
        ],
    ),
    example(
        "complete",
        "complete SUBCOMMAND [ARG ...]",
        "Register providers or configure option completion.",
        &[
            "complete static mytool -- start stop status",
            "complete option-prefix strict",
            "complete option-prefix mixed",
        ],
    ),
    doc(
        "editor",
        "editor ACTION [ARG ...]",
        "Invoke or inspect line editor actions.",
    ),
    doc(
        "theme",
        "theme SUBCOMMAND [ARG ...]",
        "Configure, browse, or inspect prompt themes.",
    ),
];

const NATIVE_SESSION: &[Doc] = &[
    example(
        "config",
        "config [browse|list|show|set|try|apply|follow|reset|refresh|file] [ARG ...]",
        "Browse, apply, and save live shell preferences.",
        &[
            "config",
            "config set appearance.theme workbench",
            "config list |> :to json",
        ],
    ),
    example(
        "menu",
        "menu SUBCOMMAND [ARG ...]",
        "Configure programmable menu frontends or run the built-in interactive picker (`menu pick`) and card stepper (`menu step`).",
        &[
            "menu list",
            "menu pick --single --label name $rows",
            "menu step --keys {{y: 'Yes', n: 'No', q: {{label: 'Quit', kind: 'quit'}}}} $cards",
        ],
    ),
];

const NATIVE: &[Doc] = &[
    doc(
        "set",
        "set [-o | +o] rc-substitution",
        "Enable or disable legacy substitution failure handling.",
    ),
    doc(
        "dirs",
        "dirs",
        "Print the current directory and saved directory stack.",
    ),
    doc(
        "popd",
        "popd",
        "Return to the newest directory on the stack and remove it.",
    ),
    doc(
        "pushd",
        "pushd [DIRECTORY]",
        "Change directory and save the old directory, or swap the top two directories.",
    ),
    doc(
        "export",
        "export [-n] NAME",
        "Mark a structured binding for native child shells or remove the mark.",
    ),
    doc(
        "import",
        "import NAME [MEMBER ...]",
        "Import live aliases for named namespace members.",
    ),
    doc(
        "namespace",
        "namespace NAME [{ COMMANDS }]",
        "Open a namespace or obtain its live handle.",
    ),
    example(
        "help",
        "help [list | browse [WORD ...] | search WORD ... | setting NAME | syntax TOPIC | key KEYS | [command] NAME [SUBTOPIC ...]]",
        "Discover commands, editor actions, settings, and syntax.",
        &["help theme context |> :to json"],
    ),
    doc(
        "yield",
        "yield VALUE",
        "Return a structured value from the current function.",
    ),
];

const OPERATIONS: &[Doc] = &[
    doc(
        "to",
        ":to FORMAT VALUE | :to --pretty rcrs VALUE",
        "Write one structured value as a document.",
    ),
    doc(
        "ref",
        ":ref NAME",
        "Obtain a callable reference to the current named function.",
    ),
    doc(
        "assoc",
        ":assoc PATH NEW VALUE",
        "Return a collection with the given location set.",
    ),
    doc(
        "boolean?",
        ":boolean? VALUE",
        "Test whether a value is a boolean.",
    ),
    doc(
        "concat",
        ":concat VECTOR ...",
        "Concatenate ordered collections.",
    ),
    doc(
        "conj",
        ":conj [ITEM ...] VECTOR",
        "Append values to a collection.",
    ),
    doc(
        "count",
        ":count COLLECTION",
        "Count the elements in a list or dictionary.",
    ),
    doc(
        "datetime?",
        ":datetime? VALUE",
        "Test whether a value is a TOML datetime.",
    ),
    doc(
        "dict?",
        ":dict? VALUE",
        "Test whether a value is a dictionary.",
    ),
    doc(
        "dissoc",
        ":dissoc KEY DICT",
        "Return a dictionary with a key removed.",
    ),
    doc("drop", ":drop COUNT VECTOR", "Skip a number of elements."),
    doc(
        "empty?",
        ":empty? COLLECTION",
        "Test whether a vector, dictionary, or string is empty.",
    ),
    doc(
        "encode",
        ":encode FORMAT VALUE",
        "Serialize a value as one string.",
    ),
    doc(
        "entries",
        ":entries DICT",
        "Return the key and value pairs of a dictionary.",
    ),
    doc("eq?", ":eq? LEFT RIGHT", "Compare values for equality."),
    doc(
        "filter",
        ":filter FUNCTION VECTOR",
        "Keep the items accepted by a function.",
    ),
    doc(
        "finite?",
        ":finite? VALUE",
        "Test whether a value is a finite number.",
    ),
    doc("first", ":first VECTOR", "Return the first item of a list."),
    doc(
        "function?",
        ":function? VALUE",
        "Test whether a value is a callable function.",
    ),
    example(
        "get",
        ":get PATH [DEFAULT] VALUE",
        "Look up a key, one-based index, nested path, or list of independent paths.",
        &[":read json config.json |> :get {{server, port}}"],
    ),
    doc(
        "group-by",
        ":group-by FUNCTION VECTOR",
        "Group items by a key returned by a function.",
    ),
    doc(
        "has?",
        ":has? SELECTOR VALUE",
        "Test whether a collection contains a key, path, or item.",
    ),
    doc(
        "integer?",
        ":integer? VALUE",
        "Test whether a value is an exact integer.",
    ),
    doc(
        "keys",
        ":keys DICT",
        "List the keys of a dictionary in order.",
    ),
    doc(
        "map",
        ":map FUNCTION VECTOR",
        "Apply a function to each element.",
    ),
    doc(
        "merge",
        ":merge DICT ...",
        "Combine dictionaries, with later values taking precedence.",
    ),
    doc("null?", ":null? VALUE", "Test whether a value is null."),
    doc(
        "number?",
        ":number? VALUE",
        "Test whether a value is a number.",
    ),
    doc(
        "parse",
        ":parse FORMAT TEXT",
        "Decode one document from a string.",
    ),
    doc(
        "read",
        ":read FORMAT PATH",
        "Decode one document from a file or standard input.",
    ),
    doc(
        "reduce",
        ":reduce FUNCTION INITIAL VECTOR",
        "Accumulate one value across a list.",
    ),
    doc(
        "rename-keys",
        ":rename-keys RENAMES DICT",
        "Rename keys in a dictionary.",
    ),
    doc(
        "rest",
        ":rest VECTOR",
        "Return the list after its first item.",
    ),
    doc("reverse", ":reverse VECTOR", "Reverse a list."),
    doc(
        "select-keys",
        ":select-keys KEYS DICT",
        "Keep the selected keys of a dictionary.",
    ),
    doc(
        "slice",
        ":slice START END VECTOR",
        "Select a contiguous part of a list.",
    ),
    doc(
        "sort-by",
        ":sort-by FUNCTION VECTOR",
        "Sort items by keys returned by a function.",
    ),
    doc(
        "string?",
        ":string? VALUE",
        "Test whether a value is a string.",
    ),
    doc(
        "take",
        ":take COUNT VECTOR",
        "Take a number of leading items.",
    ),
    doc(
        "to-boolean",
        ":to-boolean VALUE",
        "Convert a boolean or true/false string to a boolean.",
    ),
    doc(
        "to-datetime",
        ":to-datetime VALUE",
        "Convert a TOML datetime string or datetime to a datetime.",
    ),
    doc(
        "to-integer",
        ":to-integer VALUE",
        "Convert an integral number or integer string to an integer.",
    ),
    doc(
        "to-number",
        ":to-number VALUE",
        "Convert a string or number to a structured number.",
    ),
    doc(
        "to-string",
        ":to-string VALUE",
        "Convert a scalar value to a string.",
    ),
    doc(
        "type",
        ":type VALUE",
        "Return the type of a structured value.",
    ),
    doc(
        "update",
        ":update PATH FUNCTION VALUE",
        "Apply a function to the value at a path.",
    ),
    doc(
        "vals",
        ":vals DICT",
        "List the values of a dictionary in order.",
    ),
    doc(
        "vector",
        ":vector [VALUE ...]",
        "Construct an ordered collection.",
    ),
    doc(
        "vector?",
        ":vector? VALUE",
        "Test whether a value is a vector.",
    ),
];

const SUBTOPICS: &[Doc] = &[
    doc(
        "menu define",
        "menu define NAME DICT",
        "Register or replace a frontend definition.",
    ),
    doc(
        "menu use",
        "menu use CONTEXT NAME",
        "Choose a frontend for a completion or picker context.",
    ),
    doc(
        "menu reset",
        "menu reset CONTEXT [match|annotate]",
        "Remove a frontend route or an independent callback override.",
    ),
    doc(
        "menu list",
        "menu list",
        "List available frontends and routes.",
    ),
    doc(
        "menu show",
        "menu show CONTEXT",
        "Show the effective frontend, winning route, and local bindings.",
    ),
    doc(
        "menu bind",
        "menu bind NAME KEYS ACTION [ARG]",
        "Bind a key sequence in a frontend.",
    ),
    doc(
        "menu unbind",
        "menu unbind NAME KEYS",
        "Remove a frontend key binding.",
    ),
    doc(
        "menu match",
        "menu match CONTEXT FUNCTION",
        "Choose a matcher independently of the frontend.",
    ),
    doc(
        "menu annotate",
        "menu annotate CONTEXT FUNCTION",
        "Choose a visible-candidate annotator.",
    ),
    doc(
        "bind chord",
        "bind chord MAP 'FIRST SECOND' COMMAND [ARG ...]",
        "Bind a quick ordered pair of keys.",
    ),
    doc(
        "bind list",
        "bind list [MAP|all]",
        "List effective bindings for the current map or a specified map.",
    ),
    doc(
        "bind maps",
        "bind maps",
        "List keymaps and identify the active map.",
    ),
    doc(
        "bind reset",
        "bind reset MAP KEYS",
        "Remove an override from a keymap.",
    ),
    doc(
        "bind show",
        "bind show [MAP] KEYS",
        "Describe a key sequence and its effective binding.",
    ),
    doc(
        "bind where-is",
        "bind where-is COMMAND [ARG ...]",
        "Find the effective keys bound directly to a command.",
    ),
    doc(
        "editor actions",
        "editor actions",
        "List named editing actions.",
    ),
    doc(
        "editor state",
        "editor state",
        "Yield the active or suspended draft as a structured dictionary.",
    ),
    doc(
        "editor replace",
        "editor replace --if-revision REV SOURCE",
        "Replace the suspended draft as one undoable edit when revision matches.",
    ),
    doc(
        "editor meta",
        "editor meta [get|set|clear|list] [KEY] [VALUE]",
        "Read or update opaque draft-scoped metadata carried across push-line.",
    ),
    doc(
        "editor watch",
        "editor watch add|remove|list|job [ARG ...]",
        "Watch readable file descriptors or job completions in the single-threaded editor loop.",
    ),
    doc(
        "editor redraw",
        "editor redraw",
        "Refresh the active prompt in place without disturbing the current draft.",
    ),
    doc(
        "editor inspect",
        "editor inspect",
        "Evaluate the finite native |> prefix through the cursor once and yield its captured value.",
    ),
    doc(
        "editor inspection",
        "editor inspection [--draft | clear]",
        "Return or clear the captured inspect-through-cursor value and provenance.",
    ),
    doc(
        "help browse",
        "help browse [WORD ...]",
        "Open the searchable help browser.",
    ),
    doc(
        "help list",
        "help list",
        "Return the command inventory as structured data.",
    ),
    doc(
        "help search",
        "help search WORD ...",
        "Find commands, settings, and syntax by name or task.",
    ),
    doc(
        "help key",
        "help key KEYS",
        "Describe a key sequence in the active keymap.",
    ),
    doc(
        "help setting",
        "help setting NAME",
        "Explain a setting, its default, and when it takes effect.",
    ),
    doc(
        "help syntax",
        "help syntax TOPIC",
        "Explain a language feature with examples.",
    ),
    doc(
        "help command",
        "help command NAME [SUBTOPIC ...]",
        "Request the documentation for a named command explicitly.",
    ),
    doc(
        "theme browse",
        "theme browse",
        "Preview and choose a prompt theme.",
    ),
    example(
        "theme context",
        "theme context",
        "Return the context passed to a programmable prompt.",
        &["theme context |> to json"],
    ),
    doc(
        "theme define",
        "theme define NAME LAYOUT",
        "Register a prompt theme.",
    ),
    doc(
        "theme list",
        "theme list",
        "List the registered prompt themes.",
    ),
    doc(
        "theme licenses",
        "theme licenses",
        "Print attribution and licenses for bundled prompt themes.",
    ),
    doc(
        "theme preview",
        "theme preview NAME",
        "Show how a prompt theme would render.",
    ),
    doc("theme use", "theme use NAME", "Select a prompt theme."),
    doc(
        "config browse",
        "config browse [GROUP|KEY]",
        "Open the preferences browser.",
    ),
    doc(
        "config list",
        "config list [GROUP]",
        "List available shell preferences and their effective values.",
    ),
    doc(
        "config show",
        "config show KEY",
        "Inspect a preference and its source.",
    ),
    doc(
        "config set",
        "config set KEY VALUE",
        "Save and apply a preference.",
    ),
    doc(
        "config try",
        "config try KEY VALUE",
        "Apply a preference in this terminal only.",
    ),
    example(
        "config apply",
        "config apply [--local] DICTIONARY",
        "Apply several preferences as one transaction. Typed null resets a preference.",
        &[
            "config apply {{'editor.keymap': vi, 'completion.matching': smart}}",
            "config apply --local {{'history.private': true}}",
        ],
    ),
    doc(
        "config follow",
        "config follow KEY",
        "Clear a session-local override.",
    ),
    doc(
        "config reset",
        "config reset KEY",
        "Reset a saved preference to startup configuration.",
    ),
    doc(
        "config refresh",
        "config refresh",
        "Reload saved preferences from the rc file.",
    ),
    doc(
        "config file",
        "config file",
        "Show the configuration file path.",
    ),
];

pub fn commands(shell: &Shell, interactive: bool) -> impl Iterator<Item = Doc> + use<> {
    let aliases = crate::data::operations::LIBRARY_SPELLINGS
        .iter()
        .filter(|&&(name, _, _)| shell.is_library_command(name.as_bytes()))
        .map(|&(name, short, _)| Doc {
            name,
            ..operation(name, short)
        })
        .collect::<Vec<_>>();
    commands_in(CatalogContext::for_shell(shell, interactive)).chain(aliases)
}

fn commands_in(context: CatalogContext) -> impl Iterator<Item = Doc> {
    let CatalogContext {
        dialect,
        native,
        interactive,
    } = context;
    let rakitzis = dialect == Dialect::Rakitzis;
    CORE.iter()
        .chain(CONTROL.iter().filter(move |_| native || rakitzis))
        .chain(RAKITZIS.iter().filter(move |_| rakitzis))
        .chain(PLAN9.iter().filter(move |_| !rakitzis))
        .chain(JOBS.iter().filter(move |_| interactive))
        .chain(SESSION.iter().filter(move |_| interactive))
        .chain(NATIVE_SESSION.iter().filter(move |_| interactive && native))
        .chain(NATIVE.iter().filter(move |_| native))
        .copied()
        .chain(
            crate::data::operations::LIBRARY_SPELLINGS
                .iter()
                .filter(move |_| native)
                .flat_map(|&(name, short, long)| {
                    let entry = operation(name, short);
                    [
                        entry,
                        Doc {
                            name: long,
                            ..entry
                        },
                    ]
                }),
        )
}

fn operation(name: &'static str, short: &'static str) -> Doc {
    OPERATIONS
        .iter()
        .copied()
        .find(|entry| entry.name == name)
        .map(|entry| Doc {
            name: short,
            ..entry
        })
        .unwrap_or_else(|| {
            let summary = if name.ends_with('?') {
                "Test the type or properties of a structured value."
            } else {
                "Convert a structured value to another type."
            };
            doc(short, short, summary)
        })
}

pub fn session_doc(name: &str, native: bool) -> Option<Doc> {
    SESSION
        .iter()
        .chain(JOBS)
        .chain(NATIVE_SESSION.iter().filter(move |_| native))
        .copied()
        .find(|entry| entry.name == name)
}

pub fn subtopics(root: &str) -> impl Iterator<Item = Doc> {
    let editor = if root == "editor" {
        crate::actions::ACTIONS
    } else {
        &[]
    };
    SUBTOPICS
        .iter()
        .copied()
        .filter(move |entry| {
            entry
                .name
                .split_once(' ')
                .is_some_and(|(parent, _)| parent == root)
        })
        .chain(
            editor
                .iter()
                .map(|&(name, summary)| doc(name, name, summary)),
        )
}

pub fn entries(context: CatalogContext) -> Vec<Entry> {
    use std::collections::BTreeMap;

    let mut commands = BTreeMap::new();
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        for doc in commands_in(CatalogContext {
            dialect,
            native: true,
            interactive: true,
        }) {
            commands.insert(doc.name, (doc, false));
        }
    }
    for doc in commands_in(context) {
        commands.insert(doc.name, (doc, true));
    }
    let mut entries: Vec<_> = commands
        .values()
        .map(|&(doc, available)| Entry::from_doc(doc, Category::Command, available, None))
        .collect();
    entries.extend(SUBTOPICS.iter().map(|&doc| {
        let (parent, _) = doc.name.split_once(' ').expect("subtopic has a parent");
        let available = commands
            .get(parent)
            .is_some_and(|&(_, available)| available);
        Entry::from_doc(doc, Category::Command, available, None)
    }));
    entries.extend(crate::actions::ACTIONS.iter().map(|&(name, summary)| {
        Entry::from_doc(
            doc(name, name, summary),
            Category::Action,
            context.interactive,
            Some("editor"),
        )
    }));
    entries.extend(SETTINGS.iter().map(|topic| topic.entry(context)));
    entries.extend(SYNTAX.iter().map(|topic| topic.entry(context)));
    entries
}

pub fn lookup(context: CatalogContext, category: Category, name: &str) -> Option<Entry> {
    entries(context)
        .into_iter()
        .find(|entry| entry.category == category && entry.name == name)
}

/// Rank an exact name, name prefix, or match across text fields, in that order.
pub fn rank(query: &str, name: &str, summary: &str, keywords: &str) -> Option<u8> {
    let query = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let name = name.to_lowercase();
    if query.is_empty() {
        return Some(2);
    }
    if query == name {
        return Some(0);
    }
    if name.starts_with(&query) {
        return Some(1);
    }
    let summary = summary.to_lowercase();
    let keywords = keywords.to_lowercase();
    query
        .split_whitespace()
        .all(|word| name.contains(word) || summary.contains(word) || keywords.contains(word))
        .then_some(2)
}

pub fn search(context: CatalogContext, query: &str) -> Vec<Entry> {
    let mut matches: Vec<_> = entries(context)
        .into_iter()
        .filter_map(|entry| {
            let score = rank(query, &entry.name, entry.summary, entry.keywords)?;
            Some((score, entry))
        })
        .collect();
    matches.sort_by(|(lrank, left), (rrank, right)| {
        (lrank, &left.name, left.category.as_str()).cmp(&(
            rrank,
            &right.name,
            right.category.as_str(),
        ))
    });
    matches.into_iter().map(|(_, entry)| entry).collect()
}

pub fn home() -> Vec<Entry> {
    [
        (
            Category::Command,
            doc(
                "editor",
                "help search editor",
                "Find editor actions and their keys.",
            ),
        ),
        (
            Category::Command,
            doc(
                "bind",
                "help key KEYS",
                "Inspect and configure key bindings.",
            ),
        ),
        (
            Category::Setting,
            doc(
                "settings",
                "help setting NAME",
                "Describe shell settings and defaults.",
            ),
        ),
        (
            Category::Syntax,
            doc(
                "syntax",
                "help syntax TOPIC",
                "Read about quoting, pipes and other language features.",
            ),
        ),
    ]
    .into_iter()
    .map(|(category, doc)| Entry::from_doc(doc, category, true, None))
    .collect()
}
