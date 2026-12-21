# Programmable menu frontends in rcrs

**December 12, 2026 · Proposed design for native interactive rcrs**

An rc file should be enough to publish a new way to choose things. Someone
who writes a Git completion definition should get that UI for free. Someone
who writes a menu should be able to try it on Git branches, files and editor
commands without learning how to quote a branch name or dispatch an action.

The first release passes a practical test if a user can source a file that
turns Tab into a searchable, one-line selector, reuse it for Alt-X, change its
colors through a theme and bind a key that hands the current matches to `fzf`.
The examples below use proposed `menu` commands and existing rc syntax.

## Approaches

- **Layout presets** make common changes cheap. Each new interaction still
  needs a new release of the shell.
- **Programmable frontends inside the editor** are the chosen approach.
  Functions can change the interaction and layout while sharing completion,
  key decoding, themes, terminal management and undo. This requires a stable
  callback contract and a way to recover from a slow or broken function.
- **An external selector protocol** could support streaming candidates to a
  separate application. Defer that cost until a use case needs it. An rc
  function can already express how to feed a particular tool and interpret
  its output. The editor must give that function a turn with the terminal.

## Who owns a choice

Keep three responsibilities distinct throughout a selection session.

| Owner | Responsibility |
| --- | --- |
| Source | Produce candidates and describe their category. A source can supply a fixed list or respond to query changes. |
| Frontend | Decide when to open, how to search and move, what to draw and which IDs to accept. |
| Caller | Validate the selected IDs and perform the original operation exactly once. |

Each caller keeps a private table of IDs to payloads. An ID is an opaque
ASCII word such as `c17`, unique for the life of the session. A label can be
duplicated, shortened, translated or decorated. A label never identifies an
edit. The editor supplies printable, single-line labels and descriptions with
control characters visibly escaped, including tabs, newlines and ESC. Keep
the original payload intact, including newlines in a kill-ring entry.

| Context | Acceptance |
| --- | --- |
| `completion` | Apply the original choice with its replacement span, quoting and suffix policy. |
| `picker.file` | Insert the marked paths in mark order, or the current path, using the file picker's quoting and comment-boundary rules. |
| `picker.directory` | Change directory through the session and refresh the prompt, preserving the draft. |
| `picker.provider` | Insert one or more original values from `editor pick-provider` as quoted arguments. |
| `picker.kill-ring` | Yank the original ring entry, including replacement of a preceding yank and subsequent yank cycling. |
| `picker.editor-actions` | Close the menu and dispatch the chosen action in the invoking base map. |

Only the file and provider pickers support marking. Commit a text change as
one undo step. Cancel discards the private query, marks and frontend state.
Keep the draft, cursor, selection and undo history as they were on entry.
An earlier Tab that already extended a prefix counts as a prior edit.

The first callers are the ones sharing `CompletionMenu` today. History
search, autosuggestions and the full-screen help and theme browsers retain
their own interactions. A general script-level `completing-read` equivalent
can follow once these callers establish the contract.

## Install and select a frontend

```rc
menu define ribbon {{offer query render ribbon-view}}
menu bind ribbon ctrl-n next
menu bind ribbon ctrl-p previous
menu bind ribbon ctrl-t foreground choose-fzf
menu use completion ribbon
menu use picker.editor-actions ribbon
menu use completion.path stock
menu show completion.path |> emit json
```

`menu define NAME DICT` installs or replaces one definition atomically.
`stock` is reserved and always available. A definition starts with stock
behavior for every omitted field. `offer` is `standard` or `query`. Optional
`update`, `render`, `match` and `annotate` fields name rc functions. Store
names on registration, resolve them at session open and use that snapshot
until close. This lets startup files define helpers in either order. Reject
unknown fields, malformed values and unknown frontend names in `use` or
`bind` without modifying the last good configuration. Redefinition keeps
bindings and routes by name.

`menu use CONTEXT NAME` chooses the most specific registered route, walking
up dot-separated parents to `completion` or `picker`, then `default`, then
`stock`. `menu reset CONTEXT` removes one route. `menu list` reports the
definitions and routes. `menu show CONTEXT` returns the winning route,
effective definition and local bindings as structured data. Document these
through `help menu` and the existing binding inspection facilities.

For Tab use `completion.command`, `completion.variable`, `completion.path`
or `completion.argument` from the source that actually supplies the choices.
For the first release, allow built-in sources and bundled catalog scripts
to supply a finer category. Add `comp-category completion.git.branch` to
the catalog vocabulary and exercise it in the branch-only `git switch`
case. The declaration applies to the entire returned set. Discard it if
the source falls through. Mixed argument results, user static definitions
and external argument providers use `completion.argument`. This keeps
routing independent of group headings and the external provider format.
Picker contexts come from the table above.
`--rc-compat` keeps the stock UI and its existing bindings.

## Opening and updating a session

Resolve the frontend **before** `offer_completion` writes the draft, on
both the synchronous and worker paths. With `standard`, a sole match inserts
immediately and a safe common prefix extends the draft. Ambiguity opens the
menu. With `query`, any nonempty result opens a menu with an empty, editable
filter, even for one match or a shared prefix. The typed shell prefix has
already constrained the source. A Tab request with zero results leaves the
draft alone. Explicit pickers always open in query mode, including during
loading and when empty.

The editor owns canonical state. All hooks receive one ordinary dictionary
in `$1` and return one structured value with `yield` or a final data call.
Use the [structured result channel](../../specs/data-operations.md) and the
[programmable prompt](../../specs/programmable-themes.md) snapshot model.

| Field | Meaning |
| --- | --- |
| `context`, `base_map`, `cwd` | Resolved category, invoking editor mode and working directory. |
| `buffer`, `cursor` | Original draft and cursor byte offset. Treat the draft as data. |
| `query`, `filtering`, `loading`, `multiple` | Filter string and booleans for query input, pending source and marking capability. |
| `preview` | True when the preferences editor is trying a frontend against fixed sample candidates. The draft and items are illustrative in that mode. |
| `items`, `ids` | Dictionary keyed by ID with `label`, `description` and `group` strings, and the vector of IDs in source order. Missing descriptive text becomes an empty string. |
| `matches`, `selected`, `marked` | Ordered matching IDs, selected ID or `''`, and marked IDs in mark order. |
| `columns`, `rows`, `visible` | Available terminal cells across, menu row budget and suggested visible page of matching IDs containing the selection. |
| `state`, `event` | Frontend-owned dictionary, initially `{{}}`, and an event dictionary with a `kind` field. |

1. Build the initial matches and selection, then deliver `open`. A pending
   picker starts with empty vectors. Deliver `results` after a current source
   reply, including an empty reply. Send `resize` after the viewport settles.
2. Resolve input through the active bindings. A `command` event includes
   `name` and may include a decoded `key`. A `key` event has the decoded `key`,
   and `text` and `paste` carry
   `text`. Deliver paste once. The optional `update` function receives the
   event before its default action. It may yield a replacement action and
   an optional replacement `state` dictionary. Omitting `state` preserves it.
3. Apply one validated action. A query edit recomputes local matches and
   restarts query-driven sources. Navigation only changes selection. After
   a change, compute the visible page, annotate and render. A repaint of an
   identical snapshot reuses the last frame.
4. On acceptance or cancellation retire the session, cancel outstanding
   work and discard its state before invoking any caller action. Cleanup is
   the editor's responsibility, including after a failing callback.

Use the same action vocabulary for `menu bind NAME KEYS ACTION [ARG]` and
the `action` field of an update result. Extra operands in returned records
use the field names below.

| Action | Effect |
| --- | --- |
| `default`, `stay` | Run the stock handling of this event once, or consume it. The default for lifecycle events is to stay. |
| `next`, `previous`, `select` | Wrap through matches or move directly to `id` in the current matches. Empty navigation is a no-op. |
| `filter`, `set-query`, `toggle-mark` | Enable query input, replace it with `query`, or toggle the current mark when supported. Delete one grapheme on stock Backspace. |
| `accept`, `cancel` | Accept `id` or the stock marks/selection when omitted, or close without accepting. Empty implicit acceptance stays open. |
| `replay` | Close and return the original input to the base map once. Valid only for input events. |
| `foreground` | Invoke the named `function` with a frozen snapshot on an explicit key gesture. |

Only a `key` or `command` from a real keystroke may request `accept` or
`foreground`. A foreground result inherits that gesture once. Limit
`open`, `results` and `resize` to `default`, `stay`, `select` and `cancel`
plus private state changes. This prevents callback-driven refresh loops
and keeps a background reply from dispatching an editor action. Stock
single-match insertion belongs to the initial Tab offer, before `open`.

An update can implement behavior that depends on the current query. For
example, Escape can clear a nonempty filter before closing the menu.

```rc
fn ribbon-update {
    if (~ words{get (event kind) $1} command) {
        if (~ words{get (event name) $1} cancel) {
            if (! ~ words{get query $1} '')
                yield {{action set-query query ''}}
        }
    }
    yield {{action default}}
}
menu define ribbon {{offer query update ribbon-update render ribbon-view}}
```

Use the [keymap](../../specs/keymaps.md) decoder and prefix rules. Explicit
user `bind completion` overrides win and run directly. Next come frontend
bindings, then presets and caller-specific fallback. Deliver these as
events to `update`, with `default` applying the resolved operation once.
Normalize editor actions to menu commands, including Escape as `cancel`.
Use `menu unbind NAME KEYS` to reveal the underlying binding. Preserve
picker-specific Tab marking
and the stock completion fallback that retries a key against the base map.
Ordinary shell command bindings keep their existing suspend and refresh
semantics. Clear pending sequences on close. Keep Ctrl-C, Ctrl-Z, EOF and
terminal recovery under editor control. Ctrl-C can always dismiss a broken
frontend. A function cannot acquire the terminal during a redraw.

## Matching, annotation and drawing

Allow independent overrides with `menu match CONTEXT FUNCTION` and
`menu annotate CONTEXT FUNCTION`. Each walks the same route hierarchy,
then falls back to the active definition and finally stock. Use `stock` as
an explicit override and `menu reset CONTEXT match` or `annotate` to clear
one. A new frontend can therefore reuse a user's matcher and annotations.

`match` returns an ordered vector of distinct IDs from `ids`. Run it on
source or query changes, before annotation. It receives only `context`,
`cwd`, `buffer`, `cursor`, `ids`, `items` and `query`. The stock matcher uses all
query words across label, group and description. Preserve the editor-action
picker's exact-name preference. On a refresh keep the selected ID when
still present, otherwise choose the first match or `''`. `annotate` returns
a dictionary from visible IDs to supplemental text. Expose that text as
`annotation` on each visible item for rendering, defaulting to `''`.
Give `annotate` the matcher's fields plus `visible`, restricting `items`
and `ids` to that page. Decorations depending on selection, marks, viewport
or private state belong in `render`, which receives the full snapshot.

This is matching **within the menu**. Tab's existing provider precedence,
`complete matching`, deduplication, fallback and common-prefix calculation
still determine the initial set. A matcher cannot recover candidates a
source has discarded. Supporting a new shell-word matcher later requires
an earlier hook in `Registry::collect` and a policy for dynamic sources
that filter internally. Keep that separate from accepting a menu choice.

`render` yields `rows`, a vector of rows containing ordered spans. A span
has literal `text` and an optional theme `role`. A frontend can compose
multiple candidates on one row, headings, a counter or a detail pane. The
following frontend shows just the query and selected label. Stock navigation
still cycles through the full match list.

```rc
fn ribbon-view {
    id=words{get selected $1}
    query=words{get query $1}
    label='No matches'
    if (data test get loading $1) label='Searching…'
    if (! ~ $id '') label=words{get (items $id label) $1}
    yield {{rows ((
        {{text '> ' role completion_query}}
        {{text $query role completion_query}}
        {{text '  ›  '}}
        {{text $label role completion_selected}}
    ))}}
}
```

Use the existing `completion_selected` and `completion_description` roles.
Add `completion_query`, `completion_group`, `completion_match` and
`completion_mark` to the theme schema. Unmapped roles use plain text, with
the existing selection fallback. Respect color policy. The editor escapes
controls, clips at grapheme boundaries by terminal cell width, limits the
frame to `rows`, restores styles and owns the cursor. A renderer can request
less space by returning fewer rows. Keep the current inline menu region
and stock eight-row cap for the first release.

## Calling an interactive program

An ordinary helper can call other functions and use command substitutions
for bounded noninteractive work. An interactive program needs exclusive
terminal access. `menu bind ribbon ctrl-t foreground choose-fzf` requests
that handoff from inside an open menu. A frontend can also yield
`{{action foreground function choose-fzf}}` in response to a key command.

```rc
fn fzf-lines {
    for (id in words{get matches $1}) {
        printf '%s\t%s\n' $id words{get (items $id label) $1}
    }
}

fn choose-fzf {
    picked=``$nl{
        fzf-lines $1 | fzf --delimiter $tab --with-nth 2.. --accept-nth 1
    } || { yield {{action stay}} }
    if (! ~ $#picked 1) yield {{action stay}}
    yield {{action accept id $picked(1)}}
}
```

The helper chooses its own format. Here it prints a hidden ID and a
printable label, and asks a version of `fzf` supporting `--accept-nth` to
return only the ID. The checked substitution maps a nonzero exit, including
Escape, to `stay`. An accepted ID still goes through the caller's normal
acceptance path. `fzf` is optional. Other functions can use completely
different programs, input formats and exit conventions.

1. Require a ready session and current matches. Freeze the session and its
   candidate table, clear pending chords, erase the frame, flush output,
   leave raw mode and disable bracketed paste. Stop reading editor input.
2. Invoke the rc function in an isolated foreground shell snapshot with
   access to the controlling terminal. Use normal foreground process-group
   handling for its pipeline and a separate structured return channel.
   Stdout belongs to the function. Its assignments, directory and status
   stay local. Interactive input can take as long as the user needs.
3. On every return path reclaim the terminal, restore editor settings,
   remeasure the viewport and redraw. Permit only `stay`, `cancel` or
   `accept` from the helper. Validate an explicit ID against the frozen
   matches before committing. An invalid result, interruption or failed
   invocation returns to the menu with the draft intact. If a job stops,
   follow shell job control and invalidate its return channel so a later
   resume cannot edit the draft. A terminal restoration failure exits the
   editor through its normal I/O error path.

## Responsiveness and recovery

Keep stock interactions native. A definition that only replaces drawing
uses native input handling. For rc hooks use isolated, cancellable work
with captured diagnostics, disconnected terminal streams and the existing
structured value limits. Keep the shell responsive to new input and
interrupts. Never run a process per candidate. Batch annotations for the
visible page and cache them within the session by source revision, query
and visible IDs.

Serialize state-changing input in order. Coalesce obsolete render and
resize requests. Tag work with session, draft, source, query and view
revisions as applicable. Ignore late results. During a live query refresh
consume acceptance, marking and foreground requests immediately, including
Enter pressed while loading. Require a fresh key after the current results
are displayed. Keep query editing and cancellation available throughout.
Preserve file marks across scans by exact
path within the original directory. Clear provider marks on a new request,
as the provider contract supplies no stable identity across replies.

Proposed initial limits are 100 ms per automatic callback, 64 KiB per
encoded reply and 1 MiB per candidate snapshot. Measure typing latency on
large directories before freezing those limits. Never silently truncate a
candidate set to fit. A missing function, timeout, malformed result,
unsupported action or oversized snapshot switches this session to stock,
with a single diagnostic. Preserve the current valid selection, query and
marks. Discard partial effects and private state. Keep the menu open even
for a single choice. A failed update consumes its triggering key, avoiding
accidental acceptance or submission. A fresh invocation retries the chosen
frontend. Cancel and reap obsolete workers and their subprocesses.

## Implementation boundaries and acceptance

Extract the selection session and caller operations from
`src/editor/mod.rs` and `src/editor/picker.rs`. Route both Tab delivery
paths through the same offer decision. Keep the stock renderer in
`src/editor/render.rs` and share its clipping and style handling with rc
frames. Extend `src/session.rs` at the editor hooks, reusing the capture
and foreground utility machinery where their terminal requirements agree.
The worker transport must carry the category and retain the original edit.
Leave worker reuse, internal Rust types and cache representation to the
implementer. Compare a persistent session worker with snapshot calls using
measured keystroke latency.

- Run existing editor, completion, picker, binding and theme tests against
  stock. Cover both native dialects, classic compatibility and an empty rc
  file. Check synchronous and asynchronous Tab with zero, one, common-prefix
  and ambiguous results under each offer policy.
- Source the examples. Use the same frontend for `git switch` and Alt-X.
  Exercise Escape twice, a custom key, a user override, a theme switch and
  a matcher that reverses duplicate labels. Verify the chosen payload,
  exact draft recovery and undo. Exercise a second layout showing several
  choices per row and navigation implemented by `update`.
- Verify that a delayed provider reply after Enter and an `accept` returned
  on resize cannot run an action. Test category fallback and annotation
  reuse after a selection change within a page.
- Cover multi-selection across refreshes, stale IDs, changed directories,
  kill-ring replacement, a provider returning out of order, a very narrow
  terminal, wide and combining characters, pasted text and escape bytes.
- Force a timeout, oversized result and invalid action. Verify one
  diagnostic, a usable stock menu and no delayed edits or orphan workers.
- On Linux and macOS pseudo-terminals, use a small foreground fixture that
  checks terminal ownership, reads a key and returns an ID. Exercise accept,
  Escape, missing executable, Ctrl-C, stop/resume and resize. Verify status,
  history, cursor, paste mode and the next foreground command. Smoke-test
  the example with `fzf` when available.
