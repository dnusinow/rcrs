//! Fixed sample candidates for trying a frontend without invoking providers.
use crate::editor::Choice;

pub(in crate::editor) struct Sample {
    pub draft: &'static str,
    pub choices: Vec<Choice>,
    pub multiple: bool,
}

type Item = (&'static str, &'static str, &'static str);

const PATHS: &[Item] = &[
    ("src/", "Source directory", "Directories"),
    ("docs/", "Documentation directory", "Directories"),
    ("tests/", "Test fixtures", "Directories"),
    ("examples/", "Example configurations", "Directories"),
    ("assets/", "Project assets", "Directories"),
    ("README.md", "Project overview", "Files"),
    ("Cargo.toml", "Project manifest", "Files"),
    ("src/main.rs", "Application entry point", "Files"),
    (
        "docs/Getting started.md",
        "Guide with spaces in its path",
        "Files",
    ),
    ("tests/editor.rs", "Interactive editor tests", "Files"),
];

const BRANCHES: &[Item] = &[
    ("main", "Default branch", "Local"),
    ("develop", "Integration branch", "Local"),
    ("feature/menu-preview", "Try menu frontends", "Local"),
    ("feature/preferences", "Live configuration", "Local"),
    ("fix/keybindings", "Key binding fixes", "Local"),
    ("release/next", "Next release", "Local"),
    ("origin/main", "Remote default branch", "Remote"),
    ("origin/develop", "Remote integration branch", "Remote"),
];

const OPTIONS: &[Item] = &[
    ("--all", "Show all refs", "Selection"),
    ("--author", "Filter by author", "Selection"),
    ("--grep", "Filter by message", "Selection"),
    ("--since", "Include commits after a date", "Selection"),
    ("--oneline", "Compact history", "Format"),
    ("--graph", "Show branch topology", "Format"),
    ("--stat", "Display changed-file statistics", "Format"),
    ("--patch", "Show each patch", "Format"),
    ("--reverse", "Oldest commit first", "Order"),
    ("--max-count", "Limit the number of commits", "Order"),
];

const COMMANDS: &[Item] = &[
    ("config", "Browse live preferences", "Shell"),
    ("complete", "Configure completion", "Shell"),
    ("theme", "Choose prompt appearance", "Shell"),
    ("bind", "Manage key bindings", "Shell"),
    ("git", "Version control", "Utilities"),
    ("rg", "Search files", "Utilities"),
    ("find", "Find filesystem entries", "Utilities"),
    ("emacsclient", "Open an editor", "Utilities"),
];

const VARIABLES: &[Item] = &[
    ("home", "Home directory", "Shell"),
    ("path", "Executable search path", "Shell"),
    ("prompt", "Prompt strings", "Shell"),
    ("cdpath", "Directory search path", "Shell"),
    ("VISUAL", "External editor", "Environment"),
    ("EDITOR", "Fallback editor", "Environment"),
    ("TERM", "Terminal type", "Environment"),
    ("XDG_CONFIG_HOME", "Configuration directory", "Environment"),
];

const SETTINGS: &[Item] = &[
    ("Prompt theme", "appearance.theme", "Appearance"),
    ("Prompt glyphs", "appearance.glyphs", "Appearance"),
    ("Editing style", "editor.keymap", "Editor"),
    ("External editor", "editor.external-command", "Editor"),
    ("Chord timeout", "editor.chord-timeout", "Editor"),
    ("Matching", "completion.matching", "Completion"),
    ("Private history", "history.private", "History"),
    (
        "Automatic directory changes",
        "navigation.autocd",
        "Navigation",
    ),
];

const ACTIONS: &[Item] = &[
    ("backward-char", "Move left one character", "Movement"),
    ("forward-char", "Move right one character", "Movement"),
    ("backward-word", "Move to the previous word", "Movement"),
    ("edit-buffer", "Open the draft in an editor", "Editing"),
    ("kill-line", "Cut the rest of the line", "Editing"),
    ("undo", "Undo an edit", "Editing"),
    ("preferences", "Browse shell preferences", "Tools"),
    ("describe-key", "Inspect a key binding", "Tools"),
];

const THEMES: &[Item] = &[
    ("workbench", "Context-aware prompt", "Themes"),
    ("starship", "Programmable prompt", "Themes"),
    ("rc", "Classic rc prompt", "Themes"),
    ("agnoster", "Powerline-style prompt", "Themes"),
    ("atomic", "Compact prompt", "Themes"),
];

const FRONTENDS: &[Item] = &[
    ("stock", "Built-in menu", "Frontends"),
    ("ribbon", "Horizontal selector", "Frontends"),
    ("palette", "Ranked command palette", "Frontends"),
    ("grid", "Two-dimensional layout", "Frontends"),
    ("details", "Focused annotations", "Frontends"),
    ("finder", "Foreground fuzzy finder", "Frontends"),
];

const PROVIDERS: &[Item] = &[
    ("local", "Local development", "Development"),
    ("sandbox", "Isolated test environment", "Development"),
    ("preview", "Preview deployment", "Development"),
    ("staging", "Pre-production environment", "Deployment"),
    (
        "production-east",
        "Eastern production environment",
        "Deployment",
    ),
    (
        "production-west",
        "Western production environment",
        "Deployment",
    ),
];

pub(in crate::editor) fn sample(context: &str) -> Sample {
    let (draft, items): (_, &[Item]) = match context {
        "completion.path" | "picker.file" | "picker.directory" | "picker" => ("ls ", PATHS),
        "completion.command" => ("", COMMANDS),
        "completion.variable" => ("echo $", VARIABLES),
        "picker.preferences" | "picker.preferences.settings" => ("", SETTINGS),
        "picker.editor-actions" | "picker.preferences.binding-action" => ("", ACTIONS),
        "picker.preferences.theme" => ("", THEMES),
        "picker.preferences.menu" => ("", FRONTENDS),
        "picker.preferences.enum" => (
            "",
            &[
                ("strict", "Prefix matching", "Choices"),
                ("smart", "Flexible matching", "Choices"),
            ],
        ),
        "picker.provider" | "picker.preferences.provider" => ("deploy ", PROVIDERS),
        "picker.kill-ring" => (
            "",
            &[
                ("echo hello", "Previous cut", "History"),
                ("git status --short", "Previous cut", "History"),
                ("src/main.rs", "Previous cut", "History"),
            ],
        ),
        context if context == "completion.git" || context.starts_with("completion.git.") => {
            ("git switch ", BRANCHES)
        }
        _ => ("git log ", OPTIONS),
    };
    let choices = items
        .iter()
        .filter(|(_, _, group)| context != "picker.directory" || *group == "Directories")
        .map(|(label, description, group)| Choice {
            value: (*label).into(),
            display: (*label).into(),
            description: Some((*description).into()),
            group: Some((*group).into()),
        })
        .collect();
    Sample {
        draft,
        choices,
        multiple: matches!(context, "picker.file" | "picker.provider"),
    }
}
