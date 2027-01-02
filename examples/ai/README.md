# `namespace ai` — Phase 1 Pure-`rcrs` Agent Collaboration Module

Pure-`rcrs` implementation of Ring 2 from [docs/specs/agent-interaction.md](../../docs/specs/agent-interaction.md) (evolved from the `apkg` prototype) with zero changes to the Rust interpreter.

## Quickstart

In interactive `rcrs` sessions, `namespace ai` is **loaded by default** (pass `--clean` to opt out):

```rc
# Qualified out of the box (never pollutes bare commands):
ai:git status |> ai:browse |> ai:jump

# Or import chosen commands into bare scope:
import ai ask browse jump decide use model
```

For batch scripts or overriding with a local checkout:

```rc
. ./examples/ai/ai.rc
# or from any directory:
. /abs/path/to/examples/ai/ai.rc /abs/path/to/examples/ai
```

## Editor Panel (`ai:panel`), Inspect Through Cursor & Live Inbox Badge

Bind `ai:panel` in `~/.config/rcrs/rc` to open the suspended draft panel (using `editor state`, `editor meta`, `editor inspection`, `ai:ask --turn`, `ai:preview-draft`, and `editor replace --if-revision`):

```rc
bind emacs 'ctrl-x a' ai:panel
```

Press `Alt-I` (`editor inspect-through-cursor`) while editing any finite native `|>` pipeline to capture its typed value and provenance once without submitting the draft, then press `Ctrl-X a` to ask about it or browse rows (`b`) in `ai:panel`.

Add a live pending-inbox badge to a programmable prompt theme (updated asynchronously via `editor watch` + `editor redraw` with zero polling):

```rc
fn prompt_ai_inbox {
    ai:inbox-badge
}
# Watch a notification pipe/FIFO on FD 8 for instant badge redraws:
# ai:watch-inbox 8
# Or connect an ACP / Unix-socket JSON-RPC transport:
# ai:transport-connect --socket /tmp/agent.sock
```

## Harness Profiles & Fast In-Session Switching

Define profiles in `~/.config/rcrs/rc` or interactively. Transport lifetime (`headless`, lazy per-shell `stdio` coprocess, or external `unix` socket daemon) is orthogonal to wire protocol (`acp`, `codex-app-server`, `claude-stream-json`). External daemon startup and supervision remain strictly outside `rcrs`.

```rc
# Codex warm per-shell coprocess (`codex app-server --stdio`, boots once per shell)
ai:define codex-warm {{
    provider: codex,
    model: 'gpt-5',
    transport: stdio,
    policy: read-only,
}}

# Codex shared external Unix daemon (run `codex app-server --listen unix:///tmp/codex.sock` externally)
ai:define codex-daemon {{
    provider: codex,
    transport: unix,
    socket: '/tmp/codex.sock',
    policy: read-only,
}}

# Claude Code warm bidirectional stream-json coprocess (supports native --no-tools)
ai:define claude-warm {{
    provider: claude,
    model: sonnet,
    transport: stdio,
    policy: read-only,
}}

# Standard ACP harnesses over lazy stdio coprocess (agy acp, opencode acp, gemini --acp, claude-agent-acp)
ai:define agy-acp {{
    provider: agy,
    transport: acp,
    policy: read-only,
}}

ai:define opencode-acp {{
    provider: custom,
    transport: acp,
    cmd: {{opencode, acp}},
    policy: read-only,
}}

ai:define gemini-acp {{
    provider: custom,
    transport: acp,
    cmd: {{gemini, '--acp'}},
    policy: read-only,
}}

# Stateless zero-setup headless profile
ai:define fast {{
    provider: agy,
    model: flash,
    transport: headless,
    policy: no-tools,
}}

ai:use codex-warm
```

Switch rapidly or manage warm connections during a shell session (scoped to the current shell unless `--save` is passed):

```rc
ai:use fast                        # switch active profile
ai:use claude                      # switch provider directly
ai:model opus                      # flip just model
ai:transport stdio                 # flip transport lifetime (headless|stdio|acp|unix)
ai:protocol codex-app-server       # flip wire protocol (acp|codex-app-server|claude-stream-json|custom)
ai:transport status                # show live connection state and active warm connections
ai:transport restart               # reset warm connection (lazy coprocess respawns on next turn)
ai:transport close --all           # tear down all warm connections in this shell
ai:policy no-tools                 # flip just isolation policy
ai:use                             # interactive picker over profiles + detected CLIs
ai:use --reset                     # return to startup / saved default
ai:config                          # inspect effective settings, provenance & live connection state
ai:status --short                  # compact label for programmable prompt themes
```

## Key Workflows

### 1. Agnostic Yes/No Decision Queue (`ai:decide` / `ai:inbox`)

```rc
# Pipe any external Yes/No orchestrator directly through ai:decide:
yn list --json | :read json - |> ai:decide |> :to json | yn resolve

# Or drain pending decision cards from $RCRS_AI_DIR (or configured $RCRS_AI_INBOX_SOURCE):
ai:inbox --count
ai:inbox
```

Keys inside `ai:decide`: `y` (yes), `n` (no), `d` (defer), `c` (comment), `o` (`ai:jump`), `?` (toggle detail/action/value), `q` (quit early).

### 2. Resumable Turns & Safe Draft Preview

```rc
t={ai:ask --turn 'Write a pipeline for failed jobs in jobs.json'}
ai:preview-draft $t                # formats via rcrs --format + lints via rcrs --analyze (zero eval)
t2={ai:ask --turn --resume 'Show names on stdout instead'}
ai:preview-draft --base $t(draft_edit)(source) $t2
```

### 3. Multi-File Review & Local Exploration

```rc
ai:git status |>
    ai:filter lam{ :get group '' $1 |> ':eq?' modified } |>
    ai:ask 'Review these files for obsolete collection syntax' |>
    ai:browse |>
    ai:handback --note 'Fix these two' --copy
```

## Desugared Native `:update items` Equivalents

`ai:filter`, `ai:map`, and `ai:sort-by` are thin wrappers over native `:update items`:

```rc
# Sugar:
$b |> ai:filter lam{ :get group '' $1 |> ':eq?' high }

# Exact native rcrs equivalent:
$b |> :update items lam{ :filter lam{ :get group '' $1 |> ':eq?' high } $1 }
```

## Environment Variables

| Variable | Default / Fallback | Purpose |
| --- | --- | --- |
| `RCRS_AI_ROOT` | `$1`, existing `ai:root`, `./examples/ai`, `.` | Module directory |
| `RCRS_AI_DIR` | `$RCRS_APKG_DIR`, else `/tmp/rcrs-ai-<uid>` (`0700`) | Handoff & inbox store |
| `RCRS_AI_BIN` | `$0` (if executable), else `rcrs` on `PATH` | `rcrs` binary for `--format`/`--analyze`/`--check`/preview |
| `RCRS_AI_PICKER` | `fzf` on `PATH`, else `builtin` fallback | Picker command or `builtin` |
| `RCRS_AI_EDITOR` | `code` on `PATH`, macOS VS Code, `VISUAL`, `EDITOR` | Editor for `ai:jump` |
| `RCRS_AI_CLIPBOARD_CMD` | `pbcopy`, `wl-copy`, `xclip` | Clipboard for `ai:handback --copy` |
| `RCRS_AI_PROFILE`, `RCRS_AI_PROVIDER`, `RCRS_AI_MODEL`, `RCRS_AI_TRANSPORT`, `RCRS_AI_PROTOCOL`, `RCRS_AI_SOCKET` | Auto-detect installed CLI | Env defaults |
| `RCRS_AI_CODEX_BIN`, `RCRS_AI_AGY_BIN`, `RCRS_AI_CLAUDE_BIN`, `RCRS_AI_CUSTOM_CMD` | Provider CLI on `PATH` | Provider executables |
| `RCRS_AI_PROGRESS` | Auto on TTY (`0` disables, `1` forces) | Live stderr progress status line during warm streaming turns (suppressed by `-q`/`--quiet`) |
| `RCRS_AI_TRACE` | Off (`1` enables; same as `ai:ask --trace`) | Print per-phase millisecond timing breakdown (`ensure_conn`, `connect`, `ensure_session`, `turn_ack`, `first_event`, tool calls, `turn_complete`, deltas, `finalize`, `save`) to stderr |
| `RCRS_AI_INBOX_SOURCE`, `RCRS_AI_INBOX_SINK` | Local `$RCRS_AI_DIR` decisions store | External Yes/No queue bridge |
