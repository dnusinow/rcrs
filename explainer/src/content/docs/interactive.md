---
title: Interactive shell
description: Follow a keystroke through terminal input, key maps, draft validation, history, and the next prompt.
---

`Session` owns the conversation with the user. `Editor` owns the draft and its overlays. `Shell` owns variables, functions, execution, and job state. `EditSession` connects them by implementing the editor's `Hooks` trait. The same executable also has a buffered reader for script files and piped input. [Entry point](https://github.com/dnusinow/rcrs/blob/main/src/main.rs) · [Session and hooks](https://github.com/dnusinow/rcrs/blob/main/src/session.rs)

```text
terminal bytes → Event → binding/action → editor State
                                            │
                           Enter ────────────┘
                             ↓
        Hooks::check → Complete / Pending / Error
                         │           │         │
                         │        more input   diagnostic
                         ↓
              Outcome::Submitted
                         ↓
          history → Shell evaluation → next prompt
```

## From bytes to an edit

`Terminal` saves the original terminal settings, enters raw mode, and decodes input into events such as text, arrows, modifiers, interrupts, and bracketed paste. Its suspend and resume methods let terminal-facing operations temporarily leave the editor's input mode. Its drop handler restores the terminal settings. [Terminal input](https://github.com/dnusinow/rcrs/blob/main/src/editor/input.rs)

`State` stores the UTF-8 draft, cursor, mode, selection, undo snapshots, and kill ring. Cursor positions are byte offsets. Character movement steps by grapheme cluster, and layout measures display width in cells. For example, moving left across a letter with a combining accent takes one editor step even though the letter and accent occupy multiple bytes. `Frame::build` combines the draft with prompts, highlights, suggestions, and overlays. `Display` paints the frame and positions the terminal cursor. [Editor state](https://github.com/dnusinow/rcrs/blob/main/src/editor/mod.rs) · [Frame and display](https://github.com/dnusinow/rcrs/blob/main/src/editor/render.rs)

## How bindings pick an action

The editor uses separate maps for Emacs, vi insert, vi normal, and overlays such as completion and history search. `Bindings::lookup` considers user bindings, legacy aliases, and built-in shortcuts. `ChordState::feed` tracks the pending sequence and its deadline. A timed chord that expires can dispatch its first key normally. If a second key fails to match a timed chord, the editor dispatches that fallback and retries the second key. [Binding lookup and dispatch](https://github.com/dnusinow/rcrs/blob/main/src/editor/bindings.rs)

Try this in an interactive rcrs session, then type a draft and press Alt-G. The action picker opens over the draft. Choose an action or dismiss the overlay with Escape.

```rc
bind emacs alt-g editor browse-editor-actions
```

`EditSession::binding_action` can recognize an editor builtin directly. A binding can also run a shell command through `run_binding` and collect requested editor actions for dispatch when it returns. The binding layer is where to look when wiring a new shortcut to functionality the shell already has. [Keymap adapter](https://github.com/dnusinow/rcrs/blob/main/src/session/keymap.rs) · [Keymap spec](https://github.com/dnusinow/rcrs/blob/main/docs/specs/keymaps.md)

## What Enter hands to the shell

Try entering the first line below, then entering the second line at the continuation prompt. The draft parser recognizes the unfinished block after the first Enter. The second Enter submits the whole block.

```rc
{ echo one
  echo two }
```

`EditSession::check` asks shared analysis for the draft diagnostic. A complete draft yields `Outcome::Submitted`. An incomplete draft stays in the editor with a continuation prompt. The session records accepted source before evaluation, so a submitted command that runs and fails can still appear in history. An interruption or rejected draft returns control to the session loop. [Editor submission](https://github.com/dnusinow/rcrs/blob/main/src/editor/mod.rs) · [Session loop](https://github.com/dnusinow/rcrs/blob/main/src/session.rs)

## History and jobs across prompts

History entries carry the command source, timestamp, and an optional working directory. `History` keeps a bounded in-memory view and can persist entries in a versioned, framed journal. A separate lock file coordinates writers. Compaction writes a replacement and atomically renames it, and readers reopen the journal by path. Ctrl-R loads a copy of a matching command into the draft. Prefix suggestions prefer the current directory before looking across all history. [History implementation](https://github.com/dnusinow/rcrs/blob/main/src/history.rs) · [History behavior](https://github.com/dnusinow/rcrs/blob/main/docs/specs/history.md)

While the editor waits for input, its notification hook polls the shell for job events and updates the job counts used by the prompt. The session checks for stopped jobs on EOF and hangs up jobs when it exits. On an enabled Ghostty terminal it also emits directory, prompt, and command lifecycle markers to stderr around the editor and evaluator. [Job tracking](https://github.com/dnusinow/rcrs/blob/main/src/jobs.rs) · [Terminal markers](https://github.com/dnusinow/rcrs/blob/main/src/session/terminal_integration.rs)

Follow the draft into [syntax analysis](../syntax/) and [execution](../runtime/), or see how the editor asks for [completion and help](../completion/).
