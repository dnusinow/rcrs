# Preferences TUI

The stock preferences browser supports live scalar and menu route edits,
local overrides, theme previews, atomic undo, programmable settings search
and routed value selectors, including dedicated key binding and abbreviation
editors, external editor commands, rc prompt strings, provider selection,
interactive menu frontend previews, live history policy controls, color
depth previews, terminal integration controls, and shell environment word lists.
The terminal preferences editor uses the
[live configuration](live-configuration.md) service. The editor should make
common configuration changes quick, give their effects immediate visibility,
and keep the user's single `rc` file freely editable. A future graphical
editor can use the same settings registry and transaction interface.

## Open preferences

Run `config` at an interactive shell prompt to open preferences. Make
`config browse [GROUP|KEY]` an explicit entry point that can open the whole
browser, a category, or an individual preference. For example,
`config browse appearance.theme` opens the theme selection directly.

Expose `editor preferences` as a named action in the existing Alt-X editor
action picker. A user can open preferences halfway through typing a command
and return to that draft. Allow the action to be bound in the usual way.
Here is one possible Emacs-style binding.

```rc
bind emacs 'ctrl-x p' editor preferences
```

No default global shortcut is needed initially. The prompt command, command
picker, and the setting pages in `help` provide discoverable entry points.
A help setting page can offer an Edit preference action when the setting is
writable. Opening it preserves the help browser's previous view and search.

Bare `config` in a redirected or piped invocation behaves like `config list`,
including structured results in a data pipe. Open the TUI only as an active
native interactive terminal operation, either through a standalone unredirected
foreground command or the editor action. `config browse` reports an error
when a terminal view cannot be opened. Query and mutation commands from the
live configuration service keep their existing proposed behavior.

Opening from the line editor suspends its interaction, retaining the draft,
cursor, undo history, selection, kill ring, and applicable editing mode. Use
the existing terminal restoration and foreground-job handling. Closing the
TUI redraws the current prompt with the effective settings and resumes the
draft without submitting it. If the editing style changed, restore the draft
using the new style according to the live configuration transition rules.

## Main view

Use a searchable, categorized settings browser. The initial focus is the
settings list, with All selected in the category list. The categories
remain available while scrolling a long list. Each setting shows its friendly
label, effective value, control, and any relevant source or problem. Show the
description of the selected setting below the list, with detailed provenance
and advanced operations available on demand.

Example at a typical terminal width.

```text
 Preferences                                  Saved scope: Shared
 Search  [                              ]

  [All]                Appearance
   Appearance          › Prompt theme                  Starship    >
   Editor                Prompt glyphs                 Plain       >
   Completion
   History             Editor
   Navigation            Editing style                 Emacs       >
   System                Chord timeout                 120 ms      >
                         Automatic prefix hints        [x]

                       Prompt theme
                       Choose the theme for your interactive prompt.
                       Source: Saved preference in rc
                       Saved: starship    Startup: workbench

 / Search   Tab Switch pane   Enter Edit   a Actions   Esc Close
```

The right pane scrolls. Category headings are meaningful group labels, and
selected settings stay identified by their stable setting IDs as contents
change. A source label or marker is especially useful when a preference is
local, pending, inherited, or launch-only. A selected row's detail includes
its current effective value, saved value (or absence), startup value, and any
local override. When available, add the canonical setting ID, underlying
variable or command, timing, and application error. Help can provide the
longer explanation without crowding the main list.

On narrower terminals, collapse the sidebar into a single category selector
and show a one-column setting list. On short terminals, prioritize the
selected row, value editor and controls, with the detailed description in an
on-demand view. Keep the same selection, search query, scroll position and
in-progress text when resizing. Truncate using terminal-cell and grapheme
widths and wrap long descriptions. Every essential control remains reachable
at 40 columns by 10 rows. Unicode decorations have plain-text alternatives.

The stock browser uses the active theme's ordinary text, selected,
description and diagnostic styles. Reuse the shared rendering primitives for
rows and literal spans. Provide contrast fallback and explicit text indicators
for focus, toggles, scope, pending state and errors, so the browser remains usable with color suppressed. Fall back to the textual
`config` interface when the terminal lacks interactive input or reliable
redraw capabilities, including a typical `TERM=dumb` environment.

## Search and navigation

Search globally from any category using `/` or by focusing the search field.
Match setting labels, descriptions, canonical IDs, legacy names, aliases and
keywords with the shared help ranking where appropriate. Case-insensitive,
unordered query terms let `vi`, `editor.keymap`, or `editing style` find the
same preference. Results retain their group labels. Selecting a category
clears global search and shows that category's full list. An empty result
includes a way to clear or edit the query.

Preferences search also participates in the existing programmable menu
framework. Register `picker.preferences.settings` as the context for finding
a preference. The stock route presents the normal search field and results in
the preferences view. Resolve any explicitly configured frontend through the
same menu routing and selection engine used by completion and the editor
action picker. The `/` command opens or focuses that search. A frontend can
provide its own filter, navigation, layout, and foreground bindings.

The search source includes every available setting and searchable informational
setting, with a stable candidate ID mapped privately to the setting ID. A
candidate provides the friendly label and canonical setting ID (for example,
`Editing style [editor.keymap]`), group, and description. The stock search
can rank the full metadata. A frontend receives only this candidate data,
using the existing menu snapshot contract. Accepting a candidate opens its
value editor and reveals its settings row on return. Read-only settings open
their details. Cancellation
returns to the previous focused setting, category and query. The search
selection itself never changes a preference.

For example, the existing [finder frontend](../../examples/menus/finder.rc)
can use `fzf` to find preferences. Add this route to the programmable portion
of `rc` after sourcing its frontend definition (here, installed beside `rc`).

```rc
. $home/.config/rcrs/finder.rc
menu use picker.preferences.settings finder
```

Open Preferences, press `/` to search, then use the finder's existing Ctrl-T
binding to hand the candidates to `fzf`. Search by label, setting ID or
category, and accept a result to open its editor. The frontend returns
an accepted candidate ID using the same protocol it uses for completion.
The preferences browser owns the terminal handoff and the selection callback.
Escaping `fzf` returns to the search, and an unavailable or failing frontend
falls back to the stock search with a diagnostic through the normal menu
recovery path. Settings-search routing is part of the initial TUI.

| Default input | Behavior |
| --- | --- |
| `Up` / `Down`, `Ctrl-P` / `Ctrl-N` | Move between settings, categories or choices in the focused pane. |
| `j` / `k` | Optional stock navigation equivalents while a list has focus. |
| `Tab` / `Shift-Tab` | Cycle focus between search, category and setting panes. |
| `/` | Open or focus global preference search using its configured picker frontend. |
| `Home` / `End`, page keys when decoded | Jump within the focused list. |
| `Enter` | Open the selected setting's editor or confirm an edit. |
| `Space` | Toggle the selected boolean in the settings list, or confirm the highlighted choice when a value selector has focus. |
| `a` | Open the selected setting's actions or the browser actions when category/search has focus. |
| `?` | Show shortcuts and documentation for the current view. |
| `Esc` | Cancel an unconfirmed editor, clear/exit search, or close the main view, one level at a time. |
| `q` | Close from the main navigation view. |
| `Ctrl-C` | Close preferences, discarding the pending edit and preview. |
| `Ctrl-Z` | Cancel any temporary runtime preview, suspend with normal terminal recovery, and refresh values on resume. Keep the unconfirmed field text. |

Use ordinary text-entry keys and paste inside search and value fields. For
example, `j`, `q`, `?`, and `a` enter text while a search or text editor has
focus. `Enter` in search opens the selected setting's editor directly.
Merely moving focus, opening a control or resizing never saves a preference.
Show only the keys applicable to the current view and resolve the hints using
the active bindings.

Introduce a `preferences-browser` binding map, comparable to `help-browser`
and `theme-browser`. Reuse the existing decoded events, browser actions and
chord dispatcher. Add named preference-specific actions for opening the focused
control, showing its actions, and confirming or cancelling an edit where
existing browser actions are insufficient. `bind list`, `help key`, and
`editor describe-key` should understand the new map. Retain an interrupt and
terminal recovery path even while changing key bindings or editing styles.

## Value editors

Derive basic controls from each setting's registered type and constraints.
A setting can supply a specialized preview or editor when it needs one. Use
its actual effective value as the initial selection. Show the current saved
value alongside it when they differ.

| Setting type | Control |
| --- | --- |
| Boolean | Checkbox with checked and unchecked text equivalents. Enter opens an On/Off selector. Space toggles directly from the settings list. |
| Enum | A focused list of labeled choices. Enter saves the highlighted choice. |
| Named registry reference | Searchable choice list populated from the session's theme, menu or provider registry. Display availability and a preview where supported. |
| Integer or duration | Editable field with units and bounds. Parse and validate the complete field before committing. |
| String or command words | A quoted text field or argument-aware list editor. Show argument boundaries and distinguish empty strings, empty lists and unset values. |
| List or mapping | A collection editor with focused Add, Edit, Remove and reorder actions as supported by the adapter. |
| Launch-only or unavailable setting | Readable value, reason, and existing launch or configuration instructions. Enable editing when a live adapter is defined. |

An enum with two choices uses a selector so users can inspect the options
and current choice before pressing Enter. For larger theme or menu inventories,
reuse searchable browser behavior. Integer fields report validation errors
beside the input and retain the entered text for correction. String and list
editors pass structured values to the service. Shell-like spellings can be
parsed as inert data for entry convenience, but are never evaluated.

### Theme selection

Theme selection merits a richer editor. Reuse the existing theme browser,
including name filtering, available theme definitions, and preview rendering.
Supply the current appearance and shell context through the existing theme
preview path, render primary, right and continuation prompts, and resize the
sample with the terminal. Use illustrative context where real context is
unavailable. Let programmable theme and Starship failures use their existing
fallback behavior and show any diagnostic next to the preview.

```text
 Preferences / Appearance / Prompt theme
 Search  [                               ]

   workbench                    Current, startup
 › starship
   atomic
   rc

 Preview
 ~/src/rcrs  main  ❯ cargo test

 ↑↓ Select   / Search   Enter Save   Esc Back
```

Highlighting a theme renders its preview in the view. It does not write the
configuration or change the active prompt selection. Accepting the choice
applies it and returns to the Appearance list. The browser's own colors then
redraw from the newly effective theme. Escape returns to the current theme.
Prompt glyph settings can reuse the same preview with alternate glyphs.

### Terminal appearance

The color policy selector previews the active theme's prompt, syntax colors,
and completion styling at the highlighted color depth. It displays the
resolved depth, including when automatic mode resolves to off. Accepting
the choice redraws the live interface with that policy. Terminal integration
has an automatic, on, and off selector whose details show whether integration
is supported and active for the next primary prompt.

For context-sensitive settings such as completion matching, short examples in
the details panel explain the behavioral difference. Add richer previews when
an existing subsystem can evaluate an example without running a real command
or mutating another part of the user's session.

## Saving and temporary changes

The default scope is **Save for all following terminals**. A confirmed edit
immediately validates, persists and applies through the live configuration
service. There is no whole-window Apply button or unsaved master form. Each
confirmed edit is a small transaction. A successful change updates the
current view immediately, writes only the relevant entries in `rc`, and is
observed by all following sessions. The view remains open for more edits.

For a text field or choice list, editing and navigating produce a private,
unconfirmed value until Enter (or Space in an unfiltered choice selector).
Space on a checkbox in the settings list is also explicit confirmation. This is especially important for history privacy and keymap
changes. When an adapter supports a genuine runtime preview, use the service's
temporary preview scope. Discard it when the editor closes or the choice is
cancelled. Restore the underlying preference using the latest accepted saved
revision at that point.

Once a change has been confirmed successfully, closing preferences leaves it
in effect. Display a brief status message such as `Saved · Applied live` and
indicate the shared scope, or `Applied · This terminal` for local changes.
Following terminals adopt the new value, and terminals with explicit local
overrides retain their respective values. A failed save or validation leaves the effective value
unchanged and keeps the editor open with the attempted value and error.

The selected setting's actions provide explicit control of its scope and
source. Show only relevant operations.

| Action | Effect |
| --- | --- |
| Edit and save | Open the normal editor and persist the confirmed value. Clears this terminal's local override for that key. |
| Change this terminal only | Open the same editor in clearly labeled session scope. Confirmation applies `config try` and leaves the file intact. |
| Save current local value | Make this terminal's local override the shared saved preference. |
| Follow saved preference | Remove the local override through `config follow`. |
| Reset saved preference | Remove the saved key and this terminal's local override through `config reset`. Show the value this terminal would return to. Other following terminals return to their own startup baselines. |
| Undo last saved change | Reverse the most recent successful save made in this browser, using an expected-value check. |
| View documentation | Open the corresponding help setting page and return to the same setting. |
| Edit rc in external editor | Open the current configuration file, at the entry location when available. |

A setting inherited from startup displays that fact, even when it differs
from the built-in default. `Reset saved preference` explains that it will
reveal the startup configuration. Show the built-in default in details where meaningful. To choose
that value explicitly, use the normal value editor. A local override can be
saved even if its effective value is already the one displayed.

Undo records the previous saved value or absence and the previous local
override for this key. It reverses that transaction through the shared service
and restores the initiating terminal's former override where applicable.
If an intervening operation changed the initiating terminal's local override,
retain that explicit local change and explain the resulting scope. An undo
of the saved value conflicts if it has since changed in another terminal.
Undo changes future behavior, and the history privacy setting illustrates
that it cannot retroactively record or remove commands. A single last-save
undo per browser invocation is sufficient initially.

When running with `-p`, label the preferences view `This terminal only`.
Offer session-local changes and removal of local overrides through `config
follow` for available settings. Persistent actions remain disabled with a concise explanation.
Under a write failure, such as a read-only `rc`, offer the explicit session-only
operation as an alternative while retaining the failed edit's value.

## External edits and concurrent sessions

Keep the live service observing the file while the preferences view is open.
A different terminal or manual editor can change preferences at any time.
Refresh values and choices in the view without losing selection or search.
An external edit to an unrelated preference must leave a focused value editor
and its unconfirmed input intact. Display the latest saved and effective value
for a setting with an active local override.

Capture the expected saved presence and value when opening an edit. A save
patch is conditional on that expected value for the settings it changes.
When another writer changes the same key, retain the user's unconfirmed input
and present the conflict. The dialog might appear as follows.

```text
 Editing style changed in another terminal.

 When editing began     Emacs
 Saved now              Vi
 Your edit              Emacs

 › Keep latest
   Save my choice
   Use my choice in this terminal
   Back to editing
```

`Keep latest` drops only the pending edit. `Save my choice` retries with the
latest displayed expected value, so another intervening change can still
produce a conflict. Session-only applies the typed value without altering the
saved preference. `Back` keeps editing and the original conflict context.
A refresh after an external write updates shared preferences according to the
same precedence rules as a normal shell prompt.

Offer an `Edit rc` action from the main browser actions. Use the existing
`VISUAL` / `EDITOR` selection and foreground terminal handoff, passing the
configuration path as a single argument and supported line/column placeholders
when an exact source location is available. On return, refresh the profile,
validate it and remain in preferences. A changed preferences block applies
live. Ordinary startup code edits are reflected by an unobtrusive notice
that they will run on the next startup or explicit source. A malformed block
shows the service's error and last accepted values, with a route back to
`Edit rc`. Session-local edits remain available while saved changes are blocked.

## Coverage and collection editors

The first usable screen supports all initially writable settings in the live
configuration specification, using the same registry. Group them as follows.

| Group | First writable settings |
| --- | --- |
| Appearance | Prompt theme, prompt glyphs, prompt strings, terminal colors. |
| Editor | Editing style, chord timeout, prefix hints. |
| Completion | Matching behavior, short/long option-prefix behavior. |
| History | Private history mode, interactive capacity, shared journal retention, and persistence. |
| Navigation | Automatic directory changes. |
| Environment | Discoverable shell variables, conventional search lists, home directories, and substitution separators. |
| System | Terminal integration and read-only information such as dialect, compatibility mode, terminal capabilities, and storage locations. |

Display other documented settings as searchable information once the registry
can report them. Legacy environment and launch settings gain controls as their
live adapters are implemented. The TUI should never advertise a setting as
live-editable merely because it appears in the help catalog.

Dedicated collection categories make larger collections practical to manage.

The History category offers numeric editors for the recall window and journal
retention, alongside the persistence and privacy toggles. The retention editor
explains that later compaction can discard old durable entries and offers only
shared edits. Capacity and persistence also offer local overrides. Storage
errors are visible in the persistence setting; the user can retry by selecting
On again or refreshing the profile.

- **Key bindings.** List effective keymaps and bindings including presets and
  legacy entries. Search by physical key, command, or editor action. Capture
  decoded keys or timed chords using the existing describe-key and chord
  mechanisms. Choose an editor action from the action catalog, or enter
  an explicit command and argument list. Check conflicts using the binding
  registry, show the existing binding that would be replaced, and make
  changing or resetting one sequence an individual transaction. Offer the
  same recovery behavior as the editor. Reserved interrupt keys remain safe.
  In the bindings category, `n` adds a binding. Select the keymap and press
  the key sequence, followed by Ctrl-G. Ctrl-T on the keymap screen accepts
  typed key names. In the binding editor, Ctrl-Y selects an editor action,
  Ctrl-T toggles chord behavior, and Ctrl-O/Ctrl-K add/remove arguments.
  Ctrl-R selects inheritance, revealing the preset or legacy binding.
- **Abbreviations.** Show trigger and expansion pairs. Add, edit or remove
  one entry and demonstrate the literal expansion. Preserve whitespace and
  rc quoting in the expansion. Validate duplicate triggers and distinguish an
  entry inherited from startup from a saved override or removal. In the
  abbreviations category, `n` adds a trigger and Ctrl-R in its value editor
  toggles removal. Reset restores that trigger's startup expansion.
- **Completion and picker menus.** The `menu` category includes independent
  route settings and shows the winning frontend and its source. Choose among
  registered frontends, remove an explicit route to reveal the inherited
  frontend, or select stock explicitly. A change to Git completion leaves
  file picker and command palette routing intact. Ctrl-T over a highlighted
  frontend opens an interactive sample of that menu in the edited context.
  For inheritance, resolve the hypothetical parent route as if the exact
  route were removed. Use the real frontend definitions, matcher, annotator,
  renderer, update callbacks and foreground bindings, with fixed sample
  candidates and a disposable draft. The program receives `preview true`
  in the menu snapshot. For example, a branch completion preview offers
  sample local and remote branches and the finder can open fzf normally.
  Accepting a sample returns to the route editor with a status message.
  Escape or an error returns to the pending selection, and only confirming
  that selection changes the route. The preview does not run a candidate
  provider or insert a sample into the user's draft.
- **External editor and prompt strings.** The argument-aware list editor
  preserves spaces, empty words, and argument boundaries. Tab selects a word,
  Ctrl-O and Ctrl-K add and remove words, Ctrl-B and Ctrl-F move them, and
  Ctrl-R toggles inheritance. `editor.external-command` manages VISUAL;
  `appearance.prompt` manages the primary and continuation strings. The default
  picker provider selector offers the functions available in the current shell.
  Extend the list editor to other settings as their live adapters become available.
- **Shell environment.** The Environment category discovers existing ordinary
  shell variables. Press `n` to add a variable by its exact name. The ordered
  word editor supports literal scalar strings and rc word lists, with
  specialized colon-separated list editing for conventional variables such
  as `MANPATH`, `PYTHONPATH` and `PKG_CONFIG_PATH`. `PATH` uses the paired
  rc search path adapter. Ctrl-R explicitly
  unsets the variable, while Reset restores the session's startup value.
  Separator fields use JSON character escapes such as `\t`, `\n`, `\r`,
  `\u0020` (space), and `\u0000` (NUL) so that control characters are visible
  and editable. Applying a change uses the same shared or local scope as
  other live preferences.

Each collection editor depends on the corresponding live adapter having defined
atomic validation, saved entry identity, and reset/inheritance behavior.
Programmable theme layouts, rc functions, hooks, executable providers and
custom menu definitions remain accessible through their existing commands and
`Edit rc`. Higher-level editors for those objects can be introduced when a
practical use case defines their editing contract.

## Rendering, extensibility and future GUI

Build the stock view in `src/editor` using the help browser's input dispatcher,
terminal management and rendering, with a session-side adapter to the shared
preferences service. The browser owns focus, query, expanded controls and
unconfirmed fields. The preferences service owns setting definitions,
validation, revision tracking, saving, runtime application and local
scope. The shell's native data representation carries typed values through
this boundary. No frontend constructs shell source to save configuration.

The frontend contract should expose read-only setting snapshots, dynamic
choices with stable IDs, availability and origin, and the current revision.
User-initiated operations request a local or saved patch, reset/follow,
validation, preview or rollback. The service returns the resulting snapshot,
changed IDs, and typed errors or conflicts. The browser displays those
results, without predicting that an operation succeeded from its visual state.
The session loop applies invalidations and handles terminal recovery.

Support rebindable navigation and themeable presentation in the stock TUI.
Use the existing programmable menu framework for the settings finder
(`picker.preferences.settings`) and finite value selectors. A preference
value editor routes `/` to `picker.preferences.theme` for themes,
`picker.preferences.enum` for other finite choices, and
`picker.preferences.menu` for menu frontend choices. The binding editor's
Ctrl-Y action selector uses `picker.preferences.binding-action`, and the
provider selector uses `picker.preferences.provider`. A custom selector uses
the same filtering and foreground bindings as the settings finder, with the
normal context hierarchy. Accepting a value makes it the pending choice in
the editor, which still requires explicit confirmation to apply it. The caller owns the selected setting and
maps the accepted candidate ID to a typed value. Confirm the chosen value
through the same service. Keep a deliberate user acceptance boundary so that
opening, refreshing or rendering a selector cannot save preferences on its
own. Use the stock selector when a custom frontend is unavailable or fails.

The stock preference editor establishes a reusable interaction model for
other frontends. A future programmable whole-browser frontend or separate GUI
can consume the settings snapshot and submit the same edits. Keep the API
independent of terminal rows, key events, and widget types. Design a transport
for targeting another running terminal only when an out-of-process frontend
needs session-local previews or effective-state inspection. A GUI that edits
saved settings can already use the shared profile transactions and file
synchronization model.

## Implementation and acceptance

1. **Stock browser.** Implement the navigation/search model, categorized
   list, details, keymap, `config` and `config browse` entry points,
   `editor preferences`, and the `picker.preferences.settings` route. Verify
   the existing finder can invoke `fzf` and open a setting editor by stable ID
   without committing a preference, and that cancel restores focus.
   Check redirect and data-pipe behavior, help links,
   mouse-free keyboard navigation, no-match results, narrow terminals,
   resizing, rebound keys, and no-color rendering. Verify that opening and
   closing from the editor preserves a multiline draft and undo history.
2. **Live controls.** Add boolean, enum and numeric controls and theme/glyph
   selection using the existing theme renderer. Exercise every writable
   initial setting. Verify that selection alone cannot save, accepting
   persists and applies, and cancelling leaves the previous value effective.
   Change editing style inside preferences and ensure the restored draft
   uses the new map. Test a history privacy change against the next submitted
   command. Open two real PTYs and verify confirmed changes propagate.
3. **Scope and persistence.** Add setting actions, local-only changes,
   follow/reset, last-save undo, and external editing. Verify precise updates
   to the single `rc` file, preserving handwritten code and comments. Exercise
   `-p`, unavailable choices, malformed profile, failed writes, and error
   recovery. Confirm a local override and shared save appear accurately in
   different terminals.
4. **Concurrent and terminal behavior.** While editing a value, save another
   key in a second terminal, then the same key. Check that an unrelated edit
   retains the field and a conflicting save offers the specified choices.
   Simulate resize, Ctrl-C, Ctrl-Z, EOF, and external editor failure from each
   nested view. Ensure the terminal is restored and unconfirmed previews
   are discarded on exit. Test on macOS and Linux with real PTYs.
5. **Extend coverage.** Add collection editors as the live adapters become
   available, then route compatible choice selectors through programmable
   menus. Verify selection by stable IDs, callback failure fallback, preserved
   argument values and targeted resets. Revisit a desktop GUI once the shared
   service and stock TUI support the everyday configuration workflow.
