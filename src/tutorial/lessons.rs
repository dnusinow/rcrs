#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Track {
    Beginner,
    Experienced,
}

impl Track {
    pub(super) fn heading(self) -> &'static str {
        match self {
            Self::Beginner => "New to the command line",
            Self::Experienced => "New to rcrs",
        }
    }

    pub(super) fn lessons(self) -> &'static [Lesson] {
        match self {
            Self::Beginner => BEGINNER,
            Self::Experienced => EXPERIENCED,
        }
    }
}

pub(super) struct Lesson {
    pub title: &'static str,
    pub concept: &'static str,
    pub walkthrough: &'static str,
    pub example: &'static str,
    pub goal: &'static str,
    pub hint: &'static str,
    pub solution: &'static str,
    pub expected: &'static str,
}

const BEGINNER: &[Lesson] = &[
    Lesson {
        title: "Your first command",
        concept: "Start with a command name and give it words to work with.",
        walkthrough: "The shell reads your line and runs the command named by its first word. The remaining words are arguments. The echo command prints its arguments on one line.",
        example: "echo hello\necho hello terminal",
        goal: "Print hello rcrs on one line.",
        hint: "Put echo first, followed by two words.",
        solution: "echo hello rcrs",
        expected: "hello rcrs",
    },
    Lesson {
        title: "Files and folders",
        concept: "A relative filename is interpreted from your current directory.",
        walkthrough: "pwd prints the current directory, ls lists its entries, and cat prints a file's contents. The practice directory already contains notes.txt, words.txt, settings.json, and an examples folder. Use cd to change directories and cd .. to go back up.",
        example: "pwd\nls\ncat words.txt",
        goal: "Print the contents of notes.txt. It contains red, blue, and red on separate lines.",
        hint: "Pass the filename notes.txt to cat.",
        solution: "cat notes.txt",
        expected: "red\nblue\nred",
    },
    Lesson {
        title: "Make one argument",
        concept: "Single quotes keep spaces and punctuation inside a word.",
        walkthrough: "An unquoted space separates arguments. Single quotes let you include that space in one argument. Double an apostrophe inside a quoted word to keep it. Here printf reuses the format once per argument, so each word gets its own line.",
        example: "printf '<%s>\\n' two words\nprintf '<%s>\\n' 'two words'\nprintf '<%s>\\n' 'it''s ready'",
        goal: "Use printf to print <we're ready> on one line with the angle brackets.",
        hint: "Use '<%s>\\n' as the format, then give printf a single quoted argument.",
        solution: "printf '<%s>\\n' 'we''re ready'",
        expected: "<we're ready>",
    },
    Lesson {
        title: "Name a list",
        concept: "Use parentheses to store several words under one name.",
        walkthrough: "Assign with name=value. Parentheses make a list, and $name reads the stored value. A flat list of words can supply multiple arguments to a command. Semicolons let you put separate commands on the same line.",
        example: "trees=(oak pine)\nprintf '%s\\n' $trees",
        goal: "Store red and blue in a list and print one word per line with printf.",
        hint: "Try colors=(red blue). The argument $colors reads the list.",
        solution: "colors=(red blue); printf '%s\\n' $colors",
        expected: "red\nblue",
    },
    Lesson {
        title: "Connect commands",
        concept: "A pipe sends one command's output to the next command.",
        walkthrough: "Use | to pass bytes from the first command to the next command's standard input. grep keeps lines that match its argument. sort -u sorts lines and keeps each distinct line once.",
        example: "cat notes.txt | grep red\ncat notes.txt | sort -u",
        goal: "Print the one blue line from notes.txt using a pipe.",
        hint: "Start with cat notes.txt, then pipe to grep blue.",
        solution: "cat notes.txt | grep blue",
        expected: "blue",
    },
    Lesson {
        title: "Read structured data",
        concept: "A data pipe passes a value with its structure intact.",
        walkthrough: ":read json loads a file as structured data. Use |> to pass that value into the last argument of the next command. :get selects a field, and :to json prints the resulting value. JSON output keeps string quotes visible.",
        example: ":read json settings.json |> :get project |> :to json",
        goal: "Read settings.json and print its ports field as JSON. It should show [80,443].",
        hint: "Keep :read json settings.json and :to json. Change the field selected by :get.",
        solution: ":read json settings.json |> :get ports |> :to json",
        expected: "[80,443]",
    },
    Lesson {
        title: "Make a command of your own",
        concept: "A named function packages a command you want to reuse.",
        walkthrough: "Use fn to name a function, put its commands in braces, and call it by name. Inside the function, $1 reads the first argument. A caret joins parts into a single word. At the rcrs prompt, run help for the browser or help search to find features by what you want to do.",
        example: "fn greet { echo 'Hello, '^$1 }\ngreet Ada",
        goal: "Define a greeting function and call it for Sky to print Hello, Sky.",
        hint: "Reuse the function in the example and give it Sky as the argument.",
        solution: "fn greet { echo 'Hello, '^$1 }; greet Sky",
        expected: "Hello, Sky",
    },
];

const EXPERIENCED: &[Lesson] = &[
    Lesson {
        title: "Quote and concatenate",
        concept: "Quote strings with apostrophes and concatenate with a caret.",
        walkthrough: "Use single quotes for literal text, and double an apostrophe to include it inside a quoted word. Put a caret between an expansion and adjacent text when you want a deliberate join. Use printf with a visible wrapper to see the resulting argument boundary.",
        example: "suffix=txt\nprintf '<%s>\\n' 'owner''s notes.'^$suffix",
        goal: "Use an expansion for the suffix and print <it's ready.log> as one argument.",
        hint: "Store log in suffix, then join the literal prefix to $suffix with ^.",
        solution: "suffix=log; printf '<%s>\\n' 'it''s ready.'^$suffix",
        expected: "<it's ready.log>",
    },
    Lesson {
        title: "Expand nested lists deliberately",
        concept: "List literals preserve structure until you project them into words.",
        walkthrough: "Double braces construct structured lists with nested values. Use **{$name} when you want to flatten a nested list recursively. Use $\"name to flatten and join the words with spaces into one argument.",
        example: "trees={{oak, {{pine, elm}}}}\nprintf '<%s>\\n' **{$trees}\nprintf '<%s>\\n' $\"trees",
        goal: "Store red as a word and blue and green as a nested list. Flatten the result and print one word per line.",
        hint: "Use the shape {{red, {{blue, green}}}} and the **{...} expansion with printf.",
        solution: "colors={{red, {{blue, green}}}}; printf '%s\\n' **{$colors}",
        expected: "red\nblue\ngreen",
    },
    Lesson {
        title: "Control command substitution",
        concept: "Choose separators for a capture with a scoped ifs block.",
        walkthrough: "Backquotes capture stdout and split it using ifs. Wrap a capture in a scoped block such as ifs='' { ... } to override separators temporarily without changing the caller's ifs. An empty ifs keeps nonempty output as one word. Use $nl for lines or $nul for NUL-delimited filenames. A failed producer skips the enclosing command.",
        example: "label=`{printf '%s' 'north coast'}\nprintf '<%s>\\n' $label\nifs='' { label=`{printf '%s' 'north coast'} }\nprintf '<%s>\\n' $label",
        goal: "Capture the string red blue from printf without splitting, then print <red blue> as one argument.",
        hint: "Wrap label=`{printf '%s' 'red blue'} in a scoped ifs='' { ... } block.",
        solution: "ifs='' { label=`{printf '%s' 'red blue'} }; printf '<%s>\\n' $label",
        expected: "<red blue>",
    },
    Lesson {
        title: "Project a value into argv",
        concept: "Use **{...} to pass a structured result as ordinary command arguments.",
        walkthrough: "A dictionary uses double braces and comma-separated key-value pairs with a colon after each key. :get takes its path first and the value last. When :get returns a string, **{...} projects it into one argument, keeping embedded spaces intact.",
        example: "cfg={{label: 'north coast'}}\nprintf '<%s>\\n' **{:get label $cfg}",
        goal: "Build a dictionary with site set to Pine Grove. Pass the field to printf as a single argument to print <Pine Grove>.",
        hint: "Use cfg={{site: 'Pine Grove'}} and **{:get site $cfg}.",
        solution: "cfg={{site: 'Pine Grove'}}; printf '<%s>\\n' **{:get site $cfg}",
        expected: "<Pine Grove>",
    },
    Lesson {
        title: "Compose byte and data pipes",
        concept: "Choose a pipe according to what the next command reads.",
        walkthrough: "Use | for commands that expect stdin and |> for commands that accept an incoming typed value as their last argument. Data pipes bind more tightly than byte pipes, so they can be combined directly. :to json writes JSON text and :read json - parses JSON from stdin.",
        example: ":read json settings.json |> :get ports |> :to json | cat\ncat settings.json | :read json - |> :get project |> :to json",
        goal: "Read settings.json through cat, parse it from stdin, and emit the ports field as JSON.",
        hint: "Pipe cat into :read json - and end the data pipeline with :to json.",
        solution: "cat settings.json | :read json - |> :get ports |> :to json",
        expected: "[80,443]",
    },
    Lesson {
        title: "Return a value from a function",
        concept: "A function can return structured data through yield.",
        walkthrough: "A function can print through stdout and can also supply a typed result with yield. A data pipe forwards that result. :count accepts a list and reports how many items it contains. An ordinary external byte pipeline reads stdout. In native mode, lam{...} captures visible variable values. Invoke a lambda through its variable expansion, or use fn NAME=VALUE to install its body as a dynamically scoped named function. :ref NAME obtains a first-class reference to a named function.",
        example: "fn choices { yield {{oak, pine, elm}} }\nchoices |> :count |> :to json\nname=Alice; callback=lam{ echo $name }; name=Bob; fn greet=$callback; $callback; greet",
        goal: "Define a function that yields a list of two colors. Call it and use a data pipe to print the count as JSON.",
        hint: "Put yield {{red, blue}} in the function body. Pipe the function call to :count and then :to json.",
        solution: "fn colors { yield {{red, blue}} }; colors |> :count |> :to json",
        expected: "2",
    },
    Lesson {
        title: "Find features as you work",
        concept: "Use the same help catalog from the prompt and in a script.",
        walkthrough: "Open help at the prompt and type a task such as save draft. The search results contain editor actions and command topics. help syntax is useful when porting a command. A data pipe can extract a field for scripts or tools.",
        example: "help search save draft\nhelp syntax data-pipe |> :get name |> :to json",
        goal: "Look up the quoting syntax topic and emit just its name as a JSON string.",
        hint: "Use help syntax quoting, then pass the topic to :get name and :to json.",
        solution: "help syntax quoting |> :get name |> :to json",
        expected: "\"quoting\"",
    },
];
