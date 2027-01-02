use std::ffi::OsStr;

macro_rules! editor_actions {
    ($( $action:ident, $name:literal, $description:literal; )+) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum EditorAction { $( $action, )+ }

        pub const ACTIONS: &[(&str, &str)] = &[ $( ($name, $description), )+ ];

        impl EditorAction {
            pub fn parse(name: &OsStr) -> Option<Self> {
                match name.to_str()? {
                    $( $name => Some(Self::$action), )+
                    _ => None,
                }
            }
        }
    }
}

editor_actions! {
    Submit, "submit", "Submit the current command or continue incomplete input.";
    BackwardChar, "backward-char", "Move back one character.";
    ForwardChar, "forward-char", "Move forward one character.";
    BackwardWord, "backward-word", "Move back one word.";
    ForwardWord, "forward-word", "Move forward one word.";
    BeginningOfLine, "beginning-of-line", "Move to the beginning of the line.";
    EndOfLine, "end-of-line", "Move to the end of the line.";
    BackwardDelete, "backward-delete", "Delete the previous character.";
    ForwardDelete, "forward-delete", "Delete the next character.";
    KillLine, "kill-line", "Save and delete the rest of the line.";
    BackwardKillLine, "backward-kill-line", "Save and delete to the beginning of the line.";
    KillWord, "kill-word", "Save and delete the following word.";
    BackwardKillWord, "backward-kill-word", "Save and delete the previous word.";
    SetMark, "set-mark", "Toggle a mark at the cursor for a selection.";
    QuoteRegion, "quote-region", "Quote the selected text as one rc word.";
    DeletePathComponent, "delete-path-component", "Cut the previous path component.";
    Yank, "yank", "Insert the last killed text.";
    YankPop, "yank-pop", "Replace the last yank with an older cut.";
    BrowseKillRing, "browse-kill-ring", "Search the kill ring and paste a selected cut.";
    BrowseEditorActions, "browse-editor-actions", "Search for an editor action and run it on the current draft.";
    InsertLiteralSpace, "insert-literal-space", "Insert a space without expanding an abbreviation.";
    TransposeChars, "transpose-chars", "Swap neighboring characters.";
    TransposeArguments, "transpose-arguments", "Swap neighboring shell arguments.";
    FormatDraft, "format-draft", "Format the current draft as one undoable edit.";
    Undo, "undo", "Undo the last buffer edit.";
    HistoryPrevious, "history-previous", "Move to an older command.";
    HistoryNext, "history-next", "Move to a newer command.";
    HistorySearch, "history-search", "Open incremental history search.";
    HistoryFzf, "history-fzf", "Search history with fzf and load the selected command.";
    HistoryAccept, "history-accept", "Insert the selected command from history.";
    ReplayNextHistory, "replay-next-history", "Submit the draft and load the next command from the recall snapshot.";
    InsertLastWord, "insert-last-word", "Insert the last history argument. Repeat to use an older entry.";
    PushLine, "push-line", "Stash the current draft and restore it after the next prompt turn.";
    PickFile, "pick-file", "Search for files or directories to insert as arguments.";
    PickDirectory, "pick-directory", "Search for a directory and change to it.";
    PickProvider, "pick-provider", "Open a picker backed by an rcrs function.";
    DirectoryBack, "directory-back", "Visit the previous directory on an empty draft or move back a word.";
    DirectoryForward, "directory-forward", "Visit the next directory on an empty draft or move forward a word.";
    EditBuffer, "edit-buffer", "Open the draft in an external editor and read it back.";
    InspectThroughCursor, "inspect-through-cursor", "Evaluate the finite native |> prefix through the cursor once and capture its value.";
    HelpAtCursor, "help-at-cursor", "Show documentation for the command at the cursor.";
    BrowseHelp, "browse-help", "Open the help browser.";
    Preferences, "preferences", "Open the preferences browser while keeping the current draft.";
    DescribeKey, "describe-key", "Read a key sequence and explain what it does.";
    PrefixHints, "prefix-hints", "List key sequences with ordinary prefixes in the current keymap.";
    Complete, "complete", "Complete the word at the cursor.";
    CompletionNext, "completion-next", "Select the next completion.";
    CompletionPrevious, "completion-previous", "Select the previous completion.";
    CompletionAccept, "completion-accept", "Apply the selected completion.";
    CompletionFilter, "completion-filter", "Filter the completion menu.";
    SearchBackwardDelete, "search-backward-delete", "Delete the last character of the current search.";
    AcceptSuggestion, "accept-suggestion", "Accept the full history suggestion.";
    AcceptSuggestionWord, "accept-suggestion-word", "Accept the next word of the history suggestion.";
    ForwardCharOrSuggestion, "forward-char-or-suggestion", "Accept the current suggestion or move forward one character.";
    ForwardWordOrSuggestion, "forward-word-or-suggestion", "Accept the next word of a suggestion or move forward one word.";
    ViNormal, "vi-normal", "Switch to vi normal mode.";
    ViInsert, "vi-insert", "Switch to vi insert mode.";
    ViAppend, "vi-append", "Insert after the current character.";
    ViInsertAtBeginning, "vi-insert-at-beginning", "Insert at the beginning of the line.";
    ViAppendAtEnd, "vi-append-at-end", "Insert at the end of the line.";
    ViNextWord, "vi-next-word", "Move to the beginning of the next word.";
    ViDeletePrefix, "vi-delete-prefix", "Wait for a vi deletion motion.";
    ViCancelMotion, "vi-cancel-motion", "Clear a pending vi deletion motion.";
    ViDeleteLine, "vi-delete-line", "Save and delete to the end of the current line.";
    ViDeleteEntireLine, "vi-delete-entire-line", "Save and delete the current line.";
    ViKillWord, "vi-kill-word", "Save and delete to the beginning of the next word.";
    ViYankAfter, "vi-yank-after", "Insert the last killed text after the cursor.";
    Cancel, "cancel", "Cancel the current overlay or clear the draft.";
    EofOrDelete, "eof-or-delete", "Exit on an empty buffer or delete the next character.";
    BrowserNext, "browser-next", "Select the next item in a browser.";
    BrowserPrevious, "browser-previous", "Select the previous item in a browser.";
    BrowserFirst, "browser-first", "Select the first item in a browser.";
    BrowserLast, "browser-last", "Select the last item in a browser.";
    BrowserAccept, "browser-accept", "Open or apply the selected item.";
    BrowserSearch, "browser-search", "Search or filter the browser.";
    PreferencesActions, "preferences-actions", "Open available preference actions.";
    PreferencesAdd, "preferences-add", "Add a key binding or abbreviation in preferences.";
    PreferencesPreview, "preferences-preview", "Try the highlighted menu frontend with sample candidates.";
    PreferencesNextPane, "preferences-next-pane", "Move to the next preferences pane.";
    PreferencesPreviousPane, "preferences-previous-pane", "Move to the previous preferences pane.";
    PreferencesToggle, "preferences-toggle", "Toggle the selected boolean preference.";
    PreferencesHelp, "preferences-help", "Show preferences navigation and shortcuts.";
    PreferencesClose, "preferences-close", "Close the preferences browser.";
    Ignore, "ignore", "Consume the key without changing the editor.";
}
