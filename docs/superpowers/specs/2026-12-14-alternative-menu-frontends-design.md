# Alternative menu frontends for rcrs

**December 14, 2026 · Design proposals**

Try four opt-in frontends on the existing menu interface. Start with a
command palette for Alt-X and a grid for dense Tab results. A compact
details view covers candidates whose descriptions matter. An optional
finder provides a larger terminal view for a deliberate search.

## Which menu helps with which task?

| Proposed frontend | Use it when | What to borrow | First trial in rcrs |
| --- | --- | --- | --- |
| Grid | You want to scan many short choices | Fish's navigable pager, zsh's menu selection, and Vertico's grid | Tab over local Git branches |
| Command palette | You remember part of a command or its purpose | VS Code's Command Palette, Vertico's list, Orderless matching, and Helix's field filters | Alt-X with action names, shortcuts, and descriptions |
| Details | Similar labels need explanation | Neovim's completion documentation, Corfu's popup information, and Nushell's description menu | Tab over command flags and subcommands |
| Finder | You want a larger fuzzy search with your familiar keys | Telescope's finder, `fzf` and zsh's `fzf-tab` | Ctrl-T inside an existing completion or file picker |

## 1. Grid

Fish lets users move through its pager with arrows and page keys, and open
a filter when needed. Zsh's menu selection offers spatial movement.
Vertico supports a grid as one display mode. [Fish interactive use](https://fishshell.com/docs/current/interactive.html#tab-completion) · [Zsh completion listings](https://zsh.sourceforge.io/Doc/Release/Zsh-Modules.html#The-zsh_002fcomplist-Module) · [Vertico extensions](https://github.com/minad/vertico#extensions)

~~~text
git switch ▏
Branches  2/8
  main          [maintenance]   release
  topic/refactor support/1.x     staging
~~~

- Use `offer standard` on Tab. The grid appears when completion reaches a
  menu. A local Ctrl-F binding enables the filter. Explicit pickers already
  have a query.
- Fill a page in row-major order. Left/Right moves one cell, Up/Down moves
  one visual row, and Tab/Shift-Tab walks the page in reading order and
  continues across pages. Page keys move by one page. Clamp movement into
  a short final row to its last item. Enter accepts the focused choice.
  In file and provider pickers, keep Tab/Shift-Tab's marking behavior and
  use arrows or Ctrl-N/Ctrl-P to move without marking.
- Show names in the cells and the focused item's description below them
  when room permits. A row budget of one shows only the focused choice.
  Keep the same focused ID when resizing to a different column count.
- In rc, derive the page from `matches`, `selected`, `columns`, and
  `rows`. Have `render` and `update` share the same cell-index calculation.
  The host supplies literal spans and clips each row, while rc has no
  exposed terminal-cell width helper. Start with a multi-column layout
  for printable ASCII labels and use a single column for labels requiring
  Unicode width calculation. Add a host width helper only if real menu
  use warrants it.

**Acceptance.** Navigate a partially filled page, filter to zero and then
back to several items, and resize from three columns to one with focus
intact. Select the second of two identical labels and verify its own
candidate ID is accepted. Check that Tab still marks files when supported.

## 2. Command palette

VS Code makes commands searchable through one palette. Vertico, Orderless,
and Marginalia make vertical display, flexible matching, and annotations
independently configurable. Helix shows how column filters help when a
query could match a name or a description. [VS Code Command Palette](https://code.visualstudio.com/docs/editing/getting-started/userinterface#_command-palette) · [Vertico](https://github.com/minad/vertico) · [Orderless](https://github.com/oantolin/orderless) · [Marginalia](https://github.com/minad/marginalia) · [Helix picker filtering](https://docs.helix-editor.com/pickers.html#filtering-picker-results)

~~~text
Actions > line start
  beginning-of-line    Ctrl-A  ·  Move to the beginning of the line
  ...
~~~

- Bind it to `picker.editor-actions`. Type into the query immediately.
  Up/Down and Ctrl-P/Ctrl-N move, Enter runs the selected action against
  the current draft, and Escape clears the query before closing on a
  second press. Use the editor's current action descriptions and keymap
  shortcuts. The same list can be routed to a different picker with that
  picker's existing accept behavior.
- Make the first matcher case-insensitive. Require every whitespace
  term to match a label or source description, including terms in any
  order. Sort exact full-label matches first, then entries with all terms
  found in the label, then entries that need the description. Within each
  tier prefer label-prefix hits and preserve source order on ties. The
  built-in menu already matches unordered substring terms. The ranking
  and exact-label priority make this version useful.
- If a query has zero substring matches, try a subsequence match on
  labels, with shorter gaps ranked first. For example, `bofl` can find
  `beginning-of-line`. Give the current choice an explicit label and
  require Enter to run it. Check this fallback against short queries that
  produce many incidental matches.
- Trial an optional `name:`, `desc:`, and `group:` matcher after the
  plain query is usable. Each recognized prefix scopes its following term.
  Treat unknown prefixes literally. Use existing candidate fields. The
  editor runs annotations after matching, so annotations serve as display
  text. An independent matcher can also drive the grid or details view.

**Acceptance.** Find `beginning-of-line` by exact name and by words from
its description in either order. Give an exact match priority over one
that only mentions the term. Confirm the shortcut follows the active
keymap and that accepting the action moves the cursor in the open draft.

## 3. Details

Neovim exposes documentation for the current completion through its popup
option, Corfu offers several documentation displays, and Nushell has a
description layout alongside its columnar menu. Borrow the focused
explanation and put it in the available rows below the command line.
[Neovim completion options](https://neovim.io/doc/user/options.html#'completeopt') · [Corfu](https://github.com/minad/corfu) · [Nushell menu layouts](https://www.nushell.sh/book/line_editor.html#user-defined-menus)

- Use `offer standard` for `completion.argument` and its descendants.
  Show several names and reserve up to two rows for the highlighted
  candidate's source description or annotation. On a short terminal,
  show the selected name and fit as much description as the row budget
  permits. Hide the details area when the text is empty.
- Moving focus changes the displayed explanation. Keep the draft intact
  until Enter. Use `completion_selected` for focus and
  `completion_description` for explanatory text. A shared annotator
  can add context using the IDs and fields of the visible page.
- Build this first from existing option descriptions and subcommand
  summaries. File contents, Git diffs, and generated documentation need
  time and payload information. Keep those in the foreground finder or
  evaluate them separately as a host preview feature.

**Acceptance.** Move through similarly named options with a description,
without a description, and with an annotation. Check that focus, details,
and accepted option agree at both normal and small terminal sizes.
Escaping the menu preserves the original draft.

## 4. Finder

Telescope combines filtering, selection, and previews in a larger picker.
`fzf` provides a terminal finder and an optional preview command. Zsh's
`fzf-tab` demonstrates reusing completion results for that interaction.
[Telescope pickers and previewers](https://github.com/nvim-telescope/telescope.nvim#previewers) · [fzf previews](https://github.com/junegunn/fzf#preview-window) · [fzf-tab](https://github.com/Aloxaf/fzf-tab)

- Attach a foreground binding to an inline frontend, following the
  bundled `ribbon` example. Ctrl-T passes the current matched IDs and
  labels through an rc helper. Show the labels, optionally with a group
  or source description, and return just the selected ID. Let Escape
  return to the inline menu with its query and selection intact.
- Start with single selection. File and provider pickers can keep their
  existing marking keys in the inline menu. In the foreground helper,
  map a verified selection back through its ID. Use the original ID table
  even if two visible labels are equal or a label contains whitespace.
- Scope the generic finder to the current menu results and give it a fresh
  query. A user can clear
  the inline filter before invoking it to see the broader set. File
  preview would need a source that supplies a trustworthy path for the
  selected ID. A displayed label may be shortened or escaped, so treat
  it as display text. Decline preview when that source data is unavailable.
- Keep the handoff on a key press. The current interface opens a
  foreground helper from a ready menu through a deliberate key event.
  An external finder that replaces the initial Tab menu would need a
  separate editor entry point.

**Acceptance.** In a pseudo-terminal, accept and cancel from `fzf` with
duplicate labels. Check draft text, cursor, and selection on return.
Exercise missing `fzf`, Ctrl-C, and a resize during the handoff. Reuse
the current terminal ownership and stop/resume tests.

## Follow-on ideas that need editor support

| Idea | Why it helps | Smallest useful contract |
| --- | --- | --- |
| Reversible inline preview | Vim's wildmenu and Neovim's completion options make the proposed text legible while navigating. Seeing the actual shell quoting would be valuable for paths and arguments. [Vim command-line completion](https://vimhelp.org/cmdline.txt.html#cmdline-completion) · [Neovim completion options](https://neovim.io/doc/user/options.html#'completeopt') | Let the editor draw an uncommitted replacement using the original span and quoted payload. Cancel restores the draft, and accept produces one undoable edit. |
| Inspect a file or ref | A deliberate preview key can disambiguate similar paths or branches. Consult's configurable preview timing gives a model for expensive queries. [Consult preview](https://github.com/minad/consult#live-previews) | Give a preview provider the selected ID and typed, source-owned payload. Cancel obsolete work on navigation. Keep output bounded and render it as literal text. |
| Continue into a directory | A user can descend several levels with the picker open. Zsh offers accept-and-complete again while selecting directories. [Zsh completion listings](https://zsh.sourceforge.io/Doc/Release/Zsh-Modules.html#The-zsh_002fcomplist-Module) | Add a source-specific descend action that refreshes choices and retains a parent stack. Commit the final shell edit only on accept. |
| Choose a candidate action | A user can choose whether to insert a path, open it, or inspect it. Embark shows actions specific to a candidate's category. [Embark](https://github.com/oantolin/embark) | Have the caller advertise a list of supported actions for an ID. Require an explicit action gesture and dispatch through the caller. |

## Trial order

1. **Palette for Alt-X.** Verify that a shared frontend, matcher, and
   annotator compose without changing how a caller accepts a candidate.
2. **Grid for branch and command-name completion.** Exercise true
   two-dimensional navigation, resize, and both compact and wide displays.
3. **Details for arguments.** Fill it with source descriptions and try an
   independent annotator. Try the foreground finder binding on each view.

Register the trials as separate opt-in rc examples. Use the same completion
sources when comparing them. Check empty results, one result, long lists,
duplicate labels, Unicode, selection after refresh, and Escape in both
Emacs and vi editing modes. On both a narrow and a wide terminal, record
time and keystrokes for finding a branch, choosing an unfamiliar editor
action, and disambiguating similar flags. Use those trials to decide
which examples deserve to ship first.

The current menu API provides context routing, candidate IDs,
`update`, `match`, `annotate`, `render`, and a foreground action.
It renders within an inline budget of up to eight rows. Completion
matching operates on candidates supplied by the current source and
typed shell prefix. Menus should respect the existing callback time and
size limits. Measure latency before adding subprocess work to an
automatic callback. [Programmable menu frontend spec](2026-12-12-programmable-menu-frontends-design.md) · [Bundled ribbon example](../../../examples/menus/ribbon.rc)
