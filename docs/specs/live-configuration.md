# Live configuration

The nine initial live settings, individual menu routes, single-file
persistence, atomic multi-setting transactions, synchronization, individual
key binding and abbreviation edits, external editor commands, rc prompt strings,
default picker provider selection, live history capacity, persistence,
shared retention, color policy, terminal integration, and shell environment
word lists are implemented. Make rcrs preferences behave like desktop
application preferences. A change applies to the running shell, can be saved for future
sessions, and can reach the other rcrs terminals already open. The terminal
preferences editor and a possible graphical editor will use the same service.
This specification covers that service and its shell interface. The
[preferences TUI](preferences-tui.md) specifies the interactive editor.

## Experience

Suppose two rcrs terminals are open. In one, the user runs two commands.

```rc
config set appearance.theme starship
config set completion.matching smart
```

The prompt changes when the first command returns, and Tab in either terminal
uses smart matching without restarting. A multiline draft in the other
terminal stays intact. A terminal running a foreground program catches up
when it gets the terminal back. New terminals load the same preferences.

A user can experiment in one terminal with the following commands.

```rc
config try editor.keymap vi
config follow editor.keymap
```

The first command changes the current terminal only. The second returns it to
its saved preference, or to its startup configuration if no preference was
saved. Existing commands such as `theme use starship`, `rcrs_keymap=vi`,
`complete matching smart`, and `bind` continue to work interactively and in
configuration scripts.

`config list` describes preferences and their effective values. `config show`
explains an individual value, including whether it came from the preferences block,
the startup configuration, a local change, or a default. These commands also
return structured data through `|>`, so rc functions can inspect and work with
settings without scraping terminal output.

## One configuration file

Use `$XDG_CONFIG_HOME/rcrs/rc`, with the existing `~/.config/rcrs/rc`
fallback, for executable configuration and saved preferences. It remains the
place for functions, hooks, custom themes, menu frontends, completion
providers, environment setup, and host-specific configuration. Existing rc
files need no migration.

Introduce a single optional, delimited top-level declaration,
`config preferences {{ ... }}`, within that file. It holds the preferences explicitly
saved by the user. The declaration can appear anywhere at the top level of
`rc`. When creating one, append it at the end of the file. Here is a sample
configuration.

```rc
# Programmable startup configuration
fn rcrs_chpwd {
    zoxide add -- $1
}
path=($home^'/bin' $path)

# Preferences, editable by hand or through config commands
config preferences {{
    version 1
    'appearance.theme' 'starship'
    'editor.keymap' 'vi'
    'editor.prefix-hints' true
    'completion.matching' 'smart'
    'history.private' false
}}
```

The outer double braces delimit the declaration. Values inside use the
existing native [data document format](structured-values.md#native-data-documents),
including nested lists and dictionaries, typed booleans and numbers, and
normal rc-style string quoting. `version` is reserved for the format version.
An omitted version is version 1. All other keys are stable setting IDs.
Resolve values literally through the data reader. A preference string can
contain a dollar sign, glob, command spelling, or brace without triggering
shell evaluation.

The profile loader recognizes the standalone declaration using the rc parser
and source spans, recognizing literal command words `config preferences`.
It accepts one block at the top level, with no redirections,
assignments, surrounding control flow, or other commands in the same command
statement. Nested braces and quoted text use the data grammar. A commented
example, the same text inside a function, a quoted string, or a here document
is ordinary shell content. A declaration attempted through normal builtin
dispatch reports that it belongs at the top level of the active profile.
Report duplicate declarations or malformed delimiters with a source location.
The profile syntax should also be supported by parse-only checking of `rc`.

At startup, extract the declaration from the original file contents. Execute
the rest of the rc program once and then apply the saved preferences after
capturing the startup baseline. The declaration itself is a profile-level
data construct, applied by the preferences service. Preserve original source
positions for ordinary rc diagnostics, for example by masking the declaration
with whitespace while retaining its line breaks before evaluation. This also
allows the same profile loader to recognize the block in classic compatibility
mode and execute the ordinary rc portion using its selected dialect.

When reloading, locate and parse the declaration from the latest `rc` contents
and compute changes to saved settings. The executable source is inert during
this operation. The file watcher runs the same extraction and validation path
as the startup loader and preferences editor, without passing source to the
shell evaluator.

When saving, locate the declaration in the latest version of the file and
update the affected preference entries. Preserve the surrounding executable
source, comments, blank lines, encoding and newline style byte-for-byte.
Use value and entry source spans to preserve unaffected entries and comments
inside the block as well. If the block is absent, append one without editing
existing text, including handling a file missing its final newline. If `rc`
is absent, create it with the new block. An empty or removed block means no
saved preferences. `--init` continues to create the existing starter rc file.

The preferences are directly editable by hand and live in the same versioned
configuration artifact used by a dotfiles manager.

## Precedence and provenance

For each managed setting, resolve these sources from highest to lowest
priority.

1. An explicit session-local override, including a successful interactive
   change through an existing command or variable assignment.
2. The saved preference in the declaration, shared by interactive native rcrs
   sessions using this configuration file.
3. The value established during startup, after the executable portion of `rc`
   has run. If startup left the value alone, use the built-in or inherited
   default.

Capture the startup value through the setting's adapter before loading saved
preferences. Preserve distinctions such as unset variables, empty lists,
explicit routes versus inherited routes, and inherited defaults wherever
needed to restore the original behavior. Startup functions may define the
custom themes and menu frontends named in preferences. Their definitions are
available when saved selections are applied.

A local override deliberately takes precedence over subsequent changes in
other terminals for that key. The next `config set` or `config reset` in the
current terminal clears its local override for that key. `config follow`
clears it without changing the file. Existing direct changes remain local,
so a script or key binding can change a preference without silently writing
to disk. A direct write of an already-effective value is a no-op unless the
user explicitly asks for an override with `config try`.

Editing and saving the preferences block externally has the same effect as a
preferences editor save. Removing a key restores the startup value in each
session following that key. Each session has its own startup baseline, which
can differ due to conditional rc code or inherited environment.

Changes to the executable portion of `rc` are picked up on the next startup.
Users can still explicitly source their configuration to execute its ordinary
commands. Source of the active profile uses the same declaration-aware loader,
so the preferences block remains valid. Explicit sourcing treats changes made
by the executed commands as ordinary session-local changes and uses the
existing startup baseline. `config refresh` also rereads the saved block.
Automatically rerunning startup programs could append to `path` repeatedly,
start processes, redefine functions, or change directories. Live refresh
compares the declaration's values and changes only the managed preferences.
The running shell can display whether executable configuration has changed
since startup, independently of changes to saved preferences.

Ordinary noninteractive scripts and classic `--rc-compat` sessions retain
their established execution semantics. When classic interactive startup loads
the active profile, it recognizes and skips the native preference declaration
and runs the rest of `rc` in the selected dialect. Native live preferences are
available in native interactive sessions. `rcrs -p` bypasses `rc` and its
automatic synchronization. Session-local commands remain useful in a native
interactive `-p` session. Persistent preferences commands report that the
profile is inactive. The configuration path is resolved once before startup
so an interactive `cd` or environment change cannot switch profiles midway.

## Preference interface

Provide a native interactive `config` builtin. All mutating operations act in
the parent interactive shell, including when invoked from a user function or
future editor action. The `config preferences` declaration is handled by
the profile loader. A forked pipeline, command substitution, or callback
capture cannot accidentally save preferences or change the parent session.

| Command | Behavior |
| --- | --- |
| `config list [GROUP]` | List known preferences, their type, effective value, source and apply timing. |
| `config show KEY` | Describe one preference, show its startup value, saved value, local override and effective value. |
| `config set KEY VALUE` | Validate, save, clear this session's override for the key, and apply. Other following sessions update automatically. |
| `config try KEY VALUE` | Validate and apply as a session-local override. |
| `config apply [--local] DICTIONARY` | Validate and apply multiple changes as one transaction. With `--local`, change this terminal only. A typed null removes the saved preference or clears its local override under `--local`. |
| `config follow KEY` | Remove the session-local override and apply the saved or startup value. |
| `config reset KEY` | Remove the key from saved preferences and clear this session's override, restoring its startup value. |
| `config refresh` | Reread the preferences block in `rc` and report any errors or conflicts. |
| `config file` | Show the absolute path to `rc`. Include the block location when available in structured output. |

A save of an unchanged value is harmless. An unknown key, malformed value,
or invalid selection fails with an actionable diagnostic. Examples in this
specification use words for enum values. Parse numeric and boolean arguments
according to the registered type. Preserve list arguments and values supplied
through the structured-data interface. Never construct and execute a string
of rc commands to apply a preference.

The underlying service supports applying a patch with multiple changes as one
operation. The following commands illustrate saved and temporary changes.

```rc
config apply {{ 'editor.keymap' vi 'completion.matching' smart }}
config apply --local {{ 'history.private' true 'editor.prefix-hints' false }}
```

The entire patch is validated before effects are applied. A shared patch
checks its expected values under the configuration lock and updates the
preferences block with one atomic publication. Local state is applied only
after a successful save if the transaction also contains persistent changes.
A preferences editor can validate a collection of changes, apply it locally
for a preview, or save it together. Preview state
is temporary and local. Cancelling restores the prior local overrides and
re-resolves shared preferences against the latest accepted file revision.
A saved patch can include removals and an expected prior value for each key,
allowing a frontend to detect concurrent changes to the settings being edited.

## Setting registry

Extend the existing self-documenting settings catalog with a machine-readable
registry for manageable preferences. `help setting`, `config list`, command
completion, and future preference editors consume the same definitions.
Each entry contains a stable ID, group, label, description, type, default or
default resolver, choices or constraints, availability, timing, and adapter.
The adapter reads and validates the real underlying setting, prepares an
update, and applies it to the appropriate subsystem. The registry also
exposes existing variable or command spellings for help and discovery.

Tab completion after a preference name in `config set` or `config try`
uses its registered choices, including the current session's theme names
and the two canonical boolean values. Positive integer settings accept
typed input without unrelated completion suggestions. Use the ordinary
completion matcher and menu frontends for these values.

For example, a `config show editor.keymap |> :to json` result could include
the following fields with illustrative values.

```json
{
  "id": "editor.keymap",
  "group": "editor",
  "label": "Editing style",
  "type": "enum",
  "choices": ["emacs", "vi"],
  "startup": "emacs",
  "saved": "vi",
  "local": null,
  "effective": "vi",
  "source": "saved",
  "timing": "live",
  "writable": true,
  "legacy": "rcrs_keymap"
}
```

Actual records must distinguish missing values from explicit empty values
and include a pending reason when a preference cannot be applied. Choices
such as available themes reflect the current session's registry. Release a
stable setting ID once and maintain migrations if its representation changes.

There is one source of truth for each subsystem's effective state. The
preferences service owns saved values, startup baselines and local override
metadata. Theme, completion, menu, editor and history subsystems continue to
own their respective behavior. Read their actual values when inspecting a
setting. Route existing mutating commands and the new service through shared
setters so validation and invalidation stay consistent. For existing shell
variables, reuse their established assignment and lookup semantics. Detect
relevant persistent changes when the parent evaluator or bound function
finishes, excluding temporary assignments and subshell state. For a variable
that historically accepts an invalid value with a fallback, preserve that
behavior, report its actual effective value, and validate new `config`
operations strictly.

## Initial settings

These settings provide a first useful slice of preferences while exercising
the distinct runtime owners and their invalidation needs.

| ID | Existing setting | Apply behavior |
| --- | --- | --- |
| `appearance.theme` | `theme use NAME`, `theme browse` | Redraw prompt and input using the selected theme. |
| `appearance.glyphs` | `rcrs_prompt_glyphs` | Recompute prompt and layout using plain or Powerline glyphs. |
| `editor.keymap` | `rcrs_keymap` | Change the active editing style, preserving the draft. |
| `editor.chord-timeout` | `rcrs_chord_timeout_ms` | Use the new duration on the next key sequence. |
| `editor.prefix-hints` | `rcrs_prefix_hints` | Update automatic prefix hints. |
| `completion.matching` | `complete matching strict\|smart` | Use new matching rules and retire stale asynchronous results. |
| `completion.option-prefix` | `complete option-prefix strict\|mixed` | Use new option filtering rules. |
| `completion.trusted-directories` | `config set completion.trusted-directories DIR ...` | Canonical absolute directories whose descendants may run bundled executable-backed providers. Default empty; reset revokes trust. |
| `history.private` | `rcrs_history_private` | Stop or resume recording subsequent submissions. Existing entries stay accessible. |
| `navigation.autocd` | `rcrs_autocd` | Change directory shorthand behavior for subsequent commands. |

Manage menu frontend routing through the `menu.route.CONTEXT` preference.
Each context is independent and uses the frontend names registered in the
session. Common completion and picker contexts and previously configured
custom contexts appear in the `menu` group. For example, a user can save
these independent route choices.

```rc
config set menu.route.picker.preferences.theme finder
config set menu.route.completion.git.branch stock
config set menu.route.completion.path inherit
```

The `inherit` choice removes the explicit route so the normal hierarchy
supplies the effective frontend. Its saved representation is `{{ inherit
true }}`. Explicit `stock` selects the built-in frontend even when a parent
uses a custom one. `config reset` restores that context's startup selection,
including an explicit startup route. Existing `menu use` and `menu reset`
commands change the current terminal. Frontend definitions and callbacks
are still provided by rc. A saved reference to an unavailable frontend stays
pending until the definition is available in that shell.

Manage individual bindings through `binding.MAP.KEYS` and abbreviations
through `abbreviation.TRIGGER`.

```rc
config set 'binding.emacs.ctrl-x ctrl-e' {{command (editor edit-buffer) chord false}}
config set abbreviation.gco 'git checkout'
```

Binding keys use canonical spelling from the binding registry. A binding
value stores the command argument list and whether the sequence is a timed
chord. An explicit `inherit` value removes the user override, revealing the
legacy or preset binding. The typed saved form is `{{ inherit true }}`.
The abbreviation value is literal command text, with `{{ remove true }}`
explicitly suppressing a trigger inherited from startup. `config reset`
restores the individual entry's startup behavior. Each setting can be saved,
tried locally, followed, or included in a multi-setting transaction.

Validate binding changes through the existing binding registry before
persisting or applying a change. Preserve command argument boundaries and
reserved recovery keys. Abbreviation edits preserve all unrelated pairs in
the legacy association list.

Manage these additional settings through the existing variables.

| ID | Existing setting | Apply behavior |
| --- | --- | --- |
| `editor.external-command` | `VISUAL` | Use the command words for draft editing and external editing of rc. `inherit` unsets VISUAL and reveals EDITOR or vi. An empty list sets VISUAL to an empty list and also reveals the fallback. |
| `appearance.prompt` | `prompt` | Use the literal first and second words for the rc theme and rc_prompt segments. Empty lists and empty strings retain their ordinary meanings. `inherit` unsets the variable, revealing dialect defaults. |
| `picker.provider` | `rcrs_picker_provider` | Choose the default provider function for `editor pick-provider`. An empty string disables the default. Available choices come from the session's functions. |

The word-list adapters accept a list value in a patch or separate literal
command arguments to `config set` and `config try`. They never split a word
on whitespace or evaluate its contents. Preserve unset and empty bindings
when resetting. An unavailable saved external editor or provider is pending
until it becomes available in that shell, with startup behavior used in the
meantime. The editor still supports the existing `{file}`, `{line}`, and
`{column}` placeholders.

```rc
config set editor.external-command emacsclient -nw '+{line}:{column}' '{file}'
config set appearance.prompt 'rc> ' '...> '
config set picker.provider pick-environment
```

### Live shell environment

The Environment category discovers ordinary word-valued shell variables and
lets users add arbitrary variable names. The canonical preference ID for an
ordinary variable is `environment.NAME`, preserving case. Each preference
represents a literal ordered list of words. One word is a normal environment
string and multiple words retain rc's list semantics. A saved change updates
following interactive sessions. Direct variable
assignments, including a script adjusting `PATH`, establish session-local
overrides when their effective values change. Temporary assignments and
subshells keep their existing scope.

| ID | Variable | Apply behavior |
| --- | --- | --- |
| `environment.path` | `path` and `PATH` | Replace the command search list and update the exported colon-separated PATH. |
| `environment.cdpath` | `cdpath` | Replace the search list used for relative `cd` and `pushd`. An empty word searches the current directory. |
| `environment.home` | `home` | Set the target of bare `cd`, the home directory displayed in prompt context, and the fallback for native tilde expansion. |
| `environment.exported-home` | `HOME` | Set the home directory exported to child processes and preferred by native tilde expansion. |
| `environment.ifs` | `ifs` | Set the list of characters used for default command-substitution splitting. |
| `environment.NAME` | Any ordinary variable | Edit an existing or new variable with its literal word values. |

Conventional colon-separated variables such as `MANPATH`, `PYTHONPATH`,
`PKG_CONFIG_PATH`, `LD_LIBRARY_PATH`, and `XDG_DATA_DIRS` use an ordered
entry editor. Reading a single exported string splits it at colons,
preserving empty components. Applying an edited list joins its entries into
one exported string. The CLI also accepts the familiar colon-separated
spelling as a single argument. `PATH` uses the shell's existing paired
`path`/`PATH` adapter. Aliases such as `environment.PATH`,
`environment.HOME`, and `environment.VISUAL` resolve to their existing
canonical preference IDs, so there is one saved setting per binding.

Shell-maintained execution state and read-only constants are excluded from
environment editing. Structured data that cannot be exported as ordinary
words remains available through rc's structured data operations. A managed
environment setting referring to such a binding is pending until ordinary
words are available. Only explicitly saved preferences enter the configuration
file. Existing inherited values remain session-specific startup baselines.

As in ordinary rc, `home` and `HOME` are independent bindings. The home
editors accept at most one pathname. An empty list and an unset binding are
distinct, and an empty word within a list is retained. `inherit` explicitly
unsets the named binding (both bindings for `environment.path`). `config reset`
removes the saved preference and restores each session's original startup
binding, including both original `path` and `PATH` values. Config and state
directory selection remains fixed for the session.

Changing a list applies to subsequent shell operations and invalidates
completion results based on the old environment. An external editor and a
command search path can be configured in the same atomic transaction, with
editor availability evaluated against the resulting search path. Directory
words can refer to paths that may become available later. Word lists use
the existing UTF-8 preference file representation; byte-valued words that
cannot be encoded in that representation can still be used session-locally.

```rc
config set environment.path /usr/local/bin /usr/bin /bin
config set environment.cdpath '' ~/src
config try environment.ifs $tab
config follow environment.ifs
config reset environment.path
config set environment.MANPATH /usr/share/man '' /usr/local/share/man
config set environment.MY_PROJECT 'working directory'
```

Launch-only settings include dialect, classic compatibility, configuration and
state directory selection, and inherited terminal capabilities. Show them
as informational entries with their timing and existing launch controls.
### Live history policy

| ID | Existing setting | Apply behavior |
| --- | --- | --- |
| `history.capacity` | `RCRS_HISTORY_SIZE` (launch default) | Resize the current recall and suggestion window immediately. Zero clears the window and stops recording. Increasing it reloads available durable entries when persistence is enabled. |
| `history.persistence` | `RCRS_HISTORY_PERSIST` (launch default) | Enable or disable reading and writing the shared journal. Memory-only commands remain available in their originating terminal even after persistence resumes. |
| `history.retention` | `RCRS_HISTORY_RETENTION` (launch default) | Set the shared journal's positive entry limit. Reducing it does not rewrite the file during a preferences save; subsequent journal compaction prunes old entries. |

The inherited launch value of `RCRS_HISTORY_SIZE` initializes both limits
unless `RCRS_HISTORY_RETENTION` supplies a separate journal default. A change
to interactive capacity never changes the journal limit. Live policies are
session state, leaving the launch environment intact so that a nested shell
does not treat a local capacity override as a smaller journal limit. Retention is a
shared-only preference because removing journal entries would affect other
terminals. Native sessions following the same profile consult its latest
accepted retention policy under the profile lock before appending history.
If the revision or lock cannot be established, defer compaction while still
recording to the journal. Journal appends continue to use the journal's own
lock. Existing compaction batching makes the disk limit approximate between
compactions. Memory-only and private modes leave the existing journal intact.

Turning persistence off keeps the current visible window, stops journal reads
and writes, and records new commands in the session's memory. Turning it on
merges the current journal with still-retained local entries without appending
those local entries to disk. Private history independently stops new recording
in both places. As before, a command changing a history preference may already
have been recorded using the prior policy. A journal error is shown as a
pending persistence setting and the shell continues with memory-only history;
selecting persistence On again or explicitly refreshing retries access.

```rc
config set history.capacity 5000
config set history.retention 50000
config try history.persistence false
config follow history.persistence
```

### Live terminal policy

`appearance.color` selects the color policy for the rcrs prompt, syntax,
completion and picker menus, and preferences UI.

| Policy | Behavior |
| --- | --- |
| `auto` | Use the terminal's detected color depth and inherited `NO_COLOR`. |
| `off` | Suppress foreground and background colors. Retain supported text attributes. |
| `ansi16` | Render with the standard 16-color palette. |
| `ansi256` | Render with the indexed 256-color palette. |
| `truecolor` | Render with 24-bit RGB colors. |

Explicit depths override automatic detection and `NO_COLOR` for rcrs's own
interface, including its integrated external prompt renderer. Ordinary shell
commands and their environment are unaffected. Plain terminals remain
unstyled. The preference is portable across terminals, with the actual
resolved depth exposed separately in `config show appearance.color`.
Changes redraw the existing draft using the selected color policy.

`system.terminal-integration` selects `auto`, `off`, or `on`. Automatic mode
selects working-directory reporting and OSC 133 prompt marking independently.
VS Code uses its OSC 633 directory property. Other recognized terminals use
OSC 7 for directory reporting. The profiles in `src/session/terminal_policy.rs`
match `TERM` first and fall back to `TERM_PROGRAM`. Apple Terminal gets
working-directory reports only. Automatic mode honors the inherited
`RCRS_TERMINAL_INTEGRATION=0`.

On sends OSC 7 and OSC 133 to an interactive terminal. Off disables both. In a
Zellij pane with generic terminal identifiers, use `on` to enable reports.
The resolved value is true when either report is enabled. Changes take effect
at the next primary prompt so each command keeps the policy of its original
prompt. Both policies support shared saves and local overrides through the
usual preferences service.

```rc
config set appearance.color truecolor
config try appearance.color off
config follow appearance.color
config set system.terminal-integration off
```

## Applying changes while the shell is running

The current interactive `Session` constructs the theme, completion, menu and
binding registries, runs `rc`, and creates the editor and history objects.
Some settings are refreshed at the start of a draft and others on demand.
`EditSession` currently snapshots prompt appearance and theme generation,
while the editor already wakes on terminal input ticks, polls asynchronous
results and redraws the existing frame.

Implement a preferences controller under the session runtime using these
existing execution boundaries. Keep configuration application on the same
thread as the shell and editor. The evaluator and completion workers use
`fork`, and a new background thread that changes their shared state would
complicate that model.

- **At startup**, extract the saved block, run the executable portion of `rc`,
  then validate and apply saved preferences before exposing the first prompt.
- **At a command boundary**, reconcile direct changes and pending shared
  updates before the next prompt or history submission. If a shell is running
  a foreground program, wait until it returns. Preserve command status and
  duration when applying a background preference update.
- **During editing**, check for changes on existing input ticks with a
  throttled interval, initially 250 ms. Route local save or preview operations
  to the next safe editor boundary immediately. An idle local terminal should
  visibly update within about half a second. A shell with an open modal view
  should apply when that view can safely redraw or closes. No keypress is
  required at an ordinary idle prompt.
- **During a change of editing style**, cancel a pending chord or partial vi
  operator and close any incompatible search or completion overlay. Preserve
  draft text, cursor, selection where supported, undo history, and kill ring.
  Switch into vi insert mode when moving from Emacs to vi. Use Emacs mode
  when switching back. Stashed drafts use the current style when restored.
- **For appearance changes**, reconstruct cached appearance, retire old prompt
  and Git requests, and produce a new frame from the current buffer. Use the
  theme generation checks and a preference generation for additional invalidation.
  Scrollback already drawn belongs to previous prompts.
- **For completion changes**, close or refresh the active completion menu,
  preserve the typed prefix, cancel the old worker or callback and reject any
  late results made against a prior relevant generation. Changes to unrelated
  settings leave the active completion alone.
- **For history privacy**, update the active `History` object before recording
  the next submitted command. A command typed to enable privacy may already
  have been recorded under the previous policy, as it is today.

Give adapters a small set of change effects (redraw, reconfigure input,
refresh completion, update history) to coalesce work after a batch. The
actual shell status, current directory, jobs, functions, environment, input
buffer and command history stay part of the live session. There is no shell
replacement or restart involved in applying the initial settings.

## Synchronization and persistence

The preferences declaration is the shared state and works without a resident
daemon. All native interactive sessions using the same `rc` observe its saved
preferences revision. Use the input tick and prompt boundaries to check an
`rc` file fingerprint (including replacement and deletion), parsing complete
contents when they change. A bounded periodic content check handles a save
with the same metadata. Track the accepted declaration separately from the
executable-source snapshot, so changing an ordinary comment or script command
does not reapply preferences. A native file watcher can be substituted if
necessary without changing the service contract.

A service save takes a lock on a stable adjacent lock file, rereads the latest
complete `rc`, locates its declaration, merges the requested changes by setting
ID, validates and prepares them, and constructs the new contents by editing
only the preference spans. Validate the resulting profile structure before
publishing. Write a private temporary file in the same directory as the target
and publish by atomic replacement. Report a successful save only after the
write succeeds. Use restrictive permissions for new files and preserve safe
existing permissions. Preserve the destination of expected symlinked dotfiles
when replacing the file, and coordinate cooperating writers on a lock for that
resolved target. Report an actionable error before writing if the symlink
cannot be handled safely. Clean up temporary files on failure. Keep the revision
of the committed declaration and apply the prepared changes in the initiating
session before returning success. Persistence failure leaves its previous
runtime value in place. Preview operations are explicitly session-local.

Cooperating writers preserve edits to distinct keys even if their original
snapshots differ. For stale editor patches to the same key, report a conflict
with the current value and allow the user to revise or deliberately overwrite
it. Rebase any patch onto the latest complete `rc` source, preserving unrelated
script edits and comments. A hand editor may bypass the advisory lock. Detect
intervening file changes when possible and reload the last published bytes.
Atomic publication and conflict checks are guaranteed for cooperating writers,
while a simultaneous external write follows the filesystem's ordinary behavior.

Validate declaration structure, version and registered value types before
applying any changes to a session. Keep the last accepted preference revision
during partial, malformed or unsupported-version external edits and report the
problem once per distinct invalid revision, including a source location or
setting ID where possible. A save refuses to modify a profile when the parser
cannot identify the declaration unambiguously. Invalid ordinary source may
prevent reliable extraction, in which case retain the last accepted preferences
until the source is corrected.

At startup, an identifiable block with invalid setting contents is excluded
from executable source and the shell uses its startup baseline. If malformed
structure prevents the reader from establishing the declaration's boundaries,
report the configuration syntax error and open the shell with its defaults.
Skip evaluation of that ambiguous profile. A fixed file is picked up
automatically. A missing file or valid profile without a declaration represents
an empty saved map. Unrecognized keys within a supported version are preserved
in source and ignored locally, so another compatible writer can understand
them. Refuse to rewrite a declaration with an unsupported version.

A syntactically valid reference may be unavailable in a particular terminal,
for example a custom theme that its conditional rc file did not register.
Mark that preference pending, leave the file intact, and use its local or
startup value until the reference becomes available there. Recheck after
registry changes. Other supported settings in the revision still apply.
A local save selecting a missing theme or frontend is an error. A renderer's
own execution failures continue to use the subsystem's existing fallback
behavior. Expose that status alongside the saved choice where available.

The runtime service publishes a snapshot and revision/change information to
local callers. A future in-process TUI can use it directly. A separate GUI
can use the same validation and profile transaction contract and rely on shared
preferences synchronization. A future optional transport for inspecting or
previewing a particular running shell would use the same API, with explicit
session targeting. The initial design needs neither inter-process arbitrary
command execution nor a daemon.

## Implementation and acceptance

1. **Register a useful vertical slice.** Add theme selection, keymap, and
   completion matching, their shared getters/setters, `config list/show`,
   and structured metadata. Verify legacy interactive commands, existing
   `rc` files and help continue to report and use the same effective state.
2. **Persist and resolve.** Add the top-level declaration parser with source
   spans, precedence, `set/try/follow/reset/refresh`, and patch transactions.
   Test restart, invalid values, deleted keys, conditional startup values,
   custom theme availability, and explicit session overrides. Verify a save
   modifies only the affected block entries and leaves surrounding `rc` bytes
   intact. Exercise nested data, quotes, comments, mock declarations in strings
   or here documents, duplicate blocks, absent blocks/files and a missing final
   newline. Test `-p`, classic startup, explicit sourcing and noninteractive
   scripts. Confirm no startup hook is rerun by a preferences refresh.
3. **Update other running shells.** Add synchronization and safe editor
   invalidation. Use two PTYs sharing an isolated configuration directory.
   While one terminal has a multiline draft and an outstanding completion,
   save a theme or completion change in the other. Verify idle redraw, new
   matching behavior, no stale worker result, and preserved draft and undo.
   Change keymap during an idle multiline draft and verify the next key uses
   the new map. Repeat with a foreground job, and verify it completes normally
   and the subsequent prompt uses the new preference. Edit `rc` externally
   to change a preference and also introduce a startup command with a side
   effect. Verify the preference changes live and the startup command first
   executes on a fresh startup or explicit source.
4. **Harden and expand.** Test concurrent distinct-key writes, stale same-key
   patches, concurrent unrelated source edits, missing/malformed/replaced
   profiles, recovery, file permissions, dotfile symlinks, a failed save,
   and two different XDG configuration roots.
   Verify history privacy takes effect before the next submission in every
   following session. Complete the initial settings table and exercise
   rollback/preview transitions through the service. Run existing interactive,
   history, completion, compatibility and PTY suites on macOS and Linux.
5. **Connect the preferences TUI.** The [TUI specification](preferences-tui.md)
   builds on live apply, persistence, introspection, reset and temporary
   preview. Bare `config` opens the terminal browser in an active foreground
   terminal operation and otherwise behaves like `config list`.
   `config browse` and the `editor preferences` action open the browser
   explicitly. A future GUI can use the same service.
