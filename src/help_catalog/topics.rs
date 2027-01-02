use super::{CatalogContext, Category, Entry, Setting};

type Links = &'static [(&'static str, &'static str)];

pub(super) struct Topic {
    name: &'static str,
    category: Category,
    summary: &'static str,
    details: &'static str,
    examples: &'static [&'static str],
    keywords: &'static str,
    related: Links,
    setting: Option<Setting>,
    native_only: bool,
}

impl Topic {
    pub(super) fn entry(&self, context: CatalogContext) -> Entry {
        Entry {
            name: self.name.into(),
            category: self.category,
            summary: self.summary,
            usage: Some(format!("help {} {}", self.category.as_str(), self.name)),
            details: self.details,
            examples: self.examples,
            available: !self.native_only || context.native,
            setting: self.setting,
            related: self.related,
            keywords: self.keywords,
        }
    }
}

const fn setting(
    name: &'static str,
    summary: &'static str,
    default: &'static str,
    accepted: &'static str,
    timing: &'static str,
) -> Topic {
    Topic {
        name,
        category: Category::Setting,
        summary,
        details: "",
        examples: &[],
        keywords: "",
        related: &[],
        setting: Some(Setting {
            default,
            accepted,
            timing,
        }),
        native_only: false,
    }
}

pub(super) const SETTINGS: &[Topic] = &[
    setting(
        "prompt",
        "Set the primary and continuation prompts used by the rc theme and rc_prompt segments.",
        "('% ' ' ') in Plan9Port; ('; ' '') in Rakitzis",
        "A list containing the primary and continuation prompt strings.",
        "session",
    ),
    setting(
        "rcrs_prompt_glyphs",
        "Choose a glyph set for prompt themes.",
        "plain",
        "plain or powerline. Powerline glyphs need compatible terminal fonts.",
        "session",
    ),
    setting(
        "rcrs_keymap",
        "Choose the editing style for new drafts.",
        "emacs",
        "emacs or vi. A fresh vi draft starts in insert mode.",
        "session",
    ),
    Topic {
        keywords: "quick double keystroke escape timeout",
        related: &[("command", "bind chord"), ("action", "editor describe-key")],
        ..setting(
            "rcrs_chord_timeout_ms",
            "Set how long the editor waits between keys in a timed chord.",
            "120",
            "A positive integer in milliseconds, up to 4294967295.",
            "session",
        )
    },
    Topic {
        related: &[
            ("action", "editor prefix-hints"),
            ("action", "editor describe-key"),
        ],
        ..setting(
            "rcrs_prefix_hints",
            "Show available key sequences when you pause at a prefix.",
            "1",
            "0 disables automatic hints. The prefix-hints editor action remains available.",
            "session",
        )
    },
    setting(
        "rcrs_bindings",
        "Set extra key bindings using legacy keymap, key, and action triples.",
        "()",
        "A flat list of MAP KEY ACTION triples. Use bind for general command bindings.",
        "session",
    ),
    setting(
        "rcrs_abbreviations",
        "Expand interactive command abbreviations when you press Space.",
        "()",
        "A flat list of TRIGGER EXPANSION pairs.",
        "session",
    ),
    setting(
        "rcrs_picker_provider",
        "Choose the fallback provider function used by editor pick-provider.",
        "()",
        "One function name, or an empty list to require a provider in the binding.",
        "session",
    ),
    setting(
        "VISUAL",
        "Choose the external editor for the in-progress command.",
        "Inherited if set, otherwise EDITOR.",
        "A command word or a list of command words. Supports {file}, {line}, and {column}.",
        "session",
    ),
    setting(
        "EDITOR",
        "Choose the external editor when VISUAL is empty or missing.",
        "Inherited if set, otherwise vi.",
        "A command word or a list of command words. Supports {file}, {line}, and {column}.",
        "session",
    ),
    setting(
        "rcrs_history_private",
        "Stop adding new commands to history while keeping older entries available.",
        "0",
        "1 to stop recording. 0 to resume recording.",
        "session",
    ),
    setting(
        "path",
        "Set the search directories for external commands and update the child process PATH.",
        "Inherits PATH, with (/bin /usr/bin) as a fallback.",
        "An rc list of directory paths. Use config browse environment.path to change or save the list live.",
        "session",
    ),
    setting(
        "cdpath",
        "Choose where relative cd and pushd targets are searched.",
        "('')",
        "An rc list of directory paths. An empty string stands for the current directory. Use config browse environment.cdpath to edit the list live.",
        "session",
    ),
    setting(
        "home",
        "Set the directory for a bare cd and the fallback for ~.",
        "Inherits HOME.",
        "A directory path. Use config browse environment.home to manage rc home, or environment.exported-home to manage HOME for child processes and native tilde expansion.",
        "session",
    ),
    setting(
        "HOME",
        "Set the home directory exported to child processes and used for native tilde expansion.",
        "Inherited from the environment. Native tilde expansion falls back to rc home when HOME is empty or unset.",
        "A directory path. Use config browse environment.exported-home to manage HOME live.",
        "session",
    ),
    Topic {
        related: &[("syntax", "quoting"), ("syntax", "command-substitution")],
        ..setting(
            "ifs",
            "Set the characters that split command substitution output into words.",
            "Space, tab, newline, and carriage return in native mode. Classic mode defaults to space, tab, and newline.",
            "A word containing delimiter characters, or () to avoid splitting. Use config browse environment.ifs to edit separators live.",
            "session",
        )
    },
    setting(
        "RCRS_DIALECT",
        "Choose the rc dialect for this shell invocation.",
        "plan9port",
        "plan9port or rakitzis. The --dialect option takes precedence.",
        "launch",
    ),
    setting(
        "RCRS_COMPAT",
        "Choose classic rc compatibility for this shell invocation.",
        "0",
        "1 for classic rc syntax. Command-line language mode options take precedence.",
        "launch",
    ),
    setting(
        "XDG_CONFIG_HOME",
        "Set the configuration root containing rcrs/rc.",
        "$HOME/.config",
        "A nonempty path. An empty or unset value uses the fallback.",
        "launch",
    ),
    setting(
        "XDG_STATE_HOME",
        "Set the state root containing the rcrs/history journal.",
        "$HOME/.local/state",
        "An absolute path. A relative, empty, or unset value uses the fallback.",
        "launch",
    ),
    setting(
        "RCRS_HISTORY_SIZE",
        "Set the number of history entries available in the interactive session.",
        "1000",
        "A nonnegative integer. Zero disables recording. Use config set history.capacity to change the live window. The inherited launch value also supplies the journal retention default.",
        "launch",
    ),
    setting(
        "RCRS_HISTORY_RETENTION",
        "Set the launch default for the shared history journal limit.",
        "Inherited history size, or 1000.",
        "A positive integer. Use config set history.retention to change the shared policy live. Lower values can prune old entries during compaction.",
        "launch",
    ),
    setting(
        "RCRS_HISTORY_PERSIST",
        "Enable or disable the history journal.",
        "1",
        "0 for memory-only history. Use config set history.persistence to change the live setting. Commands recorded in memory-only mode never get uploaded to the journal.",
        "launch",
    ),
    setting(
        "RCRS_TERMINAL_INTEGRATION",
        "Report prompt boundaries and working directories to the terminal.",
        "Automatic detection of known terminals.",
        "0 to disable integration at launch. Use config set system.terminal-integration to change the live policy.",
        "launch",
    ),
    setting(
        "NO_COLOR",
        "Disable terminal colors.",
        "Unset or empty. Color support is detected from the terminal.",
        "Any nonempty value disables color in automatic mode. Use config set appearance.color to change the live rcrs color policy.",
        "launch",
    ),
    setting(
        "appearance.theme",
        "Choose the theme for the interactive prompt.",
        "workbench",
        "Any registered theme name. Equivalent to theme use.",
        "next prompt",
    ),
    setting(
        "appearance.glyphs",
        "Use plain or Powerline glyphs in the prompt.",
        "plain",
        "plain or powerline. Legacy variable: rcrs_prompt_glyphs.",
        "next prompt",
    ),
    setting(
        "appearance.color",
        "Choose a color policy for rcrs.",
        "auto",
        "auto, off, ansi16, ansi256, or truecolor. Auto honors terminal detection and NO_COLOR.",
        "next prompt",
    ),
    setting(
        "system.terminal-integration",
        "Control OSC prompt and working-directory reports.",
        "auto",
        "auto, on, or off. Launch override: RCRS_TERMINAL_INTEGRATION.",
        "next prompt",
    ),
    setting(
        "appearance.prompt",
        "Set the primary and continuation strings used by the rc theme and rc_prompt segments.",
        "inherit",
        "A word list of primary and continuation prompt strings, or inherit. Legacy variable: prompt.",
        "next prompt",
    ),
    setting(
        "editor.keymap",
        "Select Emacs or vi editing keys.",
        "emacs",
        "emacs or vi. Legacy variable: rcrs_keymap.",
        "next prompt",
    ),
    setting(
        "editor.chord-timeout",
        "Time to wait for the next key in a chord, in milliseconds.",
        "400",
        "A positive integer in milliseconds. Legacy variable: rcrs_chord_timeout_ms.",
        "immediate",
    ),
    setting(
        "editor.prefix-hints",
        "Display automatic hints for key sequences.",
        "true",
        "true or false. Legacy variable: rcrs_prefix_hints.",
        "immediate",
    ),
    setting(
        "editor.external-command",
        "Command and arguments for editing drafts and rc.",
        "inherit",
        "Command words supporting {file}, {line}, and {column}, or inherit (VISUAL, EDITOR, or vi).",
        "immediate",
    ),
    setting(
        "picker.provider",
        "Choose the default function used by pick-provider.",
        "empty",
        "A defined function name, or empty to require an explicit provider. Legacy variable: rcrs_picker_provider.",
        "immediate",
    ),
    setting(
        "completion.matching",
        "Choose strict prefix or smart completion matching.",
        "strict",
        "strict or smart. Equivalent to complete matching.",
        "immediate",
    ),
    setting(
        "completion.option-prefix",
        "Control whether short and long option completions mix.",
        "strict",
        "strict or mixed. Equivalent to complete option-prefix.",
        "immediate",
    ),
    setting(
        "completion.trusted-directories",
        "Directories where bundled executable-backed completion providers may run.",
        "empty",
        "Absolute canonical directory paths; each entry covers its descendants. Empty permits passive completion only.",
        "immediate",
    ),
    setting(
        "history.private",
        "Stop recording subsequent command submissions in history.",
        "false",
        "true or false. Legacy variable: rcrs_history_private.",
        "next command",
    ),
    setting(
        "history.capacity",
        "Number of commands available for recall and suggestions in this terminal.",
        "1000",
        "A nonnegative integer. Zero stops recording and clears the in-memory window.",
        "immediate",
    ),
    setting(
        "history.retention",
        "Shared disk journal limit across terminals.",
        "1000",
        "A positive integer. Lower values prune older entries during later compaction.",
        "immediate",
    ),
    setting(
        "history.persistence",
        "Read and write the shared history journal.",
        "true",
        "true or false. Launch override: RCRS_HISTORY_PERSIST.",
        "immediate",
    ),
    setting(
        "navigation.autocd",
        "Change directory when a lone command word names an existing directory.",
        "false",
        "true or false. Legacy variable: rcrs_autocd.",
        "next command",
    ),
    setting(
        "environment.path",
        "Ordered directories used to find external commands.",
        "Inherited PATH",
        "Word list of directories. Updates both path and child process PATH.",
        "immediate",
    ),
    setting(
        "environment.cdpath",
        "Ordered directories searched by relative cd and pushd.",
        "Unset",
        "Word list of directories. An empty word represents the current directory.",
        "immediate",
    ),
    setting(
        "environment.home",
        "The rc home directory used by bare cd, prompt context, and fallback tilde expansion.",
        "Inherited HOME",
        "Single directory path. Legacy variable: home.",
        "immediate",
    ),
    setting(
        "environment.exported-home",
        "The HOME value passed to child processes and preferred for native tilde expansion.",
        "Inherited HOME",
        "Single directory path. Legacy variable: HOME.",
        "immediate",
    ),
    setting(
        "environment.ifs",
        "Characters used to split command substitution output into words.",
        "space, tab, newline, carriage return",
        "A word of delimiter characters, or empty to avoid splitting. Legacy variable: ifs.",
        "immediate",
    ),
];

const fn syntax(
    name: &'static str,
    summary: &'static str,
    details: &'static str,
    examples: &'static [&'static str],
    keywords: &'static str,
    related: Links,
    native_only: bool,
) -> Topic {
    Topic {
        name,
        category: Category::Syntax,
        summary,
        details,
        examples,
        keywords,
        related,
        setting: None,
        native_only,
    }
}

pub(super) const SYNTAX: &[Topic] = &[
    syntax(
        "quoting",
        "Use single quotes for text that should be taken literally.",
        "Double an apostrophe inside a single-quoted word. Native rcrs also accepts double quotes for literal words, with two double quotes spelling one inside the word. Dollar signs and backslashes stay literal inside either kind of quote. A caret joins words and expansions. Quote wildcard characters to keep them literal.",
        &[
            "echo 'How''s your father?'",
            "name=world; echo 'hello, '^$name",
            "echo '*'",
        ],
        "apostrophe literal escape string concatenation wildcard glob",
        &[
            ("syntax", "command-substitution"),
            ("syntax", "list-splicing"),
        ],
        false,
    ),
    syntax(
        "command-substitution",
        "Capture command output as rc words.",
        "A backquote followed by a braced command captures stdout and splits on $ifs. Bind $ifs in a scoped block to choose separators for one capture. Use $space, $tab, $nl, $cr, $nul or $defaultifs in native mode. An empty $ifs keeps nonempty stdout as one word. A failed producer skips the enclosing command in native mode. $bqstatus records the outcome.",
        &[
            "ifs=$nul { files=(`{find . -type f -print0}) }",
            "ifs=$nl { stamp=`{date +%F} }",
        ],
        "stdout capture strings backtick backquote ifs separators",
        &[("setting", "ifs"), ("syntax", "byte-pipe")],
        false,
    ),
    syntax(
        "byte-pipe",
        "Send stdout from one command to the stdin of another with |.",
        "A byte pipe carries text or binary data. Commands such as cat and sed read stdin. echo prints its arguments. In rcrs, use :to FORMAT to serialize a value for a byte pipe and :read FORMAT - to parse stdin.",
        &[
            "printf 'one\\ntwo\\n' | wc -l",
            ":read json settings.json |> :to json | cat",
            "cfg={{greeting: hello}}; :to rcrs $cfg | {:read rcrs - |> :get greeting |> :to rcrs}",
        ],
        "stdin stdout unix posix text bytes pipelines",
        &[
            ("syntax", "data-pipe"),
            ("syntax", "redirection"),
            ("command", ":to"),
            ("command", ":read"),
        ],
        false,
    ),
    syntax(
        "data-pipe",
        "Pass a typed result to the next command with |>.",
        "A data pipe appends the left command's result as the right command's last argument. It preserves lists, dictionaries, and scalars. Use :to FORMAT to write bytes and :read FORMAT - to parse bytes from stdin. Data pipes bind more tightly than byte pipes. Use an explicit serializer to send documents through a byte pipe. This operator requires rcrs mode.",
        &[
            ":read json settings.json |> :get {{server, port}} |> :to json",
            ":read json settings.json |> :to rcrs | cat",
            "cat settings.json | :read json - |> :get {{server, port}} |> :to json",
        ],
        "typed structured values pipe stdout stdin serialization conversion rcrs unix bytes",
        &[
            ("syntax", "byte-pipe"),
            ("syntax", "list-splicing"),
            ("command", ":to"),
            ("command", ":read"),
        ],
        true,
    ),
    syntax(
        "list-splicing",
        "Compose ordinary rc argument sequences and explicit structured collections.",
        "Parentheses concatenate ordinary rc argument sequences. Use $name to expand the sequence and $\"name to join its words with spaces. Double braces construct a structured collection that occupies one argument slot. Use *{$name} to unpack a collection one level or **{$name} to recursively project words.",
        &[
            "files=(a (b c)); args=(-v $files); echo $args",
            "files=(a (b c)); echo $\"files",
        ],
        "flatten nested lists spread expand unpack recursive join command arguments argv",
        &[("syntax", "quoting"), ("syntax", "data-pipe")],
        true,
    ),
    syntax(
        "redirection",
        "Redirect input or output to a file or another descriptor.",
        "Use < for input, > to overwrite, and >> to append. Use a bracketed descriptor for a stream other than the default. A here document with << supplies input until its delimiter line.",
        &[
            "cat < input > copy",
            "echo 'another line' >> log",
            "command >[2] errors",
            "cat <<END\nhello\nEND",
        ],
        "redirect stderr stdin stdout fd io heredoc descriptor append",
        &[("syntax", "byte-pipe"), ("syntax", "quoting")],
        false,
    ),
    syntax(
        "functions",
        "Define a shell function and call it by name.",
        "fn binds a function under a command name independent of variable bindings. Inside the body, $1 and subsequent numbers read positional arguments and $* reads them all. In rcrs, lam{...} captures variable values and is called through a variable expansion. :ref NAME returns a reference to a named function. fn NAME=VALUE creates a dynamically scoped named function from a callable body.",
        &[
            "fn greet {echo 'hello, '^$1}; greet world",
            "name=Alice; callback=lam{ echo $name }; name=Bob; fn greet=$callback; $callback; greet",
        ],
        "fn lambda lam user definition call positional arguments",
        &[("syntax", "command-substitution"), ("command", "return")],
        false,
    ),
];

pub(super) fn annotations(name: &str) -> (&'static str, &'static str, Links) {
    match name {
        "tutorial" => (
            "Choose a path for new command-line users or people who already use a shell. Run tutorial --help for optional AI coach configuration.",
            "learn onboarding lessons course walkthrough practice getting started",
            &[("syntax", "quoting"), ("syntax", "data-pipe")],
        ),
        "editor push-line" => (
            "The next prompt starts empty. The stashed draft returns after that prompt turn.",
            "save draft stash temporarily",
            &[
                ("action", "editor edit-buffer"),
                ("action", "editor browse-help"),
            ],
        ),
        "editor insert-last-word" => (
            "",
            "reuse argument repeat history last word",
            &[
                ("action", "editor history-previous"),
                ("action", "editor history-next"),
            ],
        ),
        "editor yank-pop" => (
            "",
            "previous cut kill ring paste clipboard older",
            &[
                ("action", "editor yank"),
                ("action", "editor browse-kill-ring"),
            ],
        ),
        "editor browse-kill-ring" => (
            "",
            "previous cut kill ring paste clipboard search",
            &[("action", "editor yank"), ("action", "editor yank-pop")],
        ),
        "editor edit-buffer" => (
            "",
            "edit draft external editor",
            &[("setting", "VISUAL"), ("setting", "EDITOR")],
        ),
        "editor inspect-through-cursor" => (
            "Evaluates the complete finite native |> prefix up to the cursor once in the live shell without submitting the draft.",
            "inspect pipeline stage preview capture cursor value",
            &[
                ("command", "editor inspection"),
                ("command", "editor state"),
            ],
        ),
        "editor browse-help" => (
            "",
            "discover documentation editor commands",
            &[
                ("command", "help browse"),
                ("action", "editor describe-key"),
            ],
        ),
        "editor describe-key" => (
            "The probe reads keys without running their binding. Press Ctrl-G to cancel.",
            "shortcut inspect binding explain",
            &[
                ("command", "help key"),
                ("command", "bind where-is"),
                ("action", "editor prefix-hints"),
            ],
        ),
        "editor prefix-hints" => (
            "",
            "continuations shortcuts which key prefix",
            &[("action", "editor describe-key"), ("command", "bind list")],
        ),
        "help" | "help browse" => (
            "",
            "documentation discovery describe commands topics",
            &[
                ("command", "help search"),
                ("action", "editor browse-help"),
                ("command", "help key"),
            ],
        ),
        "help search" => (
            "Search matches every query word. Exact names precede prefixes and keyword matches.",
            "lookup task phrases documentation discovery",
            &[("command", "help browse"), ("command", "help command")],
        ),
        "help key" | "bind where-is" => (
            "",
            "shortcut keymap find binding",
            &[("command", "bind show"), ("action", "editor describe-key")],
        ),
        ":to" | ":read" => (
            "",
            "serialization convert stdin stdout json yaml toml",
            &[("syntax", "data-pipe"), ("syntax", "byte-pipe")],
        ),
        "editor" => (
            "",
            "actions draft key bindings keyboard interactive line edit",
            &[
                ("action", "editor browse-help"),
                ("action", "editor describe-key"),
            ],
        ),
        "bind" => (
            "",
            "shortcuts key maps keys keymap chords keyboard",
            &[
                ("command", "bind where-is"),
                ("command", "help key"),
                ("setting", "rcrs_chord_timeout_ms"),
            ],
        ),
        _ => ("", "", &[]),
    }
}
