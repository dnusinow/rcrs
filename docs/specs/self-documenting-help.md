# Self-documenting help

Status is proposed. Make `help` the starting point for discovering what
`rcrs` can do, how to invoke it, and what the current shell will do with a
particular key or command. Build on [keymaps and command help](keymaps.md),
the command picker, and help at the cursor. Share the documentation with
the [language server](language-server.md).

## One way into help

Bare `help` opens a help home when entered as a standalone, unredirected
foreground command at the terminal prompt. Include a search field and
starting points for editor actions, key bindings, shell settings, and
language syntax. Each starting point opens a filtered view of the help
browser. With a redirect, byte pipe, or no interactive terminal, write a
plain-text home to stdout. In a data pipe, return a list of the home topics
in the same record shape as search results. Open the UI only in the
standalone terminal case, even when the shell itself is interactive.

`editor browse-help` opens the same home from an in-progress draft. It is
available in the editor command picker and can be bound directly. Keep
`help browse` as the direct route to the searchable browser and keep
help at the cursor as the direct route to documentation for a command or
subcommand. An open help page can return to its originating search or jump
to a related topic. Closing help restores the draft, cursor, selection, and
editing mode. Enter on a help result opens its documentation.

## Search and describe

| Query | Behavior |
| --- | --- |
| `help search WORD ...` | Search the name, summary, keywords, and task phrases of documented topics. Return a compact list of matches at the prompt and structured results in a data pipe. Use `help browse WORD ...` to open the browser with the same search. |
| `help NAME [SUBTOPIC ...]` | Describe the resolved command. Keep the current readable topic at the prompt and the existing structured record in a data pipe. Include relevant examples, active direct shortcuts for editor actions, and related topics where available. |
| `help command NAME [SUBTOPIC ...]` | Request a command topic explicitly, including commands whose names match help subcommands. |
| `help setting NAME` | Show what the setting controls, its default or how that default is chosen, accepted values, and when it takes effect. Show the effective value when it is available in the current session. |
| `help syntax TOPIC` | Open a language topic such as quoting, byte versus data pipes, list splicing, or redirection. Include small, copyable examples and any relevant dialect differences. |
| `help key KEYS` | Describe a typed spelling such as `help key 'ctrl-x ctrl-e'`. Reuse `bind show` for resolution and link to the action or command topic. |
| `bind where-is COMMAND [ARG ...]` | Return the list of effective bindings that directly invoke the given words in the current keymap. Match the whole word sequence so `editor yank` and `editor yank-pop` are separate queries. Return an empty list when there is no binding. |

Search is case-insensitive. Match every query word against the searchable
fields. Rank exact names first, then name prefixes, then matches in other
fields. Break ties by topic name and category. Include task phrases so
`save draft` finds `editor push-line`, `reuse argument` finds `editor
insert-last-word`, and `previous cut` finds `editor yank-pop` and
`editor browse-kill-ring`. Search results include a name, category, and
summary. External executable names can be found through the existing
command inventory even when they have no local documentation.

## Learn keys while editing

`editor describe-key` asks the user to press a key or sequence, then shows
the effective action in the keymap active when the query opened. Use the
same key decoding, prefix and chord rules, and fallback order as ordinary
dispatch. The probe consumes the keys and never dispatches their commands.
Show the canonical key spelling, resolved action or command words, and
whether the binding came from a preset or user configuration. For an
unbound key, report the event received and its default behavior if any.
Ctrl-G cancels the probe. Users can inspect that key through `help key`.

The browser and command picker use the existing effective binding inventory.
A key overridden in the active map appears with the new action. A key
bound to a function appears with the function, even if that function calls
an editor action. For a binding in the completion overlay, explain whether
it comes from the overlay or falls back to the underlying editing map.

As a follow-up, show available continuations when the user pauses at an
ordinary prefix. For example, a configured Ctrl-X prefix can list Ctrl-E
for editing the draft. Derive hints from live bindings, dismiss them when
the sequence resolves, and leave existing chord deadlines intact. Provide
the hint action through the command picker even when the automatic popup
is disabled. [Emacs key help and which-key](https://www.gnu.org/software/emacs/manual/html_node/emacs/Key-Help.html)

## Shared documentation

Move the existing command and editor-action documentation behind a
Rust library interface that the shell and language server can both call.
Keep the catalog independent of terminal rendering, protocol, and command
evaluation. A topic is identified by its category and canonical name.
Categories are `command`, `action`, `setting`, and `syntax`. An action's
canonical name includes `editor`, as in `editor push-line`. Entries have a
summary and optional details, usage, examples, search phrases, and related
topics. Related topics refer to the same category and name pairs.
Settings also describe their default, accepted values, and whether they are
read at launch, startup, or during the session. Inherit defaults from
existing setting definitions where practical and check the sample `rcrc`
against them when adding settings.

Layer context over the same catalog. The shell can add effective shortcuts,
the current resolver result and shadowed entries, and available setting
values. A language-server request can attach a source definition or supply
a dialect and mode for the document. Record which facts are declarations,
live session observations, or documented defaults. Treat configuration
file provenance as optional until assignments and bindings record their
origin. Keep private variable values and arbitrary environment contents
out of the public documentation catalog.

The terminal help page, search preview, command picker, and LSP hover all
use the same entry. Keep existing `help list`, `help NAME`, `bind list`,
and `editor actions` data contracts. Additional fields are optional.
Examples are inert text. The help browser only opens documentation and
never evaluates a topic's command or example.

```rc
help search save draft |> emit json
help setting rcrs_chord_timeout_ms
help syntax data-pipe
help key 'ctrl-x ctrl-e'
bind where-is editor push-line |> emit json
```

## Implementation and acceptance

1. Share the catalog and add the help home, task search, and topic links.
   Check that `save draft` finds `push-line`, existing named topics keep
   their structured shape, and the same usage and examples reach the help
   browser, prompt presentation, and an analyzer query. Run bare `help`
   in a PTY, through a byte pipe, and through a data pipe. Check that only
   the standalone terminal invocation opens a browser.
2. Add settings and syntax topics. Check that a launch-only setting says
   when it takes effect, an unset setting shows its documented fallback,
   and a data-pipe topic explains how to move between typed data and text.
3. Add `describe-key`, `help key`, and reverse lookup. In a PTY, inspect a
   user override, a timed chord, an unbound key, and a completion overlay
   fallback. Bind a command with an observable side effect and verify that
   pressing its key in the probe leaves both the draft and the command
   state intact.
4. Add optional prefix hints. Test help alongside two configured Ctrl-X
   continuations and a timed chord. Confirm resizing, cancellation, and
   unmatched sequences leave ordinary editor dispatch intact.
