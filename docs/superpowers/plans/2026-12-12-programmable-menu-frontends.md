# Programmable Menu Frontends Implementation Plan

**Goal** Let someone write a menu in an rc file, use it for both Tab and Alt-X,
change its appearance through a theme, and call `fzf` from a key binding.

**Spec** [Programmable menu frontends in rcrs](../specs/2026-12-12-programmable-menu-frontends-design.md), approved in `7f94a15`.

## What the user will be able to do

Suppose I want a one-line menu called `ribbon` for most completions and
editor commands. I like the built-in menu for paths. After defining the
three functions from the spec, I can express those preferences in rc.

```rc
menu define ribbon {{offer query render ribbon-view update ribbon-update}}
menu use completion ribbon
menu use picker.editor-actions ribbon
menu use completion.path stock
menu bind ribbon ctrl-t foreground choose-fzf
```

Here's what happens when I type `git switch ` and press Tab in a repository
with two branches, `main` and `maintenance`.

1. **Choose the menu.** Git supplies the branches. The editor finds the
   `completion` rule and opens `ribbon`. Because I chose `offer query`,
   both branches are available and my draft still says `git switch `.
2. **Narrow the list.** I type `ten` into the menu. The built-in matcher
   finds `maintenance`. The `ribbon-view` function asks the editor to draw
   one themed row, `> ten  ›  maintenance`.
3. **Choose what happens next.** Enter inserts `maintenance` into the
   draft. Alternatively, Escape clears `ten` and a second Escape closes
   the menu. Ctrl-T hands the current matches to `choose-fzf`.
4. **Reuse the menu.** Alt-X opens the same ribbon over editor commands.
   Choosing `beginning-of-line` moves the cursor. The command picker
   already knows how to do that. The ribbon only needs to return the ID
   of the selected item.

The first visible change comes in **Task 2**, when an rc setting can make
Tab open a filter. **Task 3** delivers the first custom layout. **Task 4**
adds the two-step Escape behavior. **Task 5** lets users replace matching
and add descriptions independently. **Task 6** adds Ctrl-T and the complete
example file. Task 1 makes all of these safe to reuse across different callers.

## Where each part of the spec gets built

The spec groups features by what they do. The tasks below follow build
order. For example, a working renderer lets us try the ribbon with the
existing keyboard controls before adding programmable input.

| Spec section | Implementation and proof |
| --- | --- |
| [Approaches](../specs/2026-12-12-programmable-menu-frontends-design.md#approaches) | [Tasks 1–5](#1-let-every-menu-return-a-choice-by-id) put the frontend inside the editor. [Task 6](#6-hand-the-terminal-to-an-rc-function-and-get-it-back) uses an ordinary rc function to invoke an external tool. |
| [Who owns a choice](../specs/2026-12-12-programmable-menu-frontends-design.md#who-owns-a-choice) | [Task 1](#1-let-every-menu-return-a-choice-by-id) makes the same selection work for six different callers, including two entries with identical labels. |
| [Install and select a frontend](../specs/2026-12-12-programmable-menu-frontends-design.md#install-and-select-a-frontend) | [Task 2](#2-choose-which-menu-opens-and-when) chooses a frontend by context. [Task 4](#4-let-the-frontend-decide-what-keys-do) adds its keys. [Task 5](#5-let-users-swap-matching-and-annotations-independently) resolves matching and annotation overrides separately. |
| [Opening and updating a session](../specs/2026-12-12-programmable-menu-frontends-design.md#opening-and-updating-a-session) | [Task 2](#2-choose-which-menu-opens-and-when) decides when to open. [Task 3](#3-draw-the-first-rc-menu-and-apply-the-users-theme) gives rc a snapshot of the menu. [Task 4](#4-let-the-frontend-decide-what-keys-do) applies the action returned for each event. |
| [Matching, annotation and drawing](../specs/2026-12-12-programmable-menu-frontends-design.md#matching-annotation-and-drawing) | [Task 3](#3-draw-the-first-rc-menu-and-apply-the-users-theme) draws themed rows using stock matches. [Task 5](#5-let-users-swap-matching-and-annotations-independently) lets rc change the order and add text to visible rows. |
| [Calling an interactive program](../specs/2026-12-12-programmable-menu-frontends-design.md#calling-an-interactive-program) | [Task 6](#6-hand-the-terminal-to-an-rc-function-and-get-it-back) hands the terminal to a function and recovers it after selection, cancellation, or interruption. |
| [Responsiveness and recovery](../specs/2026-12-12-programmable-menu-frontends-design.md#responsiveness-and-recovery) | [Task 3](#3-draw-the-first-rc-menu-and-apply-the-users-theme) handles callback failures. [Task 4](#4-let-the-frontend-decide-what-keys-do) protects queued input. [Task 5](#5-let-users-swap-matching-and-annotations-independently) discards stale results. [Final checks](#final-checks) compare typing latency. |
| [Implementation boundaries and acceptance](../specs/2026-12-12-programmable-menu-frontends-design.md#implementation-boundaries-and-acceptance) | Each task has a user-visible check. [Final checks](#final-checks) exercise the combined system across dialects and platforms. |

## What the four rc functions do

All four are optional. The editor supplies built-in behavior for any
function the user leaves out. Each receives a dictionary as `$1` and
returns one structured value.

| Function | When it runs | What it returns | Example |
| --- | --- | --- | --- |
| `update` | A key, pasted text, or a menu event arrives | An action and optional private state | Escape returns `{{action set-query query ''}}` to clear the filter. |
| `match` | The candidates or query change | An ordered list of candidate IDs | Put a recent branch first. |
| `annotate` | A new page of matches needs descriptions | Extra text keyed by visible IDs | Show a branch's last commit date. |
| `render` | The visible menu changes | Rows of literal text with optional theme roles | Put the query and selected branch on one line. |

For a query edit, the editor runs `update`, applies the edit, runs `match`,
chooses the visible page, then runs `annotate` and `render`. Moving down
one item on the same page can reuse both the matches and the annotations.
A foreground function such as `choose-fzf` runs only on a deliberate key
press and gets the terminal for the duration of the call.

## Implementation tasks

For each task, add the named regression tests first, run them to confirm
they expose the missing behavior, implement the steps, and rerun the
listed checks. The [engineering notes](#engineering-notes) give the file
locations and proposed Rust interfaces for each task.

### 1. Let every menu return a choice by ID

**Why this comes first.** Today the built-in menu tracks positions in a
list. Once rc can reorder or relabel that list, the second displayed row
might refer to the first original result. Give each candidate an ID such
as `c17`. Keep its original value and operation in the editor.

- [ ] Test two rows both labelled `Production` with values `prod-east` and
  `prod-west`. Reverse their display order. Selecting the first displayed
  row must insert `prod-west`. Replace the results and reject an ID from
  the old batch even if a new row has the same label and position.
- [ ] Move the current query, selection, matching IDs, and marks into one
  session that lasts from opening to closing a menu. Keep built-in
  navigation and drawing working through that session.
- [ ] Have Enter resolve the chosen ID or marks, close the menu, clear
  pending keys and work, then call the existing operation exactly once.
  Use the following table as the acceptance test for each caller.

| Caller | What accepting a choice does |
| --- | --- |
| Tab completion | Replace the original word span with the correctly quoted result and suffix. |
| File picker | Insert marked paths in mark order with correct quoting, including before a comment. |
| Directory picker | Change directory and refresh the prompt while preserving the draft. |
| Provider picker | Insert the provider's original values as quoted arguments. |
| Kill ring | Paste the original text, including newlines. Preserve replacement and cycling after a yank. |
| Editor commands | Run the action in the keymap that opened the menu, including vi normal mode. |

- [ ] Test that cancellation restores the draft, selection, cursor, and undo
  history. One undo reverses an accepted text edit. Keep file marks across
  scans by exact path in the original directory. Clear them on a directory
  change. Clear provider marks when starting a new query.

**Done when** the stock menus pass their existing tests and selecting a
reordered item always performs the original operation.

### 2. Choose which menu opens and when

**What becomes possible.** A user can request a filter for Tab and keep
the familiar path completion behavior. At this step the editor still
draws the built-in layout.

```rc
menu define ribbon {{offer query}}
menu use completion ribbon
menu use completion.path stock
menu show completion.path |> emit json
```

- [ ] Test that `menu show` reports `completion.path` as the rule selecting
  `stock`. After `menu reset completion.path`, it should report the parent
  `completion` rule selecting `ribbon`.
- [ ] Implement `define`, `use`, `reset`, `list`, and `show`. Check the most
  specific rule first. For a branch, try `completion.git.branch`,
  `completion.git`, `completion`, `default`, then `stock`. Reject a bad
  definition without losing the last good one. Keep bindings and routes
  when a definition is replaced.
- [ ] Carry the category of the source that supplied the results through
  immediate and background completion. Mark branch-only `git switch` results
  with `comp-category completion.git.branch`. If that source falls through
  to paths, use `completion.path`. Test mixed arguments, user definitions,
  external providers, commands, and variables too.
- [ ] Choose the frontend before Tab edits the draft. Test all four rows
  below with both immediate and delayed results. Ignore a reply if the user
  has moved on to a different draft or cursor position.

| What Tab finds | `offer standard` (default) | `offer query` |
| --- | --- | --- |
| Nothing | Leave the draft alone | Leave the draft alone |
| One match | Insert it | Open the filter |
| Several matches with a safe longer prefix | Insert the shared prefix | Open the filter |
| Several other matches | Open the menu | Open the filter |

**Done when** Tab follows this table, and explicit pickers such as Alt-X
always open with an editable query, even while loading or empty.

### 3. Draw the first rc menu and apply the user's theme

**What becomes possible.** Add the spec's `ribbon-view` function and
redefine `ribbon` with `{{offer query render ribbon-view}}`. Use
`menu use picker.editor-actions ribbon` to give Alt-X the same layout.
The existing keys still move through the choices.

- [ ] Test that Tab and Alt-X both show the query and selected label on
  one row. Switch themes and check that each part takes its color from the
  active theme. Exercise loading and empty results.
- [ ] Give the function the [snapshot fields from the spec](../specs/2026-12-12-programmable-menu-frontends-design.md#opening-and-updating-a-session).
  Include the original draft and byte cursor, the candidate IDs and
  printable labels, the query and selection, and the available space.
  Resolve functions when the menu opens. A redefinition takes effect on
  the next opening.
- [ ] Draw the returned text spans through the editor's existing renderer.
  Support `completion_query`, `completion_group`, `completion_match`, and
  `completion_mark` alongside the existing selection and description roles.
  Test plain text, color disabled, control characters, wide glyphs, and
  combining characters in a narrow terminal. Respect the eight-row cap.
- [ ] Run automatic functions in a cancellable shell snapshot. Start with
  the spec's limits of 100 ms per call, 64 KiB per reply, and 1 MiB per
  candidate snapshot. Drop obsolete redraws and reuse the last frame when
  the inputs are identical.
- [ ] Force missing functions, errors, malformed results, timeouts, and
  size violations. On failure, report once, stop and reap the worker and
  its children, and display the built-in menu with the valid query, marks,
  and selection. Leave even a single choice open. Retry the configured
  frontend the next time the user opens a menu.

**Done when** the one-line ribbon works with ordinary navigation, and
a broken renderer leaves the user with a working menu and an intact draft.

### 4. Let the frontend decide what keys do

**What becomes possible.** Add `update ribbon-update` to the definition.
With `ten` in the query, Escape clears the query. With an empty query,
Escape closes the menu. The same renderer handles both cases.

- [ ] Test the two Escape presses, a custom navigation key, and a paste
  containing several characters. Paste must reach the function once.
- [ ] Implement `menu bind` and `menu unbind` with the existing key parser.
  Explicit `bind completion` overrides run first. Then try frontend bindings,
  built-in keys, and the caller's fallback. Make key inspection report the
  same winner, including when `ctrl-j` and `enter` name the same key.
- [ ] Deliver `open`, `results`, and `resize` events as well as `command`,
  `key`, `text`, and `paste`. Apply one validated action and optional private
  state change together. Use the [action table in the spec](../specs/2026-12-12-programmable-menu-frontends-design.md#opening-and-updating-a-session)
  for navigation, filtering, marking, accepting, cancelling, and replaying.
  Verify that `default` runs the resolved operation once and `replay` sends
  the input back to the base keymap once.
- [ ] Process input in order. A failed update consumes its key. Verify
  that a failed Enter cannot submit a command. While a query refresh is
  pending, consume acceptance, marking, and foreground requests. Allow
  typing and cancellation. Require a fresh key after displaying the results.
- [ ] Restrict `open`, `results`, and `resize` to `default`, `stay`, `select`,
  or `cancel` and optional state changes. Test a resize that tries to run
  an editor action. Keep Ctrl-C, Ctrl-Z, and EOF under editor control.

**Done when** an rc function can change navigation and Escape behavior,
user key overrides win, and delayed work cannot turn an old key into an
unexpected selection.

### 5. Let users swap matching and annotations independently

**What becomes possible.** Someone who likes the ribbon can install a
branch sorter or add commit dates without rewriting the ribbon's key
bindings. A renderer can read each visible item's `annotation` field to
display the extra text.

- [ ] Test the same frontend with two different matchers. Reverse two
  equally labelled results and verify the accepted value. Test a separate
  annotator override and reset each override independently.
- [ ] Implement `menu match` and `menu annotate`. Resolve each using the
  context hierarchy from Task 2, then the frontend's own setting, then
  the built-in default. Support explicit `stock` and
  `menu reset CONTEXT match` or `menu reset CONTEXT annotate`.
- [ ] Run `match` on the candidates supplied by completion or the picker.
  The typed shell prefix has already limited that set. For example, if
  `git switch ma` supplied only branches starting with `ma`, a menu search
  cannot bring back a discarded `dev` branch. Validate distinct current
  IDs, retain the selected ID if possible, and otherwise select the first
  match or `''`. Preserve Alt-X's exact-name preference in stock matching.
- [ ] Run `annotate` once for the visible page. Cache results by source
  revision, query, and visible IDs. Moving within the page should reuse
  the annotations. Navigating to another page should request its entries.
- [ ] Deliver two provider results in reverse order. Repeat with a late
  annotation for a page whose dimensions match the current page. Only the
  current response may affect the display or selection. Test malformed
  replies with the recovery behavior from Task 3.

**Done when** changing the matching rule changes the order, changing the
annotator changes the text, and Enter still acts on the intended choice.

### 6. Hand the terminal to an rc function and get it back

**What becomes possible.** With a menu open, Ctrl-T launches `fzf` on
the current matches. Escape in `fzf` returns to the ribbon. Choosing a
branch inserts it through the same path as Enter in Task 1.

```rc
menu bind ribbon ctrl-t foreground choose-fzf
```

- [ ] Test with a small interactive helper in a pseudo-terminal (PTY).
  Have it verify terminal ownership, read a key, and return a choice ID.
  This makes the test reproducible on machines without `fzf`.
- [ ] Accept `foreground` from a binding or an `update` reply to a real key
  press when matches are ready. Save the current choices, clear pending
  key sequences, erase the menu, restore normal terminal input, and stop
  the editor reading keys while the helper runs.
- [ ] Give the rc function its own foreground job. Its commands can use
  normal terminal input and output and wait for the user. Return its
  structured result separately. Keep directory, variables, and status
  changes local to the helper.
- [ ] Reclaim the terminal, restore editor input and bracketed paste, and
  recheck its dimensions before applying a reply. `stay` redraws the menu,
  `cancel` closes it, and `accept` uses the saved choices. Check an explicit
  ID against the matches passed to the helper.
- [ ] Test an unknown ID, missing program, Ctrl-C, resize, and a stopped
  job later resumed with `fg`. Invalidate the stopped job's reply so it
  cannot edit a later draft. Verify the cursor, draft, history, status,
  undo, paste mode, and the next foreground command. Propagate terminal
  restoration failures through the editor's I/O error path.
- [ ] Ship `examples/menus/ribbon.rc` with the spec's `ribbon-view`,
  `ribbon-update`, `fzf-lines`, and `choose-fzf`, followed by the
  registrations at the top of this plan and the spec's Ctrl-N and Ctrl-P
  bindings. Document how to source it, inspect keys, and change theme
  roles. Include `help menu` and completion for its subcommands.

**Done when** sourcing one file enables the whole opening example.
The helper handles the format expected by `fzf`, so another program can
use a different rc function without adding a selector protocol to rcrs.

## Final checks

Use the [spec's acceptance cases](../specs/2026-12-12-programmable-menu-frontends-design.md#implementation-boundaries-and-acceptance)
to review the finished system.

- [ ] **Compatibility.** Run `cargo fmt --check`, `cargo test`, and
  `cargo clippy --all-targets -- -D warnings`. Check an empty rc file and
  `--rc-compat` with the built-in menus and bindings.
- [ ] **End-to-end example.** Parse `examples/menus/ribbon.rc` with
  `cargo run -- --dialect=plan9port --check examples/menus/ribbon.rc` and
  repeat with `rakitzis`. Source it interactively in both native dialects.
  Repeat the opening walkthrough, including the path exception, a theme
  change, a user binding, cancellation, and undo.
- [ ] **Replaceability.** Try a second frontend that shows several choices
  per row and uses `update` to navigate between them. Switch between it
  and the ribbon with the same provider, matcher, and annotations.
- [ ] **Terminal recovery.** Run the Task 6 PTY test on Linux and macOS.
  Where `fzf` supports `--accept-nth`, also exercise real selection and
  cancellation through the bundled example.
- [ ] **Responsiveness.** Measure time from keypress to redraw on the same
  large directory with the stock menu, a fresh shell snapshot per call,
  and a worker kept alive for the menu session. Record typical and slow
  keystrokes, timeouts, and cancellation behavior. Use the comparison to
  choose the worker lifetime and confirm or revise the initial limits.

## Engineering notes

The task numbers below match the walkthrough and the spec map. These are
proposed Rust interfaces for implementing the rc contract. The spec leaves
internal types and worker reuse to the implementer.

### Task 1 implementation

Create `src/editor/menu.rs` for `MenuSession`, `CandidateId`, and `MenuEffect`.
Move shared state out of `CompletionMenu` in `src/editor/mod.rs`. Adapt
`src/editor/picker.rs` and `src/editor/render.rs` to use IDs while retaining
`Completion`, `Choice`, and `PickerKind`.

- `MenuSession::replace_choices(&mut self, result: Option<Completion>)`
  assigns IDs and keeps original values private.
- `MenuSession::accept(&self, id: Option<CandidateId>) -> MenuEffect`
  resolves a choice or ordered marks. Apply the effect after closing,
  using `State::apply_completion` or the existing picker operation.

Add `stale_id_does_not_resolve_to_reused_row` and cover the six callers in
`tests/editor.rs`. Run `cargo test --lib editor::` and `cargo test --test editor`.

### Task 2 implementation

Create `src/editor/menu/config.rs`. Expose `MenuRegistry`, `MenuDefinition`,
`ResolvedMenu`, and `OfferPolicy` through `src/editor/mod.rs`. Register
`menu` in `src/help_catalog.rs` and handle both dictionary and ordinary
arguments in `src/session.rs`, following `theme define`.

- `MenuRegistry::resolve(&self, context: &str) -> ResolvedMenu` backs
  `Hooks::menu_frontend(&self, context: &str) -> ResolvedMenu` and
  `menu show`. Return structured data via `Shell::set_data_result`.
- In `src/completion.rs`, carry `CategorizedCompletion { completion, context }`
  through `src/session/completion_worker.rs` and the synchronous path.
  Keep existing public completion methods as projections. Extend
  `src/completion/catalog.rs` and `src/completion/catalog/git.rc` with
  `comp-category`. Feed both paths to one `offer_completion` decision.

Test `menu_routes_are_specific_atomic_and_inspectable` and
`menu_offer_uses_the_winning_source_on_both_paths`. Run
`cargo test --test completion --test completion_catalog --test structured_cli --test editor`.

### Task 3 implementation

Create `src/editor/menu/protocol.rs` for the structured value contract and
`src/session/menu.rs` for execution. Share the framed evaluator behind
`Capture::start_prompt` in `src/session/capture.rs` and
`src/session/capture/wire.rs`. Give the menu its own deadline. Disconnect
automatic callbacks from the terminal, capture bounded diagnostics, and
check frame length before allocation.

- `MenuSession::snapshot(&self, view: MenuView, event: &MenuEvent) -> Value`
  builds the rc input. `MenuFrame::from_value(&Value) -> Result<MenuFrame, String>`
  validates the output before `src/editor/render.rs` draws it. Register
  roles in `src/themes/schema.rs`.
- Add `Hooks::start_menu_callback(&mut self, request: MenuRequest) -> io::Result<()>`,
  `poll_menu_callback(&mut self) -> Option<MenuReply>`, and
  `cancel_menu_callback(&mut self)` in `src/editor/mod.rs` and `src/session.rs`.
  Start with one automatic call in flight. Identify replies by request,
  session, and relevant draft, source, query, and view revisions. Integrate
  readiness with `src/editor/input.rs` so fast replies can draw before the
  editor's 50 ms idle tick.

Test `menu_render_uses_theme_roles_and_clips_literal_spans` and
`menu_failed_render_falls_back_once`. Include a subprocess that would
write a marker after cancellation. Verify it is reaped and the marker
never appears. Run `cargo test --test editor --test themes`, including
the programmable prompt regressions.

### Task 4 implementation

Use `src/editor/bindings.rs` for key parsing and precedence. In
`src/editor/menu/config.rs`, `src/editor/menu/protocol.rs`, and
`src/editor/menu.rs`, share one action vocabulary across bindings and rc
replies. Connect it to the event loop in `src/editor/mod.rs` and the shell
in `src/session.rs`.

- `MenuAction::from_value(&Value) -> Result<MenuUpdate, String>` decodes an
  action and optional replacement state. Validate both before either takes effect.
- `MenuSession::apply_action(&mut self, event: &MenuEvent, action: MenuAction) -> Result<MenuEffect, String>`
  uses the original event for permissions, default handling, and replay.
  Task 6 implements the foreground effect.

Test `menu_update_clears_query_and_honors_user_binding` and
`menu_update_cannot_accept_on_resize_or_after_failure`. Run
`cargo test --lib editor::bindings` and `cargo test --test editor --test structured_cli`.

### Task 5 implementation

Extend `ResolvedMenu` in `src/editor/menu/config.rs`. Use the Task 3
callback path for both hooks. In `src/editor/menu.rs` and
`src/editor/menu/protocol.rs`, limit the data each receives.

- `MenuSession::match_snapshot(&self, view: MenuView) -> Value` includes
  `context`, `cwd`, `buffer`, `cursor`, `ids`, `items`, and `query`.
- `MenuSession::annotation_snapshot(&self, view: MenuView) -> Value` adds
  `visible` and restricts `ids` and `items` to that page. In the event loop,
  compute matches before `open` and `results`. Annotate before rendering.

Test `menu_match_reorders_payloads_and_overrides_follow_context`,
`menu_annotation_cache_follows_page_and_source_revision`, and
`menu_enter_during_provider_refresh_requires_new_input`. Run
`cargo test --test editor --test structured_cli --test completion`.

### Task 6 implementation

Connect `src/editor/mod.rs` to `src/session.rs` and `src/session/menu.rs`
through `Hooks::run_menu_foreground(&mut self, function: &OsStr, snapshot: Value) -> io::Result<Option<Value>>`.
Use `Shell::run_foreground_function_value(&mut self, name: &[u8], args: Vec<Argument>) -> Result<Option<Value>, Error>`
in `src/core/eval/structured.rs`. A stopped or interrupted job returns
`None`.

Reuse `Jobs::prepare_launch` in `src/jobs.rs`. Give the job's process group
the terminal before releasing its children. Keep the structured reply on
a private close-on-exec descriptor. Drain the reply while waiting so a
full pipe cannot deadlock the child. Reuse the bounded encoding from
`src/session/capture/wire.rs`.

Follow `tests/jobs.rs` for the controlling PTY fixture in `tests/editor.rs`.
Run `cargo test --test editor menu_foreground_ -- --nocapture` for
`menu_foreground_handoff_restores_editor_and_ignores_stopped_reply`.
Cover help in `tests/help.rs` with `cargo test --test help`. Update
`src/help_catalog.rs`, `src/analysis.rs`, `README.md`, and `docs/specs/themes.md`.
