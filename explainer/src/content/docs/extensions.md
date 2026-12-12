---
title: Pickers and Starship
description: Locate the extension points for custom picker sources, menu frontends, and a possible Starship adapter.
---

rcrs already accepts programmable picker sources and programmable prompts. A picker function supplies rows to the built-in menu. A theme function describes a layout for the editor to render. These interfaces give you two starting points for exploring pluggable menus and Starship. [Picker API](https://github.com/dnusinow/rcrs/blob/main/README.md) · [Programmable themes](https://github.com/dnusinow/rcrs/blob/main/docs/specs/programmable-themes.md)

## Add a source to the existing menu

In rcrs mode, define a function and bind the provider action. Press Alt-G on a draft to open a menu with two choices. Select **Production** to insert the shell argument `'prod'` at the editor's calculated replacement range.

```rc
fn pick-environment {
    yield ({{label Development value dev}} {{label Production value prod}})
}
bind emacs alt-g editor pick-provider pick-environment
```

```text
editor draft, cursor, cwd, query
                ↓
       rcrs provider function
                ↓
      [{ label, value, description? }]
                ↓
       editor picker, marks, keys
                ↓
        rc-quoted draft insertion
```

The session passes a dictionary as `$1`. It calls the function again as the search query changes and decodes each reply as a vector of records. The editor owns selection and can mark multiple results. Labels are display text and values are insertion data, so the provider returns `prod` without shell quoting. The function runs through the session's structured capture machinery. [Provider context and decoding](https://github.com/dnusinow/rcrs/blob/main/src/session/picker.rs) · [Picker events](https://github.com/dnusinow/rcrs/blob/main/src/editor/picker.rs) · [Session worker dispatch](https://github.com/dnusinow/rcrs/blob/main/src/session.rs)

## Decide what to make pluggable

| Desired change | Where to work |
| --- | --- |
| Search project tasks, Git refs, environment names, or another data source | Use `editor pick-provider` and keep the editor's keyboard handling and rendering. |
| Change completion for a command when Tab is pressed | Register a completion provider. The completion API takes the command context and can offer a shared prefix and replacement suffixes. |
| Change the appearance of built-in menus | Trace `CompletionMenu` in the editor and its rendering through `Frame`. A possible internal rendering interface could take rows, highlights, selection, and viewport while leaving buffer edits in the editor. |
| Run a separate interactive selector such as fzf | A proposed session adapter would hand off the terminal, pass stable row IDs and labels, and translate returned IDs into existing picker effects. On cancel or failure it could restore the draft and cursor, then redraw. |

An external selector has to share a terminal with the raw-mode editor. `Terminal` already has suspend and resume operations, and `EditSession` already owns shell-side effects such as changing directories. Keeping the adapter at that boundary would let the editor keep the existing quoting and replacement logic. A focused prototype could hand off one provider picker and exercise acceptance, cancellation, and multiple selections before attempting completion, history, and help overlays. [Editor menu and hooks](https://github.com/dnusinow/rcrs/blob/main/src/editor/mod.rs) · [Terminal ownership](https://github.com/dnusinow/rcrs/blob/main/src/editor/input.rs) · [Frame rendering](https://github.com/dnusinow/rcrs/blob/main/src/editor/render.rs)

### A query-first frontend as a second implementation

A possible design is to give the frontend control over search, navigation, and selection while the caller still supplies rows and decides what accepting a row does. The editor can continue to own buffer edits, redraw, and undo. A query-first menu for both Tab completion and the action picker would exercise the same interface with two different accept actions. If you want to replace matching as well, route the query to the provider or registry before it filters candidates. A frontend can reorder what it receives, but it cannot recover rows discarded upstream. [Completion and picker dispatch](https://github.com/dnusinow/rcrs/blob/main/src/editor/mod.rs) · [Provider contract](https://github.com/dnusinow/rcrs/blob/main/docs/specs/completion.md)

## How the prompt gets to the screen

The session builds a `PromptContext` from the working directory, previous status, elapsed command time, job counts, and other shell state. The editor adds viewport and mode information as it requests a prompt. A programmable theme gets a structured snapshot, runs in a bounded subprocess, and returns optional primary, right, and continuation layouts. The session displays the declarative layout while it waits or when the result fails validation. The editor measures widths and fits the right prompt alongside the editable buffer. [Prompt context and worker](https://github.com/dnusinow/rcrs/blob/main/src/session/prompt_program.rs) · [Result validation](https://github.com/dnusinow/rcrs/blob/main/src/themes/program.rs) · [Editor layout](https://github.com/dnusinow/rcrs/blob/main/src/editor/render.rs)

Inspect the callback's inputs in a native interactive session.

```rc
theme context |> emit json
```

## Where Starship could fit

Starship's shell integrations collect state, call `starship prompt`, and display the returned bytes. rcrs already collects most of the inputs for a similar adapter. The initial mapping could pass `status.code`, `jobs.active`, `columns`, and `duration_ms` to `--status`, `--jobs`, `--terminal-width`, and `--cmd-duration` respectively, using `--path` for the snapshot directory. Right and continuation prompts are additional invocations in Starship's Zsh integration. rcrs's dialect-specific `status.words` needs its own translation before it can reliably supply `--pipestatus`. [rcrs context fields](https://github.com/dnusinow/rcrs/blob/main/docs/specs/programmable-themes.md#context) · [Starship prompt API](https://starship.rs/faq/) · [Starship Zsh integration](https://github.com/starship/starship/blob/master/src/init/starship.zsh)

The output model is the significant seam. A programmable rcrs `text` node escapes control bytes, including Starship's ANSI escape bytes and literal newlines. A text-only prototype could run Starship with plain output and translate newlines into explicit primary `line_break` nodes. Preserving color could mean decoding a bounded set of SGR styles into rcrs text runs, then letting the existing renderer do the width calculation, style resets, and right-prompt alignment. A native adapter could reuse the prompt worker's timeout and fallback behavior for a missing or slow binary. These are candidate designs for the integration. [Text node decoding](https://github.com/dnusinow/rcrs/blob/main/src/themes/program.rs) · [Control-byte handling](https://github.com/dnusinow/rcrs/blob/main/src/core/mod.rs) · [Prompt rendering](https://github.com/dnusinow/rcrs/blob/main/src/editor/prompt.rs)

```text
rcrs snapshot → proposed Starship adapter → styled runs
                                             ↓
                        rcrs layout → draft + prompt frame
```


### Try one module before replacing the prompt

`starship module rust` shows what Starship detects for the current project. The smaller integration sketch is to feed one module into a segment of an existing rcrs theme, such as `workbench`. The full-prompt sketch adds left, right, and continuation output. Both hit the same styling boundary if you want Starship's colors. A single module lets you explore that boundary while rcrs continues to lay out the rest of the prompt. [Sample themes](https://github.com/dnusinow/rcrs/tree/main/examples/themes) · [Starship CLI](https://starship.rs/advanced-config/)
