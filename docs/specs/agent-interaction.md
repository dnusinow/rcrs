# Working with agents in rcrs (`namespace ai`)

**Status: unified design specification.** This specification defines how `rcrs` supports modern and future agentic workflows **agnostically**—giving external coding harnesses, TUI tools, and background agent orchestrators clean shell primitives to build on, without baking volatile agent protocols into the shell binary.

The design follows a simple Unix rule: **`grep` is not built into `bash`.** A shell should build in only what an external program cannot do (or cannot do safely and losslessly), keep those primitives useful even if today's agent tools change completely, and let opinionated workflows live as replaceable `rcrs` modules and external tools on top.

---

## The Three-Ring Boundary

```text
┌──────────────────────────────────────────────────────────────────────┐
│ Ring 3: External Tools, Harnesses & Orchestrators ("the greps")      │
│   • Coding agents & ACP/JSON-RPC servers (codex app-server, agy acp, │
│     claude stream-json / claude-agent-acp, opencode acp, etc.)       │
│   • External TUI pickers (fzf by default, user-configurable)         │
│   • Editors (code, $VISUAL, $EDITOR)                                 │
│   • Background factories & Yes/No queues (yn, bd human, ACP hubs)    │
├──────────────────────────────────────────────────────────────────────┤
│ Ring 2: Default-Loaded `namespace ai` (Pure-rcrs bundled module)     │
│   • Loaded by default at interactive startup (skipped with --clean)  │
│   • Qualified `ai:*` commands (`import ai ...` for bare names)       │
│   • ai:ask, ai:browse, ai:jump, ai:decide, ai:inbox, ai:handback,    │
│     ai:preview-draft, ai:open, ai:dir, ai:git, ai:symbols            │
│   • Pluggable transports (headless --resume, ACP stdio, unix://)     │
├──────────────────────────────────────────────────────────────────────┤
│ Ring 1: Inside `rcrs` the Shell (Timeless, agent-agnostic primitives)│
│   • Structured values, |>, :read/:to, lossless byte paths            │
│   • Parse-only `rcrs --format`, `--analyze`, `--check`               │
│   • Bound commands + programmable prompt themes                      │
│   • Structured editor-draft protocol (`editor state|replace|meta`)   │
│   • Async editor FD & job-event watcher (`editor watch`, zle -F)     │
│   • Inspect through cursor (capture finite native |> prefix once)    │
│   • Generic MenuHost fallback picker when external TUI is absent     │
└──────────────────────────────────────────────────────────────────────┘
```

### Why this line is optimal

- **Ring 1 knows nothing about LLMs, providers, or Yes/No machines.** Every primitive in the Rust binary—`editor state`, revision-checked undoable `editor replace`, opaque `editor meta` carried across Alt-Q stash/restore, `editor watch` (single-threaded FD/job event watching), **Inspect through cursor**, and a generic fallback picker—remains just as valuable for pure human shell work as for AI workflows.
- **Ring 2 (`namespace ai`) gives zero-friction ergonomics without polluting `rcrs:` or bare commands.** Because `namespace ai` is bundled and loaded by default in interactive sessions (bypassed with `--clean`), `ai:ask`, `ai:browse`, `ai:jump`, and `ai:decide` work immediately, while `import ai ask browse jump` exposes bare names on demand. Core language builtins stay cleanly in `rcrs:` (`:get`, `:read`, `:filter`). `ai:browse` and `ai:jump` stay under `namespace ai`.
- **Ring 3 stays external and swappable.** `fzf` is preferred by default when available (configurable, with a built-in fallback when missing). Provider protocols (headless CLI flags, ACP JSON-RPC, `codex app-server` Unix sockets) live in Ring 2 adapters talking to Ring 3 servers. Background multi-agent Yes/No factories live completely outside `rcrs` and push structured events to the shell over normal FDs or JSON/`rcrs` streams.

### Two lifetimes, one channel primitive

Agent work splits naturally into **two distinct lifetimes** that should not be forced into the same process model:

| Work scope | Natural lifetime | Execution model |
| --- | --- | --- |
| **Prompt-scoped assistance** ("fix this `\|>` filter", "why did these 3 rows vanish?") | Tied to **this shell's draft and `cwd`** (short-lived, interactive, wants low latency). | Headless resumable subprocess per turn (`--resume ID`) by default; optionally a **lazily-spawned per-shell coprocess** (e.g., ACP `stdio` JSON-RPC) when low latency/streaming matters—never spawned eagerly on empty shells. |
| **Factory-scoped background work** (multi-agent refactors, Yes/No Machine queues) | Must **outlive any individual terminal window** and span multiple worktrees/agents. | **External daemon / server process** (e.g., `codex app-server daemon`, `agy`'s shared local server, or an external multi-agent ACP broker) communicating over a Unix domain socket or shared store; shells attach as lightweight clients. |

Because both a lazy per-shell coprocess pipe and a Unix domain socket to an external daemon are simply **readable file descriptors**, a single `zle -F`-style `editor watch` primitive in Ring 1 handles push notifications, streaming turns, and instant `ai: 3` badge updates for all three topologies without adding threads or an agent daemon to `rcrs`.

```rc
# Works out of the box via default-loaded `namespace ai`:
ai:ask codex 'Review staged changes' |> ai:browse |> ai:jump

# Or bring chosen commands into bare scope in rcrc or a session:
import ai ask browse jump
ask codex 'Review staged changes' |> browse |> jump
```

---

## Core Design Principles

- **Guard human attention first.** Never dump walls of prose or raw agent transcripts by default, and never dump raw silent JSON. Pair concise orientation (`comment` / `summary`) with crisp decision cards or inspectable items, with code drill-down (`ai:jump`) strictly on demand.
- **Optimize for the second visit.** Turn 1 is easy; the real test is what happens *after* trying a suggestion, inspecting observed rows, or rejecting half of a proposal. Never force the user to copy a path, re-run a producer, restate which rows they meant, or reconstruct a lost draft.
- **Explicit verdicts, not just silent drops.** In high-velocity agent workflows, recording **no** or **defer** (with an optional one-line reason) matters as much as **yes**. Capture verdicts as structured data so any external queue or agent session can act on them.
- **Read-only by default; execution and mutation are always explicit.** Previewing commands, browsing items, draining a decision queue, inspecting scripts, and calling responders default to strict read-only isolation. Accepting a `draft_edit` only updates the prompt buffer; pressing Enter remains the user's execution gesture. Approving a decision card yields or routes structured verdicts—never running arbitrary local shell mutations behind the user's back.
- **Prefer great external tools; ship a clean fallback.** Default to `fzf` (or a user-configured picker) when installed; fall back to `rcrs`'s built-in `MenuHost` picker when absent. Preserve lossless structured values and awkward filenames across both.

---

## Four Core User Stories

Every primitive in Ring 1 and command in Ring 2 exists to support these four concrete loops.

### Story 1: Guard attention with an agnostic Yes/No decision queue

- **Context:** Background coding agents (a "software factory" managed by an external orchestrator, `bd human`, or harnesses writing decision bundles to a shared directory) are working faster than you can read their full transcripts or diffs. Most of the time they only need simple binary judgments (*"Drop legacy v1 fallback?"*, *"Delete unused helper?"*, *"Retry flaky runner?"*).
- **Trigger:** While you work at the prompt, a passive [programmable prompt segment](programmable-themes.md) calls your configured queue counter (e.g., `ai:inbox --count`, delegating to your external tool or drop directory) and calmly shows `ai: 3` without interrupting typing.
- **Human gesture:** Press a bound key (suspending your draft like Alt-Q) to run `ai:inbox`, or pipe any external queue directly into `ai:decide`:

```rc
yn list --json | :read json - |> ai:decide |> :to json | yn resolve
```

- **Flow:** `ai:decide` steps through compact cards (using `fzf`/configured TUI when available, or the built-in fallback):

```text
Decision 1 of 3  [high risk]  agent: codex · task: rcrs-9ab · worktree: ~/src/rcrs

  Drop native fallback for legacy v1 preference blocks?

  Consequence (yes): Remove v1 fallback parser; v1 profiles require --migrate-profile.
  Consequence (no):  Keep v1 fallback parser and add a deprecation warning.
  Source:            src/config.rs:142-178

  [y] Yes   [n] No   [d] Defer   [c] Comment   [o] Open in editor   [?] Full detail   [q] Quit
```

- **Outcome / Turn 2:**
  - Press `y`/`n`/`d` to record structured verdicts immediately, `c` to attach a one-line condition, or `o` (`ai:jump`) only when something looks risky enough to inspect `src/config.rs:142` in VS Code.
  - Verdicts (`{id, verdict: "yes"|"no"|"defer", note?}`) route straight back to the external orchestrator's sink (or per-agent reply target in `$RCRS_AI_DIR`), and your suspended prompt returns intact with `ai: 0`. `rcrs` itself never owns background agent scheduling or queue locking.

### Story 2: Draft a shell command from an empty prompt

- **Context:** You want an idiomatic `rcrs` pipeline (*"save the names of failed jobs from `jobs.json` to a JSON file"*) without guessing syntax or letting an agent touch your files.
- **Trigger:** Empty prompt; press a bound key invoking the Ring 2 panel function.
- **Flow:** The panel reads `editor state`, calls a responder (`ai:ask --turn`), and receives a short `comment` (flagging the assumption that input records have `status` and `name` fields) plus a `draft_edit`—without reading `jobs.json` or running anything. `ai:preview-draft` lays out the proposal via [rcrs --format](source-formatter.md) and attaches [native linter](language-server.md#advisory-diagnostics) diagnostics beside their spans:

```text
Proposed command

:read json jobs.json |>
    :filter lam{ :get status $1 |> ':eq?' failed } |>
    :map lam{ :get name $1 } |>
    :to json > failed-names.json

[Insert into prompt]   [Ask for a change]   [Dismiss]
```

- **Outcome / Turn 2:**
  - Formatting is display-only; exact proposed bytes stay inspectable and are applied via `editor replace --if-revision REV SOURCE` in one undoable edit. Even a multiline proposal ending in a newline stays editable buffer text until you press Enter.
  - Asking *"show me the names on screen instead"* resumes the session ID stored in `editor meta`, updates the diff against `REV`, and still never evaluates substitutions, pipelines, or redirects. Control characters render visibly.

### Story 3: Build and debug a pipeline a stage at a time

- **Context:** You start grouping jobs by team:

```rc
:read json jobs.json |> :group-by lam{ :get team $1 }
```

- **Trigger:** You want to inspect stage 2 without losing your draft, then add a failure filter.
- **Flow:**
  1. With the cursor in stage 2, invoke **Inspect through cursor** (Ring 1). `rcrs` parses stage boundaries, runs the finite native prefix once in the live evaluator, captures the typed value, and keeps the line editable.
  2. Open the panel and ask *"How do I keep just the failures?"* Apply the `draft_edit` undoably and inspect again—it comes back empty.
  3. Move the cursor back to stage 1 (`:read json jobs.json`), inspect it (wrapped as an `explore` bundle with `provenance: {shown: 3, total: 412}`), pick three rows in `ai:browse`, and invoke **Ask about selection** on the *same* session: *"Why did these disappear?"*
- **Outcome / Turn 2:** Both you and the responder see the rows use `status: "error"` rather than `"failed"`. You fix the filter by hand or accept a second `draft_edit`—without re-running the producer implicitly or copy-pasting data.

### Story 4: Slice a multi-file review or workspace exploration, then act on a subset

- **Context:** Either you drive a review directly from `rcrs`:

```rc
ai:git status |>
    ai:filter lam{ :get group '' $1 |> ':eq?' modified } |>
    ai:ask codex 'Review these files for obsolete collection syntax'
```

  or a Companion coding harness writes a `review` bundle into `$RCRS_AI_DIR` and gives you `ai:open latest`.
- **Flow:** Read the 2–5 sentence orientation (`ai:summary`), slice by group/tag (`ai:filter` / `ai:browse`), jump to 1–2 hotspots (`ai:jump`), or rapid-triage findings with `ai:decide`.
- **Outcome / Turn 2:**
  - **In-shell:** Pipe the narrowed bundle or verdicts into `ai:ask --resume` (or **Ask about selection**) to continue the exact same thread with zero copy-paste.
  - **Companion mode:** `ai:handback --note 'Fix these two' --copy` emits the identical compact envelope (inline `<= 4096` bytes, path reference above 4 KiB).
  - The initial review runs read-only. Asking *"Fix these two"* explicitly escalates into the chosen harness's normal edit/permission flow scoped strictly to the selected/approved items.

---

## Ring 1: Timeless Shell Primitives (Normative Rust Surface)

Everything in this section belongs in `rcrs` itself because only the shell owns the live parser, line editor, and evaluator. None of these primitives reference LLMs, providers, or agent schemas.

### 1.1 Structured editor-draft protocol

Extends the `editor` builtin ([line-editing.md](line-editing.md), [keymaps.md](keymaps.md#run-a-bound-command)) so any bound `rcrs` command—whether an AI panel, a formatter, or a refactoring helper—can inspect and safely update a suspended draft:

- **`editor state`** — Yields a structured dictionary for the active or suspended draft:
  - `source` (string/bytes): exact current buffer contents.
  - `revision` (integer): monotonically increasing edit revision counter for this draft.
  - `cursor_byte` (integer): UTF-8 byte offset of the cursor.
  - `selection` (optional `{start_byte, end_byte}`): active mark/selection span, if any.
  - `stages` (vector of `{index, start_byte, end_byte, complete}`): pipeline stage spans computed by `rcrs`'s real parser so quoted pipes, strings, here-documents, and nested `lam{...}` bodies never split stages falsely.
  - `stage_index` (optional integer): stage containing `cursor_byte`.
  - `cwd` (string): current working directory.
- **`editor replace --if-revision REV SOURCE`** — Applies `SOURCE` to the suspended buffer as a **single undoable edit** if and only if the current draft revision equals `REV`. On mismatch (e.g., an interrupted or late async reply), fails with nonzero status and leaves the buffer untouched. Never triggers command submission, even when `SOURCE` ends with a newline.
- **`editor meta get|set|clear KEY [VALUE]`** — Opaque draft-scoped metadata map owned by the editor and **carried automatically across Alt-Q (`push-line`) stash and restore**. Unrelated commands typed while a draft is stashed get an empty metadata map; restoring the stashed draft restores its metadata verbatim. (Ring 2 scripts use this to store `{session, attached_bundle, last_observation}` without the Rust editor knowing what any of those keys mean.)

### 1.2 Inspect through cursor

**Inspect through cursor is explicit execution.**

- **Parser-backed prefix capture:** Using the same stage boundaries as `editor state`, evaluate the complete finite native `|>` prefix up to the cursor once in the live evaluator (preserving local variables, lambdas, and namespace bindings) while keeping the draft suspended and editable. Works even when a trailing stage after the cursor is incomplete.
- **Capture once, never rerun implicitly:** Record the resulting native `Value` together with capture provenance (`{source_revision, command_prefix, stage_index, cwd, captured_at}`) in an evaluator-accessible slot or bound variable. Downstream tools (or Ring 2 `ai:browse` / **Ask about selection**) consume that captured value directly and never re-run its producer implicitly.
- **Stale observation handling:** When the user edits the draft, prior observations retain their original `source_revision` so callers can show they came from an earlier run and let the user choose between running a newly edited downstream stage against the cached value vs. explicitly refreshing from source.
- **Initial scope boundary:** Restrict the initial implementation to finite native data pipelines and report that boundary clearly. Mixed byte streams, terminal-interactive programs, unbounded streams, and effectful stages require explicit execution and cancellation semantics in a later pass.

### 1.3 Async editor FD & job-event watcher (`editor watch`)

Inspired by Zsh's `zle -F`, this primitive lets any script or external daemon push asynchronous notifications into an interactive shell cleanly—without polling on every prompt render and without spawning background threads:

- **Single-threaded, `fork()`-safe event loop:** `rcrs`'s line editor already waits in a single-threaded `poll()` loop on terminal input and its self-pipe for signals/job notifications. `editor watch add FD CALLBACK` (and `editor watch remove FD` / `editor watch list`) registers an additional non-blocking readable FD (a pipe from a lazy coprocess, a connected Unix domain socket to an external daemon, or a notification FIFO) in that same `poll()` loop.
- **Strict `FD_CLOEXEC` isolation:** Registered watcher FDs are marked `FD_CLOEXEC` so forked foreground/background child commands never inherit the shell's private channels.
- **Safe prompt updates:** When an FD becomes readable (or a watched background job finishes via a job-completion hook), `rcrs` invokes `CALLBACK` strictly between keystrokes in the evaluator and triggers a prompt-theme redraw if requested—never corrupting the active draft buffer, cursor, or terminal output. On EOF/HUP, `rcrs` unregisters the FD cleanly and notifies the callback once so stale sockets or exited coprocesses never spin.

### 1.4 Generic fallback picker (`MenuHost`) & default module loading

- **External-first, built-in fallback:** `rcrs` already supports external interactive tools (such as `fzf`) and an internal `MenuHost`. Phase 3 exposes a generic, agent-agnostic `MenuHost` picker/card-stepper usable as a fallback when no external TUI tool is installed or configured—accepting any structured vector of records and optional single-key action callbacks (`y`/`n`/`d`/`c`/`o`), with zero agent-specific logic in Rust.
- **Default interactive module loading:** Interactive `rcrs` sessions load the bundled `namespace ai` scripts by default so `ai:*` commands are available immediately; `--clean` skips loading them just like other startup/callable imports.
- **Existing Ring 1 foundations reused directly:** `rcrs --format`, `rcrs --analyze`, `rcrs --check`, `|>` structured values, `bind` foreground suspension, and [programmable prompt themes](programmable-themes.md).

---

## Ring 2: Default-Loaded `namespace ai` & Shared Contracts

All agent-specific protocols, provider CLI adapters, and workflow helpers live in pure `rcrs` scripts under `namespace ai` (evolved from the `apkg` prototype on branch `2026-12-25-apkg-agent-collab-kit`). Every `ai:*` command operates on plain `rcrs` dictionaries so native operations (`:get`, `:filter`, `:map`, `:update`, `:to yaml`) compose directly.

### 2.1 `namespace ai` command surface

| Command | Role | Behavior |
| --- | --- | --- |
| `ai:ask [OPTIONS] PROMPT [BUNDLE]` | Producer or Stage | Sends a turn to the active harness profile (or one-shot override via `--profile`, `--provider` / positional provider, `--model`, `--transport`, `--protocol`, `--socket`). Supports `--resume`, `--session ID`, `--new-session`, `--ephemeral`, `--turn`, `--slug`, `--stdin`, `--inherit-config`, `--no-tools`, `-q`/`--quiet`. Prints prose to stderr; yields `Bundle` (or full `Turn` with `--turn`). |
| `ai:define NAME SPEC` | Configuration | Registers or updates a named harness profile dictionary (`provider`, `model`, `transport`, `protocol`, `policy`, `bin`/`cmd`/`socket`, `extra_args`) in `~/.config/rcrs/rc` or the live session. |
| `ai:use [PROFILE\|PROVIDER] [--save\|--reset]` | Live switcher | Switches the active harness profile or provider for the current shell immediately (`--save` persists to user config; `--reset` returns to saved/startup default). With no arguments, opens the interactive picker (`fzf`/fallback) over defined profiles and auto-detected installed CLIs. |
| `ai:model [MODEL]`, `ai:transport [MODE\|status\|restart\|close]`, `ai:protocol [PROTO]`, `ai:policy [MODE]` | Single-knob switchers & lifecycle | Rapidly flip model, transport lifetime (`headless` \| `stdio` \| `acp` \| `unix`), wire protocol (`acp` \| `codex-app-server` \| `claude-stream-json` \| registered custom), or isolation policy (`read-only` \| `inherit-config` \| `no-tools`) for the current shell; `ai:transport status\|restart\|close` inspects or resets active warm connections. |
| `ai:config`, `ai:status [--short]` | Introspection | `ai:config` yields the effective harness configuration with per-field provenance (flag, session override, profile, env, auto-detected default) for `\|>` inspection; `ai:status --short` prints a compact badge (e.g., `review (codex:gpt-5)`) for prompt themes. |
| `ai:browse [OPTIONS] [BUNDLE]` | Interactive Stage (`Bundle -> Bundle`) | Multi-select picker (`--single`, `--label FN`, `--group FN`, `--preview FN`, `--actions DICT`) with lossless index round-trip. Defaults to `fzf` (or configured `$RCRS_AI_PICKER` / callable), falling back to built-in `MenuHost` picker when absent. Cancel returns status `1`, yields nothing, leaves `ai:last` untouched, and short-circuits `\|>`. |
| `ai:decide [OPTIONS] [BUNDLE]` | Interactive Stage (`Bundle -> Verdicts`) | Single-keystroke Yes/No card stepper (`y` yes, `n` no, `d` defer, `c` comment, `o` `ai:jump`, `?` full detail, `q` quit) over any piped `Bundle` or external JSON stream. Defaults to configurable external TUI (`fzf`/custom), falling back to built-in `MenuHost` stepper when absent. |
| `ai:inbox [--all] [--deferred] [--count]` | Queue Adapter | Thin configurable bridge (`$RCRS_AI_INBOX_SOURCE` / `$RCRS_AI_INBOX_SINK`, defaulting to pending `decisions` bundles in `$RCRS_AI_DIR`) that feeds `ai:decide`, routes verdicts back per source, and exposes `--count` for prompt themes. |
| `ai:jump [--cwd DIR] [BUNDLE]` | Endpoint | Opens item `path:line` targets in `$RCRS_AI_EDITOR` -> `code` -> `$VISUAL` -> `$EDITOR` with safe argv boundaries (leading-dash protection, `path_b64` handling). |
| `ai:list [--all]`, `ai:load [latest\|SLUG\|PATH]`, `ai:save [SLUG]` | Store operations | List, load/validate (updating `ai:last`), and atomically save bundles in `$RCRS_AI_DIR`. |
| `ai:open [--jump] [latest\|SLUG\|PATH]` | Interactive convenience | Shorthand for `ai:load \|> ai:summary \|> ai:browse` (or `ai:decide` when `kind == "decisions"`). |
| `ai:summary`, `ai:merge`, `ai:each` | Pipeline helpers | Print prose summary to stderr (`Bundle -> Bundle`), combine multiple bundles with provenance/ID disambiguation, or run a callable per item in the current shell. |
| `ai:filter FN`, `ai:map FN`, `ai:sort-by FN` | Sugar Stages (`Bundle -> Bundle`) | Transparent wrappers over `:update items` preserving all bundle metadata. |
| `ai:handback [--note TEXT] [--inline\|--path] [--copy] [--no-save]` | Endpoint | Emits a `Verdicts` / `Handback` envelope (auto-inline `<= 4096` bytes; path reference above 4 KiB). |
| `ai:preview-draft [TURN\|SOURCE]` | Read-only review | Formats a `draft_edit` via `rcrs --format -`, attaches `rcrs --analyze -` diagnostics, renders control chars visibly, and diffs against `base_revision` without evaluating. |
| `ai:preview-actions`, `ai:inspect-script` | Read-only review | Inspect passive item `action` dicts or companion `.rc` scripts (`rcrs --check`) without executing them. |
| `ai:dir`, `ai:git`, `ai:symbols` | Local starter producers | Emit standard `files` / `explore` bundles from the filesystem, `git status -z` / `git log`, and `rcrs --analyze`. |
| `ai:panel` | Bound editor command | Reference bound function composing `editor state`, `editor meta`, `ai:ask --turn`, `ai:preview-draft`, `ai:browse`, and `editor replace --if-revision`. |

### 2.2 Harness configuration & fast in-session switching

Harness selection lives entirely in Ring 2 (`namespace ai`) so provider names, model strings, and custom servers never need to be hardcoded into Rust preferences ([live-configuration.md](live-configuration.md)). Configuration is designed for **zero-setup first run**, **declarative profiles in `~/.config/rcrs/rc`**, and **one-word switching inside a live shell**.

#### Declarative profiles in `~/.config/rcrs/rc`

Define named profiles as plain `rcrs` dictionaries—covering built-in adapters (`codex`, `agy`, `claude`), arbitrary ACP servers, Unix-socket daemons, or custom local executables (`ollama`, mock responders, `rcrs --analyze` explainers):

```rc
ai:define fast {{
    provider: agy,
    model: flash,
    transport: headless,
    policy: no-tools,
}}

# Native Codex app-server over lazy per-shell stdio coprocess
ai:define review {{
    provider: codex,
    model: 'gpt-5',
    transport: stdio,
    policy: read-only,
}}

# Native Claude Code persistent stream-json coprocess
ai:define claude-warm {{
    provider: claude,
    model: sonnet,
    transport: stdio,
    policy: read-only,
}}

# Standard ACP servers (agy acp, opencode acp, gemini --acp, claude-agent-acp)
ai:define local-acp {{
    provider: custom,
    transport: acp,
    cmd: {{opencode, acp}},
    policy: read-only,
}}

# External user-managed Unix-domain socket daemon (lifecycle stays outside rcrs)
ai:define factory {{
    provider: codex,
    transport: unix,
    socket: '/tmp/codex-app-server.sock',
    policy: read-only,
}}

# Default profile for new interactive shells
ai:use review
```

| Profile field | Type | Meaning |
| --- | --- | --- |
| `provider` | string | `codex`, `agy`, `claude`, or `custom`. |
| `model` | string (opt) | Model identifier passed verbatim to the provider CLI/protocol (omitted = provider's own default). |
| `transport` | string (opt) | Connection lifetime: `headless` (default, one-shot subprocess), `stdio` (lazy per-shell coprocess), `unix` (connect to an external Unix-domain socket daemon), or `acp` (backwards-compatible alias selecting `protocol: acp` over `unix` if `socket` is set else `stdio`). |
| `protocol` | string (opt) | Wire protocol over non-headless transports: `acp`, `codex-app-server`, `claude-stream-json`, `custom`, or any adapter registered via `ai:register-protocol`. Defaults from `provider`/`transport` (`codex` -> `codex-app-server`, `claude` -> `claude-stream-json`, `agy`/`custom`/`transport: acp` -> `acp`). |
| `policy` | string (opt) | `read-only` (default), `inherit-config`, or `no-tools`. |
| `bin` / `cmd` | string or vector (opt) | Explicit binary path or argv vector (e.g., for non-`PATH` `claude`, custom ACP server, or local CLI). |
| `socket` | string (opt) | Unix domain socket path when `transport` is `unix` (or `$RCRS_AI_SOCKET`). External daemon lifecycle stays strictly outside `rcrs`. |
| `extra_args` | vector (opt) | Additional verbatim CLI flags forwarded to the adapter. |

#### Fast switching during a shell session

```rc
ai:use fast                        # switch active profile for this shell only
ai:use claude                      # switch directly to a provider (built-in defaults)
ai:model opus                      # flip just the model for this shell
ai:transport stdio                 # flip just the transport for this shell
ai:protocol acp                    # flip just the wire protocol for this shell
ai:transport status                # inspect live warm connection state
ai:transport restart               # reset warm connection (lazy coprocess respawns on next turn)
ai:transport close --all           # close all warm connections in this shell
ai:policy no-tools                 # tighten or relax read-only policy for this shell
ai:use                             # pick interactively (fzf / fallback) across profiles & detected CLIs
ai:use --reset                     # return to saved / rcrc default (like `config follow`)
ai:use fast --save                 # persist selection for future shells
ai:config                          # inspect effective settings, provenance & connection state
ai:ask --profile fast 'One-liner for largest files'   # one-shot override, leaves session unchanged
```

- **Panel quick-switch:** Inside `ai:panel`, a dedicated key (e.g., `p` for profile/provider, `m` for model) lets you switch the active harness right before sending a turn without leaving the panel.
- **Prompt visibility:** `ai:status --short` exposes the active profile/provider/model (e.g., `fast` or `codex:gpt-5`) for optional display in [programmable prompt themes](programmable-themes.md).

#### Precedence, auto-detection, and safety rules

1. **Resolution precedence (highest to lowest):**
   1. Per-invocation flags on `ai:ask` (`--profile`, `--provider`, `--model`, `--transport`, `--protocol`, `--socket`, `--no-tools`, `--inherit-config`).
   2. Session-local overrides (`ai:use`, `ai:model`, `ai:transport`, `ai:protocol`, `ai:policy`) — scoped strictly to the current shell; never mutates other open terminals or `~/.config/rcrs/rc` unless `--save` is passed.
   3. Saved/startup configuration (`~/.config/rcrs/rc` `ai:define` + `ai:use`, or persisted default).
   4. Environment overrides (`$RCRS_AI_PROFILE`, `$RCRS_AI_PROVIDER`, `$RCRS_AI_MODEL`, `$RCRS_AI_TRANSPORT`, `$RCRS_AI_PROTOCOL`, `$RCRS_AI_SOCKET`, `$RCRS_AI_CODEX_BIN`, `$RCRS_AI_AGY_BIN`, `$RCRS_AI_CLAUDE_BIN`, `$RCRS_AI_CUSTOM_CMD`).
   5. Zero-config auto-detection: probes `PATH` (and known fallback paths) for installed harnesses (`codex`, `agy`, `claude`) using `headless` + strict `read-only`.
2. **Cross-provider session safety:** Stored `session` handles always record `{provider, id}`. Switching to a *different* provider via `ai:use` or `--provider` **never** forwards a stale session ID from the previous provider; instead, `ai:ask` / `ai:panel` preserves the old provider's handle in case you switch back and clearly indicates that the new provider will start a fresh thread seeded from the visible draft/selection. Changing `model` within the *same* provider preserves the session handle when the provider supports it and reports visibly if a restart is required.
3. **No secrets in `rcrs` config:** API keys, OAuth tokens, and credentials remain owned by each provider CLI or the user's environment—never written into `~/.config/rcrs/rc` or `$RCRS_AI_DIR`.

### 2.3 Picker & TUI configuration policy

`ai:browse` and `ai:decide` follow a predictable resolution chain so users get `fzf`'s speed and familiarity by default without a hard dependency:

1. **Explicit override:** `$RCRS_AI_PICKER` (or an `ai:picker` callable/config setting) — allows plugging in `fzf`, `gum`, `sk`, a custom TUI, or `builtin`.
2. **External default:** `fzf` on `PATH` when available (using lossless index round-trip and safe snapshot-based `--preview` with zero shell string interpolation).
3. **Built-in fallback:** `rcrs`'s generic `MenuHost` picker/stepper (Phase 3) when no external tool is available.

### 2.4 Shared `Bundle`, `Turn`, and `Verdicts` contracts

#### `Bundle` (v1 baseline + unified extensions)

Every `ai:*` producer and middle stage preserves `Bundle -> Bundle` closure; bare vectors of dicts auto-wrap into an `explore`/`generic` bundle (`cwd: $PWD`, 1-based string `id`s).

- **Top-level fields:** `schema_version` (`1`, req), `title` (req), `summary` (2–5 sentence orientation, req), `kind` (`decisions` | `review` | `explore` | `files` | `options` | `generic`, req), `items` (req), plus optional `cwd`, `created_at`, `source`, `script` (passive `.rc` path), `session` (`{provider, id}`), `provenance` (`{source_revision?, command_prefix?, stage_index?, shown?, total?, captured_at?}`), and `reply_to` (`{kind, session?, path?, task?}`).
- **Item fields:** `id` (req), `label` (req), plus optional `group`, `detail`, `path`, `path_b64` (base64 raw OS bytes for non-UTF-8 paths), `line` (`>= 1`), `end_line` (`>= 1`), `action` (passive dict, never auto-run), `tags`, `value` (typed row payload for `explore`), and `decision` (`{prompt, consequence_yes?, consequence_no?, risk?: "low"|"medium"|"high", task?, agent?, state?: "pending"|"resolved"|"deferred", reply_to?}`).

#### `Turn` envelope (responder request & response)

Separates a conversational exchange from a collection of items so a prose comment or `draft_edit` never needs dummy `items`, while still wrapping a full `Bundle` when findings or cards are returned:

- **Request (Shell -> Responder):** `{schema_version: 1, question, cwd, draft?, selection?, context?, session?, policy?}`.
- **Response (Responder -> Shell):** `{schema_version: 1, comment, draft_edit?: {base_revision, source, summary?}, bundle?, session?}`.
- Errors and cancellations return nonzero status + stderr diagnostic separately from a valid `Turn`, leaving the suspended draft, `ai:last`, and previous attachments untouched.

#### `Verdicts` / `Handback` envelope

Unified human feedback for both subset browsing (`ai:browse |> ai:handback`) and Yes/No triage (`ai:decide` / `ai:inbox`):

- `{schema_version: 1, note, source_bundle: {title, kind, cwd, source}, selected_items, decisions?: [{id, verdict: "yes"|"no"|"defer", note?, decided_at?}], session?, provenance?}`.
- `selected_items` stays populated (from browse selections or `verdict == "yes"` cards) for v1 compatibility; `decisions` carries explicit `yes`/`no`/`defer` + `note` signals.

#### Reconciling strict vs. extensible schemas & lossless data

- **Canonical schemas (`bundle.schema.json`, `turn.schema.json`):** `additionalProperties: true` for local pipelines, Companion skills, and storage.
- **Strict provider schemas (`bundle.strict.schema.json`, `turn.strict.schema.json`):** `additionalProperties: false`, all keys required with nullable optionals, and `explore` `value` encoded as canonical JSON strings (`value_json: string | null`) for CLIs with constrained decoding (such as `codex --output-schema`).
- **Boundary normalization:** `ai:ask` strips `null` optionals on ingest, decodes `value_json` back to native values, and validates before yielding/saving.
- **Non-UTF-8 paths:** Valid UTF-8 uses `path`; non-UTF-8 sets `path_b64` + lossy display `label`. Consumers (`ai:jump`, edit handoffs) decode `path_b64` or fail closed rather than silently mutating a lossy path.

#### Handoff store contract (`$RCRS_AI_DIR`)

- Resolution: `$RCRS_AI_DIR` if set and non-empty; else `/tmp/rcrs-ai-<uid>` (never `$TMPDIR` due to macOS sandbox divergence; never inside tracked Git worktrees; Phase 1 may read `$RCRS_APKG_DIR` during migration).
- Safety checks before read/write: strip trailing slashes; verify non-symlink, owned by current UID, not group/world-writable, mode `0700`. Fail closed on violation. Atomic writes via `.tmp` rename.

### 2.5 Transports, sessions, isolation, privacy, and escalation

- **Pluggable transport & protocol architecture:** `namespace ai` keeps **transport lifetime** (`headless`, `stdio`, `unix`) orthogonal to **wire protocol** (`acp`, `codex-app-server`, `claude-stream-json`, or any custom adapter registered with `ai:register-protocol`) so any harness works across lifetimes without special-casing Ring 1:
  1. **Headless turn-as-a-process (default):** Spawns `codex`, `agy`, `claude`, or `custom` per turn using native resume-by-ID (`--resume` / `--session ID`, `--new-session`, `--ephemeral`), runnable synchronously or as a background shell job (`&`). Zero daemon lifecycle; works across all current CLIs immediately. [Codex headless](https://developers.openai.com/codex/noninteractive/) · [Claude Code headless](https://code.claude.com/docs/en/headless) · [Antigravity headless](https://antigravity.google/docs/cli/headless/)
  2. **Lazy per-shell coprocess (`transport: stdio`):** Spawns one persistent child on first use—keyed by harness identity `(provider, protocol, mode, policy, model, command, extra_args)` so live profile switching never clobbers another profile's warm process—and registers its notification FD with Ring 1 `editor watch` (`FD_CLOEXEC`). Exits cleanly when the shell closes.
  3. **External daemon / multi-agent broker (`transport: unix`):** Connects as a lightweight client to a user-managed Unix domain socket (e.g., `codex app-server daemon`, `codex app-server --listen unix://...`, or an external multi-agent ACP broker) and watches its notification FD via Ring 1 `editor watch`. External daemon startup, supervision, and shutdown remain 100% outside `rcrs`; if the socket is unreachable, `ai:ask` reports the connection failure clearly rather than spawning a daemon.
  4. **Uniform Ring 2 protocol adapter contract:** Protocol adapters register via `ai:register-protocol NAME {{connect?, ensure_session?, send_turn, default_cmd?, close?, supports_no_tools?}}` and communicate over the demultiplexing Ring 2 bridge using `ai:transport-rpc`, `ai:transport-stream`, and `ai:transport-send`. During synchronous turns, the bridge correlates responses/events by request ID or stop predicate while routing unsolicited notifications (such as `session/request_permission` or inbox counts) to `editor watch` / `ai:inbox-badge` without deadlocks or FD leaks.
- **Session persistence & expiry:** `ai:ask` persists the returned `session` handle on yielded bundles/turns and `ai:last` (and `ai:panel` stores it in `editor meta`). Expired sessions report clearly and offer to restart from visible context.
- **Strict local read-only default:**
  - `codex`: `--sandbox read-only`, apps/plugins/hooks/web search/MCP disabled unless `--inherit-config`, `--skip-git-repo-check`, strict `--output-schema`.
  - `agy`: `--print --sandbox --mode plan --disable-slash-commands`, `--output-format json --json-schema`.
  - `claude`: `--bare --print --permission-mode plan --disallowedTools 'mcp__*,WebFetch,WebSearch'` (`--inherit-config` drops `--bare`/`--disallowedTools` while keeping `--permission-mode plan`).
  - `--no-tools`: Disables even local file reads and **fails closed** when a provider cannot enforce it natively.
  - `custom` / local `rcrs` responders: First-class responders (`$RCRS_AI_CUSTOM_CMD` or an in-process callable) for local `rcrs --analyze` explainers and deterministic fixture tests.
- **Output routing & privacy:** Prose goes to stderr (or panel UI); stdout/yielded values remain clean structured data. Before sending a turn from `ai:panel`, display exact outbound context (draft, cursor/stage, `cwd`, session state, attached bundles); honor private-history settings; never scrape unrelated scrollback or file contents without explicit selection; distinguish attaching *paths* (local worktree harnesses) from *contents* (remote/`--no-tools` responders).
- **Explicit escalation:** Moving from read-only review to editing files (*"Fix these two"*) escalates explicitly through the chosen harness's normal edit/permission flow scoped to the selected/approved items—never silently mutating disk inside a read-only turn. The [tutorial coach](../tutorial.md) remains independently ephemeral.

---

## Phased Convergence Plan

| Phase | Ring | Scope & Deliverables |
| --- | --- | --- |
| **Phase 1: Pure `rcrs` `namespace ai` (zero Rust changes)** | Ring 2 | Migrate `apkg` prototype into `namespace ai` (`ai:ask`, `ai:define`, `ai:use`, `ai:model`, `ai:transport`, `ai:policy`, `ai:config`, `ai:status`, `ai:browse`, `ai:jump`, `ai:decide`, `ai:inbox`, `ai:handback`, `ai:preview-draft`, `ai:dir`, `ai:git`, `ai:symbols`); add named profiles, zero-config auto-detection, live session switching, and cross-provider session guards; add `--resume`/`--session`/`--new-session`; add `Turn`, `decisions`, `Verdicts`, `explore` provenance, and `path_b64` schemas; ship configurable external-TUI-first (`fzf`) `ai:browse` and `ai:decide` with pluggable external queue source/sink hooks; verify offline in `check.py` + live trial. |
| **Phase 2: Timeless Rust shell primitives & default `ai` load** | Ring 1 | Implement agent-agnostic `editor state`, `editor replace --if-revision`, stash-preserving `editor meta`, and single-threaded `FD_CLOEXEC` `editor watch` (plus job-completion hook); implement parser-backed **Inspect through cursor** for finite native `\|>` prefixes; default-load bundled `namespace ai` in interactive sessions (opt-out with `--clean`); wire `ai:panel`, prompt-theme inbox badge, and an optional ACP / Unix-socket transport adapter on top of `editor watch`. |
| **Phase 3: Built-in `MenuHost` fallback picker** | Ring 1 | Add a clean, agent-agnostic `MenuHost` fallback picker and single-key card stepper used automatically by `ai:browse` and `ai:decide` when `fzf` (or a configured external TUI) is absent or disabled, while keeping external tools as the default when available. |

---

## Prior Art That Shapes This Design

- **Unix shell composition ("`grep` isn't built into `bash`"):** Keep the shell binary focused on timeless parsing, editing, and value-passing primitives while external harnesses, TUI tools (`fzf`), and background orchestrators evolve independently.
- **Zsh `zle -F`:** Demonstrates how a single-threaded line editor can watch arbitrary readable file descriptors (pipes, FIFOs, Unix sockets) in its event loop and refresh prompts cleanly without background threads or clobbering active edits. [Zsh Line Editor (`zle -F`)](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html)
- **Agent Client Protocol (ACP) & `codex app-server`:** Show the coding-agent ecosystem converging on JSON-RPC 2.0 over `stdio` pipes and Unix domain sockets with structured `session/update` and `session/request_permission` events—validating FD-based channels over PTY screen-scraping. [Agent Client Protocol](https://agentclientprotocol.com/)
- **Steve Yegge's Yes/No Machine:** When background agent fleets scale up, human attention is guarded by surfacing simple bounded approvals rather than raw transcripts. *Lesson adopted:* agnostic `ai:decide` / `ai:inbox` glue + passive prompt indicator that plug into any external queue over structured JSON/`rcrs`.
- **fish-ai:** Pipe-preview completion defaults off because completion can execute a producer twice. *Lesson adopted:* capture once via explicit **Inspect through cursor** and make reruns explicit. [fish-ai pipe previews](https://github.com/Realiserad/fish-ai#preview-pipes)
- **Ultimate Plumber:** Judge **Inspect through cursor** by how useful the human-only pipeline feedback loop is with no agent involved. [Ultimate Plumber](https://github.com/akavel/up)
- **Warp:** Visible, explicit attachments refined in `rcrs` to a single pipeline stage, `Bundle`, or narrowed row subset. [Warp terminal and agent modes](https://docs.warp.dev/agents/local-agents/interacting-with-agents/terminal-and-agent-modes/)
- **Microsoft AI Shell** + **PowershAI:** Keep returning to an editable prompt (`editor replace`) and task granularity (whole bundle vs. mapped per item) orthogonal. [AI Shell overview](https://learn.microsoft.com/en-us/powershell/utility-modules/aishell/overview) · [PowershAI pipeline examples](https://www.powershellgallery.com/packages/powershai/0.6.5/Content/en-US%5Cabout_Powershai.help.txt)
- **Nushell's `ai.nu`** + **Simon Willison's `llm`:** One responder boundary usable from both `|>` pipelines and resumable schema-enforced sessions. [ai.nu](https://github.com/orbsh/ai.nu) · [LLM usage](https://llm.datasette.io/en/stable/usage.html)

---

## Acceptance Experiments

Validate offline with fixture-backed responders and mock TUI/queue executables first, then confirm with live harnesses:

1. **Agnostic Yes/No queue & fallback picker (Story 1):** Pipe a mock external queue (`mock-yn list --json | :read json - |> ai:decide |> :to json | mock-yn resolve`) containing 4 cards across two agents/worktrees (including a high-risk card with `path:line` and an awkward filename). Approve 1 (`y`), reject 1 with a note (`c` + `n`), defer 1 (`d`), and jump to 1 (`o`) before approving (`y`). Verify exact `id`/`verdict`/`note` payloads reach `mock-yn resolve`, no local action executes on `y`, `fzf` is selected by default when present, `$RCRS_AI_PICKER` overrides it, and fallback triggers cleanly when `fzf` is absent.
2. **Non-executing draft proposal & revision guard (Story 2):** From an empty prompt, request a multiline command writing a marker file with a quoted pipe and nested substitution. Preview via `ai:preview-draft`, ask for a revision on the same `session` (from `editor meta`), apply via `editor replace --if-revision`, and undo. Verify the marker file never appears and neither the quoted pipe nor substitution ran. Confirm a stale reply for an older revision fails safely without modifying a newer buffer; insert again and deliberately press Enter to verify execution.
3. **Draft stash & Turn 2 stage inspection (Story 3):** Stash a multiline draft with `editor meta` via Alt-Q, run an unrelated command, restore, and confirm metadata survives isolated. Run **Inspect through cursor** on a finite native pipeline, select 3 `explore` rows in `ai:browse`, resume the thread, and confirm `provenance` (`shown`/`total`, `source_revision`, `stage_index`) and exact values cross without re-running the producer.
4. **Multi-file review, isolation & lossless boundaries (Story 4):** Pass 6 files (spaces, apostrophes, newlines, leading dash, plus non-UTF-8 `path_b64`), narrow findings in `ai:browse`, and confirm exact paths/`id`s/`cwd` survive `ai:ask --resume` and `ai:handback`. Confirm default read-only isolation leaves workspace files untouched, `--no-tools` fails closed when unenforceable, and `--clean` skips default-loading `namespace ai`.
5. **Async FD watcher isolation & non-clobbering redraw (`editor watch`):** While editing an unsubmitted multiline draft, register a mock notification pipe/Unix socket with `editor watch` and send a simulated pending-decision event from a background writer. Verify the prompt theme badge updates cleanly without altering the draft buffer, cursor position, or terminal layout, that EOF cleanly unregisters the watcher without spinning, and that a spawned child command does not inherit the watched FD (`FD_CLOEXEC`).
6. **Harness profiles, live switching & cross-provider session guard:** Define two mock profiles (`fast` and `review` on different providers) via `ai:define`, set `ai:use review`, run a turn capturing a `session` handle, then switch live with `ai:use fast` and `ai:model alt-model`. Verify `ai:config` reports exact provenance for every field, one-shot `ai:ask --profile review` does not mutate the session's active `fast` profile, `ai:use --reset` restores the startup default, and switching providers never leaks the first provider's session ID to the second provider.
