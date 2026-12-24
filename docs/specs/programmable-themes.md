# Programmable prompt themes

This spec extends the [theme spec](themes.md) with a function that can
return a whole prompt. A theme author can use ordinary rcrs functions and
external utilities to decide what to display. The editor handles styles,
terminal cell widths, alignment, and drawing. The interface uses existing
rcrs syntax and retains declarative layouts and text-producing segments.

## Porting model

| Upstream idiom | Translate to rcrs |
| --- | --- |
| Bash `PROMPT_COMMAND` gathers display data and builds `PS1` and `PS2`. Prompt escapes add fields and mark nonprinting bytes. | Compute shared data in one prompt function, then return primary and continuation layouts. Use named styles and context fields in place of escape sequences. [Bash interactive behavior](https://www.gnu.org/software/bash/manual/html_node/Interactive-Shell-Behavior.html) · [Bash prompt expansion](https://www.gnu.org/software/bash/manual/html_node/Controlling-the-Prompt.html) |
| Zsh `precmd` prepares data for `PROMPT` and `RPROMPT`. Prompt expansion can choose colors, shorten paths, and interpolate command results. | Move display preparation into the prompt function. Use rc conditionals to choose text and styles, and return the left and right layouts together. [Zsh hook functions](https://zsh.sourceforge.io/Doc/Release/Functions.html#Hook-Functions) · [Zsh prompt expansion](https://zsh.sourceforge.io/Doc/Release/Prompt-Expansion.html) · [Zsh parameters](https://zsh.sourceforge.io/Doc/Release/Parameters.html) |
| Fish runs functions for the left prompt, right prompt, and vi-mode indicator. Those functions print the prompt, including their color selections. | Port the functions as rc helpers, then assemble their text and styles in one returned layout. Use the editor mode from the context to choose a badge or glyph. [Fish prompt functions](https://fishshell.com/docs/current/prompt.html) · [Fish mode prompt](https://fishshell.com/docs/current/cmds/fish_mode_prompt.html) |

Shell initialization and other stateful setup belong in the usual rc
startup file. A programmable prompt uses a subshell snapshot. This gives
ports a place to move the presentation work from a stateful Bash or Zsh
hook while keeping the responsibilities of shell initialization and redraw
distinct. Automatic `fn prompt` runs in classic Rakitzis compatibility mode.
New lifecycle hooks and transient prompts can be specified separately.

## Define a programmable theme

Add one `prompt` record to `theme define NAME LAYOUT`. It takes a `name`
and an optional `args` list of strings. The equivalent flat record is
`-- prompt FUNCTION [arg VALUE ...]`. Duplicate prompt records are an error.
Resolve the named callable when starting a render. Redefining the function
takes effect on the next prompt. Call it with the configured arguments
followed by the context dictionary, so a function with no configured
arguments receives the context in `$1`.

```rc
fn demo-prompt {
    directory={:get cwd $1}
    clock=`{date '+%H:%M'}
    accent=ok
    if (~ *_{:get {{status, failed}} $1} true)
        accent=error

    yield {{
        primary: {{
            {{text: $directory, style: directory}},
            {{kind: line_break}},
            {{text: '❯ ', style: $accent}},
        }},
        right: {{{{text: $clock, style: muted}}}},
        right_line: 1,
        continuation: {{{{text: '> ', style: muted}}}},
    }}
}

layout={{
    {{record: style, name: directory, fg: cyan, attrs: {{bold}}}},
    {{record: style, name: ok, fg: green}},
    {{record: style, name: error, fg: bright-red, attrs: {{bold}}}},
    {{record: style, name: muted, fg: cyan, attrs: {{dim}}}},
    {{record: prompt, name: demo-prompt}},
}}
theme define demo $layout
theme use demo
```

The programmable callback uses the [existing structured result
channel](data-operations.md#function-calls-and-structured-results). Its
explicit `yield` or final value-producing command supplies one result.
Existing `function` segments continue to capture stdout as plain text.
The callback and structured definition syntax are available in rcrs mode.
In `--rc-compat`, the legacy prompt and flat text-segment configuration
remain available.

## Context

The shell passes a read-only snapshot as an ordinary value. Assignments to
a copy follow ordinary rc scoping. Fields use shell strings, exact integers,
booleans, dictionaries, lists, and null from the
[structured value model](structured-values.md).

In an interactive rcrs session, `theme context` returns a fresh snapshot with
the same fields as the callback argument. It uses the current shell status
and the editor mode a fresh prompt starts in. Its `preview` field is false.

```rc
theme context |> :to json
theme context |> :get {{status, code}}
theme context |> :to json | jq .
```

| Field | Type and meaning |
| --- | --- |
| `cwd`, `home` | Current directory and home directory. Home can be null. Preserve original path bytes. |
| `user`, `host` | Username and hostname as strings or null when unavailable. |
| `git_branch` | Branch name or detached commit abbreviation from passive repository metadata, otherwise null. |
| `status` | Dictionary with `code` as the numeric status, `failed` as a boolean, and `words` as the selected dialect's raw status words. Use `failed` for tests common to both dialects. |
| `duration_ms` | Last command duration in whole milliseconds, or null on startup. |
| `jobs` | Dictionary with integer `active` and `stopped` counts. Active includes stopped jobs. |
| `mode` | One of `emacs`, `vi-insert`, or `vi-normal`. |
| `columns`, `rows` | Current terminal dimensions in cells. Use the editor's fallback dimensions when a preview has no terminal size. |
| `preview` | Boolean. True for `theme preview` and `theme browse`. |
| `color`, `glyphs` | Effective color capability and glyph preference. Color is `none`, `ansi16`, `ansi256`, or `truecolor`. Glyphs are `plain` or `powerline`, with `plain` as the default and `rcrs_prompt_glyphs=powerline` as the opt-in. |

The callback inherits shell variables, functions, environment, and cwd.
The callback's initial `$status` agrees with `status.words`. Preview captures
the same fields for the shell state at the time of the preview.
Use known shell variables such as `$VIRTUAL_ENV` directly and external
utilities such as `date`, `id`, and `awk` for theme-specific fields.

The built-in `git` segment and bundled programmable themes use `git_branch`
from the same passive prompt snapshot. Worktree status and ahead/behind counts
are unknown. User-configured callbacks and external themes can execute programs;
register and select these only when you trust their behavior.

## Result and layout

Return a dictionary with optional `primary`, `right`, and `continuation`
lists. Omitted slots use the registered declarative layout. An empty list
clears that slot for the current render. A result can also include
`right_line`, either `last` (the default), a positive integer, or a string
containing a positive decimal index. It associates the right prompt with
a one-based logical line in the primary prompt.

Each list contains node dictionaries. Report unknown keys, unknown styles,
and invalid node types with the theme, slot, and node index. Validate the
whole value before displaying it.

| Node | Options and behavior |
| --- | --- |
| `{{text TEXT}}` | Text is one rcrs string. An optional `style` names a registered style or supplies an inline dictionary with `fg`, `bg`, and `attrs`. Empty text disappears. Escape control bytes and invalid UTF-8 exactly as for existing themed text. |
| `{{kind line_break}}` | Starts a new logical line. Allowed in the primary layout. |
| `{{kind fill glyph '-'}}` | Repeats a printable one-cell glyph to consume the remaining width on a nonfinal primary line. Optional `style` follows the text-node rules. Allow one fill per logical line. Skip it if there is no room. |
| `{{kind separator}}` | Draws a transition between styled runs. Optional `glyph` and `fallback` override the Powerline and plain characters. Defaults are `` and `>`. |

Strip empty runs before resolving transitions. Drop leading separators and
collapse adjacent separators. The renderer takes the foreground of a
Powerline separator from the visible block on its left and the background
from the visible block on its right. A trailing separator ends at the
terminal's default background. Use the portable fallback with plain glyph
settings or disabled color. A theme author can choose glyphs in rc.
The renderer owns their measurement and style emission.

Measure the right prompt before allocating any fill. Reserve its width and
the usual blank cell when both sides fit. If alignment fails, omit the right
prompt and give the remaining width to the fill. Right alignment on the final
primary line uses the existing input collision and overlay rules. On an
earlier logical line, align it when the line fits in one display row and
has a blank cell between the left and right content. Hide it when the
selected line is absent or wrapped, or when the editor overlay requires
the space. Right and continuation layouts each occupy one logical line.

## Evaluation and errors

- Publish the declarative layout immediately, then run the prompt callback
  in a subshell using the existing bounded prompt-worker lifecycle.
  A theme can provide explicit fallback text using its ordinary records.
  Registered styles and editor roles continue to come from `theme define`.
- Use a separate, length-prefixed result pipe for the returned value. The private
  encoding carries the supported result types, including original shell
  string bytes, separately from stdout. Redirect callback stdout and stderr to
  `/dev/null` and close stdin. Send a single result or error frame.
  Command substitutions inside the callback can still capture a utility's
  output. Start with the existing 500 ms deadline and a 64 KiB encoded frame
  limit. Check the length before allocating. Cancel and reap the worker if
  it exceeds either bound or the prompt closes.
- Use one callback per prompt snapshot. A fresh prompt, new theme
  definition, changed editor mode, or changed job counts can open a new
  snapshot. Coalesce a burst of resize events and repaint the last
  accepted layout at the new width while waiting. Start a new work item
  for the latest snapshot once the resize settles. Ordinary keypresses,
  continuation, and redisplay reuse the accepted result for the same
  snapshot. Scheduled results carry theme, prompt, and snapshot identity.
- Commit a successful result atomically for its matching snapshot.
  A missing result, invalid value, nonzero status, timeout, or transport
  failure uses the declarative layout. Report the diagnostic in
  `theme preview`. The browser keeps the picker responsive, shows the
  fallback if necessary, and cancels stale work when the selection changes
  or a search has no matches. Enter still selects the registered theme.
- Assignments, cwd changes, and exit status stay in the callback subprocess.
  Prompt functions are trusted code, including in preview. External
  commands retain their ordinary access to files and services.

## Implementation and acceptance

1. **Structured callbacks.** Validate the new record and result nodes, pass
   the context through the evaluator, and deliver one result through the
   worker. Run the documented clock and status example. Check that a single
   call can supply all slots, configured arguments preserve their boundaries,
   and payloads with spaces, empty strings, and non-UTF-8 text render safely.
   Cover unavailable fields, errors, stale updates, limits, and child reaping.
   Confirm existing themes and text-function segments behave as before.
2. **Prompt layout.** Add earlier-line right alignment, fill, and
   background-aware transitions. Exercise wrapped and wide glyphs, varying
   terminal dimensions, hidden middle and trailing blocks, fallback colors
   and glyphs, and multiline input in a pseudo-terminal. Compare browser
   previews with the actual prompt at the same width.
3. **Port trials.** Port one Bash clock-and-status theme, one Zsh prompt
   using shared Git and right-side layout, and one Fish prompt with a
   mode-sensitive marker and Powerline blocks. Preserve their notable
   layouts and record gaps in the [theme library](../theme-library/README.md).
   Verify editing stays responsive during a slow utility and that Git work
   can be shared across slots within one call.
