use rcrs::core::{Dialect, Shell};

#[derive(Clone, Copy)]
pub(super) struct Doc {
    pub(super) name: &'static str,
    pub(super) usage: &'static str,
    pub(super) summary: &'static str,
    pub(super) examples: &'static [&'static str],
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
];

const PLAN9: &[Doc] = &[doc(
    "rfork",
    "rfork [FLAGS]",
    "Adjust Plan 9 process groups and namespaces.",
)];

const RAKITZIS: &[Doc] = &[
    doc(
        "echo",
        "echo [-n] [WORD ...]",
        "Write words separated by spaces.",
    ),
    doc(
        "umask",
        "umask [MASK]",
        "Read or change the file creation mask.",
    ),
];

const JOBS: &[Doc] = &[
    doc("bg", "bg [JOB]", "Resume a stopped job in the background."),
    doc("fg", "fg [JOB]", "Move a job into the foreground."),
    doc("jobs", "jobs", "List background and stopped jobs."),
];

const SESSION: &[Doc] = &[
    example(
        "bind",
        "bind MAP KEYS COMMAND [ARG ...]",
        "Configure or inspect key bindings.",
        &[
            "bind emacs ctrl-o editor submit",
            "bind list all |> emit json",
        ],
    ),
    doc(
        "complete",
        "complete KIND COMMAND [ARG ...]",
        "Register command completion rules.",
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

const NATIVE: &[Doc] = &[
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
        "data",
        "data SUBCOMMAND [ARG ...]",
        "Test, write, or explicitly discard structured results.",
    ),
    doc(
        "emit",
        "emit [FORMAT] VALUE | emit --pretty VALUE",
        "Write one structured value as a document.",
    ),
    example(
        "help",
        "help list | help browse | help NAME [SUBTOPIC ...]",
        "Discover commands and editor actions.",
        &["help theme context |> emit json"],
    ),
    doc(
        "yield",
        "yield VALUE",
        "Return a structured value from the current function.",
    ),
];

const OPERATIONS: &[Doc] = &[
    doc(
        "assoc",
        "assoc PATH NEW VALUE",
        "Return a collection with the given location set.",
    ),
    doc(
        "concat",
        "concat VECTOR ...",
        "Concatenate ordered collections.",
    ),
    doc(
        "conj",
        "conj VECTOR VALUE ...",
        "Append values to a collection.",
    ),
    doc(
        "count",
        "count COLLECTION",
        "Count the elements in a list or dictionary.",
    ),
    doc(
        "dissoc",
        "dissoc KEY DICT",
        "Return a dictionary with a key removed.",
    ),
    doc("drop", "drop COUNT VECTOR", "Skip a number of elements."),
    doc(
        "encode",
        "encode FORMAT VALUE",
        "Serialize a value as one string.",
    ),
    doc(
        "entries",
        "entries DICT",
        "Return the key and value pairs of a dictionary.",
    ),
    doc("eq?", "eq? LEFT RIGHT", "Compare values for equality."),
    doc(
        "filter",
        "filter FUNCTION VECTOR",
        "Keep the items accepted by a function.",
    ),
    doc("first", "first VECTOR", "Return the first item of a list."),
    example(
        "get",
        "get PATH [DEFAULT] VALUE",
        "Look up a key, one-based index, or nested path.",
        &["read json config.json |> get (server port)"],
    ),
    doc(
        "group-by",
        "group-by FUNCTION VECTOR",
        "Group items by a key returned by a function.",
    ),
    doc(
        "has?",
        "has? SELECTOR VALUE",
        "Test whether a collection contains a key, path, or item.",
    ),
    doc(
        "keys",
        "keys DICT",
        "List the keys of a dictionary in order.",
    ),
    doc(
        "map",
        "map FUNCTION VECTOR",
        "Apply a function to each element.",
    ),
    doc(
        "merge",
        "merge DICT ...",
        "Combine dictionaries, with later values taking precedence.",
    ),
    doc(
        "parse",
        "parse FORMAT TEXT",
        "Decode one document from a string.",
    ),
    doc(
        "read",
        "read FORMAT PATH",
        "Decode one document from a file or standard input.",
    ),
    doc(
        "reduce",
        "reduce FUNCTION INITIAL VECTOR",
        "Accumulate one value across a list.",
    ),
    doc(
        "rename-keys",
        "rename-keys DICT RENAMES",
        "Rename keys in a dictionary.",
    ),
    doc(
        "rest",
        "rest VECTOR",
        "Return the list after its first item.",
    ),
    doc("reverse", "reverse VECTOR", "Reverse a list."),
    doc(
        "select-keys",
        "select-keys DICT KEYS",
        "Keep the selected keys of a dictionary.",
    ),
    doc(
        "slice",
        "slice START END VECTOR",
        "Select a contiguous part of a list.",
    ),
    doc(
        "sort-by",
        "sort-by FUNCTION VECTOR",
        "Sort items by keys returned by a function.",
    ),
    doc(
        "take",
        "take COUNT VECTOR",
        "Take a number of leading items.",
    ),
    doc(
        "type",
        "type VALUE",
        "Return the type of a structured value.",
    ),
    doc(
        "update",
        "update VALUE PATH FUNCTION",
        "Apply a function to the value at a path.",
    ),
    doc(
        "vals",
        "vals DICT",
        "List the values of a dictionary in order.",
    ),
    doc(
        "vector",
        "vector [VALUE ...]",
        "Construct an ordered collection.",
    ),
];

const SUBTOPICS: &[Doc] = &[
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
        "data discard",
        "data discard COMMAND [ARG ...]",
        "Run a command and discard its structured result.",
    ),
    doc(
        "data test",
        "data test OPERATION [ARG ...]",
        "Evaluate a boolean operation as a command status.",
    ),
    doc(
        "editor actions",
        "editor actions",
        "List named editing actions.",
    ),
    doc(
        "help browse",
        "help browse",
        "Open the searchable help browser.",
    ),
    doc(
        "help list",
        "help list",
        "Return the command inventory as structured data.",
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
        &["theme context |> emit json"],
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
];

pub(super) fn commands(shell: &Shell, interactive: bool) -> impl Iterator<Item = Doc> {
    let native = shell.structured_data();
    let rakitzis = shell.dialect() == Dialect::Rakitzis;
    CORE.iter()
        .chain(CONTROL.iter().filter(move |_| native || rakitzis))
        .chain(RAKITZIS.iter().filter(move |_| rakitzis))
        .chain(PLAN9.iter().filter(move |_| !rakitzis))
        .chain(JOBS.iter().filter(move |_| interactive))
        .chain(SESSION.iter().filter(move |_| interactive))
        .chain(NATIVE.iter().filter(move |_| native))
        .copied()
        .chain(
            rcrs::data::operations::OPERATIONS
                .iter()
                .filter(move |_| native)
                .map(|name| operation(std::str::from_utf8(name).expect("builtin name is UTF-8"))),
        )
}

fn operation(name: &'static str) -> Doc {
    OPERATIONS
        .iter()
        .copied()
        .find(|entry| entry.name == name)
        .unwrap_or_else(|| {
            let summary = if name.ends_with('?') {
                "Test the type or properties of a structured value."
            } else {
                "Convert a structured value to another type."
            };
            doc(name, name, summary)
        })
}

pub(super) fn session_doc(name: &str) -> Option<Doc> {
    SESSION
        .iter()
        .chain(JOBS)
        .copied()
        .find(|entry| entry.name == name)
}

pub(super) fn subtopics(root: &str) -> impl Iterator<Item = Doc> {
    let editor = if root == "editor" {
        rcrs::editor::ACTIONS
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
