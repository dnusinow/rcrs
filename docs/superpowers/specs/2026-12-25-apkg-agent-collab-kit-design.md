# `apkg`: Agent Package Collaboration Kit for `rcrs`

## Intent and the Why

At the heart of `rcrs` is a practical question: does a new Unix command shell and
structured data language matter in the agentic era? Earlier experiments
(`experiments/rcrs-agent/`) showed that avoiding Bourne shell quoting footguns
modestly improves an agent's script authoring, but that is not where the real
leverage lives.

The real bottleneck in day-to-day collaboration with AI agents is human
comprehension and leverage:

- **Prose overload ("slop").** Models return long walls of text with scattered
  file paths, making it hard to see what actually matters or what is being
  proposed.
- **Comprehension behind code velocity.** High-velocity edits make it hard to
  internalize a codebase or perform design-level reviews, especially in an
  unfamiliar implementation language.
- **Paradigm inversion.** Most work now happens inside a coding harness (Codex,
  Antigravity, Claude Code) or VS Code plugin rather than at a shell prompt,
  while the shell itself is still used mainly for file management and
  exploration.

`apkg` ("agent package") tests whether `rcrs`—acting as a structured-data glue
language (`{{...}}`, `|>`, JSON/YAML/TOML, lambdas) paired with interactive
filtering and editor jumps—can serve as a better collaboration medium between
human and agent. Specifically, it lets the user pair a **concise prose
orientation** with an **inspectable, filterable structured data bundle** across
two workflows they want to compare empirically:

1. **Companion mode:** Keep working in Codex, Antigravity, or Claude Code as
   home base; the agent pairs a short prose summary in chat with an `apkg` data
   bundle (and optional live `.rc` exploration script) that the human opens,
   filters, jumps to in VS Code, and optionally hands back from `rcrs`.
2. **Outer control room mode:** Invoke Codex, Antigravity, or Claude Code
   directly from `rcrs` so the agent's prose summary prints immediately while
   the structured bundle lands in a shell variable or `|>` data pipeline.

Building this kit purely in native `rcrs` (zero Rust changes) also stress-tests
the redesigned native language on real interactive glue scripts, surfacing
ergonomics or library gaps before deciding whether to invest in native Rust
features later.

## Goals, Non-Goals, and Anti-Goals

### Goals

- Enable real daily trials of both **Companion mode** and **Outer control room
  mode** across Codex, Antigravity (`agy`), and Claude Code.
- Always pair a short, high-signal **prose description** with the **structured
  data bundle**—so the human gets narrative orientation without wading through
  exhaustive prose listings.
- Share one clean JSON bundle contract and one composable set of `rcrs` data-pipe
  primitives (`|>`) across agent handoffs, CLI invocations, and local
  non-agent exploration (file management, `git`, `rg`, `rcrs --analyze`).
- Preserve exact structured values and filenames (including spaces, apostrophes,
  leading dashes, and extra fields) across every interactive picker, editor
  jump, and handback boundary.
- Ship a portable companion agent skill (`apkg`) alongside `writing-rcrs` under
  `plugins/rcrs/skills/` and document setup for Codex, Claude Code, and
  Antigravity.
- Capture concrete trial observations—both workflow value (Companion vs. Control
  Room) and redesigned `rcrs` language rough edges.

### Non-Goals

- No changes to the Rust interpreter, `MenuHost`, line editor, or native builtins
  in this phase.
- No replacement for VS Code or `git` for reading full diffs; `apkg` jumps into
  the editor rather than building a diff viewer.
- No automatic execution of agent-proposed file operations, shell commands, or
  generated `.rc` exploration scripts.
- No background daemon, MCP server, or bidirectional VS Code extension push
  channel.
- No silent edits to the user's `rcrc` startup file, global harness settings, or
  target repository `.gitignore`.

### Anti-Goals

- **Silent JSON dumps:** Dropping raw data with no prose orientation fails the
  comprehension goal just as badly as a wall of prose slop.
- **Ceremonial friction:** If opening a bundle or handing a selection back takes
  several manual steps or fragile copy-pasting, the user will stay trapped in
  chat scrollback.
- **Stringly-typed flattening:** Passing records through `fzf` by flattening
  them into lines and re-parsing text breaks quoting, loses nested/extra fields,
  and undermines `rcrs`'s structured-value advantage.
- **Unsafe preview or action execution:** Interpolating untrusted bundle fields
  into shell strings for `fzf --preview` or auto-running proposed actions would
  violate `rcrs`'s trust model.

## Constraints

- **Language dialect:** Native Plan9Port `rcrs` using the redesigned structured
  value grammar (`{{...}}`, `|>`, `:NAME`, `lam{...}`, `*{...}`, `**{...}`,
  `namespace`, `import`).
- **Host environment:** Primary development host is macOS with `codex`, `agy`,
  and `fzf` (0.76.0) available on `PATH`. `claude` and `code` (VS Code CLI) may
  not be on default `PATH` and must support clean path fallbacks and environment
  overrides.
- **Sandbox compatibility:** Coding agents frequently run inside sandboxes
  (e.g., Codex `workspace-write`, Antigravity standard sandbox) that permit
  writes to the workspace and `/tmp` (while `$TMPDIR` may diverge across
  sandboxes) but restrict writes to `~/.local/state/`. Handoff files must live
  in a shared user-owned location without dirtying tracked Git repositories.
- **Read-only by default:** Browsing, previewing, jumping to an editor, and
  querying agents via `apkg ask` must default to read-only inspection.

## Approaches

Three approaches were considered before choosing Option 1:

1. **Pure-`rcrs` experiment kit + companion agent skill (Chosen).** Build the
   `apkg` namespace in pure `rcrs` using `fzf` for interactive selection/preview,
   editor jump helpers, JSON Schema–enforced CLI wrappers for Codex, Antigravity,
   and Claude Code, and a companion skill under `plugins/rcrs/skills/apkg/`.
   *Trade-offs:* Relies on external `fzf` rather than `rcrs`'s native menu UI,
   and Companion handoffs require running a short command in `rcrs`. *Why
   chosen:* Lets the user test both Companion and Outer Control Room workflows on
   real work immediately with zero Rust churn, while stress-testing the
   redesigned `rcrs` language on real glue code.
2. **Native Rust interactive pipeline builtin (`:browse` / `:pick`) on top of
   `MenuHost` + thin scripts.** Promote the recently extracted `MenuHost` into a
   first-class interactive pipeline stage accepting structured records over `|>`.
   *Trade-offs:* Dependency-free native UI, but requires substantial Rust work
   in `session`/`core` before validating whether either collaboration workflow
   actually sticks. Deferred as a natural follow-up if Option 1 proves the
   workflow.
3. **Full agent-workbench subsystem inside `rcrs`.** Built-in agent runner
   (extending `src/tutorial/coach.rs`), persistent session artifact store, and a
   live push bridge from coding harnesses or VS Code. *Trade-offs:* Lowest
   handoff friction, highest complexity and risk of over-building for an
   unproven workflow.

## Design

### 1. Shared `apkg` Bundle Contract (`examples/apkg/bundle.schema.json`)

Both Companion mode and Outer Control Room mode produce the exact same JSON
bundle shape so every `rcrs` viewer, filter, jump, and handback helper works
identically regardless of origin.

Top-level object fields:

| Field | Required | Type | Meaning |
| --- | --- | --- | --- |
| `schema_version` | yes | integer (`1`) | Contract version for forward compatibility. |
| `title` | yes | string | Short scannable heading for the bundle. |
| `summary` | yes | string | Concise prose orientation (typically 2–5 sentences) explaining what matters, key trade-offs, and where to look—never an exhaustive file listing. |
| `kind` | yes | string enum | One of `review`, `explore`, `files`, `options`, `generic`. |
| `items` | yes | array of objects | Ordered list of inspectable items. |
| `cwd` | no | string | Absolute workspace root used to resolve relative `path` entries. |
| `created_at` | no | string | ISO-8601 timestamp (optional; kit fills it when saving if omitted). |
| `source` | no | string | Producer tag (`codex`, `agy`, `claude`, `local`, etc.). |
| `script` | no | string | Optional path to a companion live `.rc` exploration script (passive reference only; never auto-executed). |

Each object in `items`:

| Field | Required | Type | Meaning |
| --- | --- | --- | --- |
| `id` | yes | string | Unique identifier within the bundle (used for lossless round-trip through `fzf`). |
| `label` | yes | string | Single-line scannable display title shown in the picker list. |
| `group` | no | string | Category, module, risk level, or proposed-action bucket. |
| `detail` | no | string | Longer explanation, rationale, or context displayed in the preview pane. |
| `path` | no | string | File or directory path (relative to bundle `cwd` or absolute). |
| `line` | no | integer (≥ 1) | 1-based start line for preview and editor jump. |
| `end_line` | no | integer (≥ 1) | 1-based end line for bounded preview excerpts. |
| `action` | no | object | Passive description of a proposed effect (e.g., `{"op":"move","from":"...","to":"..."}` or `{"op":"command","argv":[...]}`). Never executed automatically. |
| `tags` | no | array of strings | Short filterable labels. |

*Call (builder-compatible):* Allow arbitrary additional keys on item objects
(`additionalProperties: true` on items where supported by the target CLI's JSON
Schema subset, with a strict schema variant if a CLI requires
`additionalProperties: false` for structured output). When a user pipes an
ordinary `rcrs` vector of dicts (not wrapped in a bundle envelope) into
`apkg browse`, accept it directly by synthesizing ephemeral indices and deriving
display labels from `label`, `path`, `id`, or a caller-supplied field selector.

### 2. Handoff Store (Companion Mode Storage & Discovery)

*Call (settled by assistant):* Store handoff artifacts outside the git worktree
in a single user-owned path under `/tmp` rather than `$TMPDIR`, because on
macOS interactive `rcrs` terminals and sandboxed coding harnesses often have
different `$TMPDIR` (`/var/folders/...`) values whereas `/tmp` is shared across
both:

- Resolution order: `$RCRS_APKG_DIR` if set and non-empty; otherwise
  `/tmp/rcrs-apkg-<uid>` created with mode `0700` (and verified as owned by the
  current user before reading or writing).
- File naming: `<YYYYMMDD-HHMMSS>-<slug>.apkg.json` for bundles,
  `<YYYYMMDD-HHMMSS>-<slug>.rc` for optional companion exploration scripts, and
  `<YYYYMMDD-HHMMSS>-<slug>.handback.json` for selections returned to an agent.
- Workspace matching: `apkg open latest` and `apkg list` prefer bundles whose
  `cwd` matches the current working directory (or is an ancestor/descendant of
  it), falling back to `--all` to inspect bundles from any directory.

### 3. Pure-`rcrs` Kit (`examples/apkg/`)

Loaded on demand with `. ./examples/apkg/apkg.rc` (never auto-editing the user's
`rcrc`). Exposes a `namespace apkg` with a clean `apkg SUBCOMMAND ...` entry
point (plus direct `apkg:*` functions for concise `|>` pipelines).

#### Pipeline Closure (`Bundle -> Bundle`) and Session Shortcuts

Every `apkg` bundle is a plain `rcrs` dictionary (`{{schema_version: 1, title: ...,
summary: ..., kind: ..., cwd: ..., items: {{...}}}}`), so native `rcrs`
operations work on it directly—for example, `apkg ask codex 'Tell me about
this' |> :get summary` (or `|> get summary` after `import rcrs get`),
`|> :get items`, `|> :update items ...`, or `|> :to yaml`.

To keep arbitrary pipelines closed and lossless without hidden state, **every
`apkg` producer and middle stage returns a valid bundle dictionary**:

- `apkg browse` returns a **filtered copy of the incoming bundle**—preserving
  `title`, `summary`, `cwd`, `source`, `script`, and provenance, with `items`
  narrowed to the exact original selected item dicts.
- `apkg ask` works both as a **producer** (no incoming bundle) and as a
  **middle pipeline stage** (when piped an incoming bundle via `|>`, passing
  that bundle as input context so the agent can filter, triage, enrich, or
  verify it and return a new bundle).
- Bare vectors of dicts piped into any `apkg` stage are auto-wrapped into a
  minimal bundle (`kind: generic`, `cwd: $PWD`) so local `rcrs` pipelines plug
  in seamlessly.
- For quick interactive one-liners without piping (such as running `apkg open
  latest` and then `apkg handback --note '...'` on the next prompt), `namespace
  apkg` caches a single session-local default, `apkg:last` (updated by `apkg
  load`, `apkg ask`, `apkg browse`, and `apkg open`). Explicit `|>` or
  positional arguments always take precedence; in pipelines, no hidden state is
  needed at all.

#### Command Surface

| Command | Role | Behavior & Output |
| --- | --- | --- |
| `apkg list [--all]` | Standalone / yields vector | Lists saved bundles (matching current `cwd` by default) with timestamp, slug, `kind`, `title`, and item count. |
| `apkg load [latest\|SLUG\|PATH]` | Producer (`-> Bundle`) | Reads a `.apkg.json` (or `.rcrsdata`) file, checks required fields, updates `apkg:last`, and yields the bundle dict. |
| `apkg ask PROVIDER [OPTIONS] PROMPT [BUNDLE]` | Producer or Stage (`[Bundle] -> Bundle`) | Invokes `codex`, `agy`, or `claude` in strict local read-only mode with `bundle.schema.json`. When piped an incoming `BUNDLE` via `\|>`, includes it as structured input context for the prompt (enabling triage, enrichment, verification, or drill-down in mid-pipeline). Saves the returned bundle to the handoff store, updates `apkg:last`, prints `title` + `summary` prose to stderr (unless `-q`/`--quiet`), and yields the parsed bundle dict. Supports `--inherit-config`, `--stdin`, and `--no-tools` (fail closed). |
| `apkg summary [BUNDLE]` | Stage (`Bundle -> Bundle`) | Prints `title`, `kind`, `summary` prose, item count, and any attached `script` path to stderr; yields `BUNDLE` unchanged. |
| `apkg browse [OPTIONS] [BUNDLE]` | Interactive Stage (`Bundle -> Bundle`) | Launches `fzf` in multi-select mode (`--multi`, `--delimiter $tab`, `--with-nth 2..`, `--accept-nth 1`) over `BUNDLE`'s `items`. Maps accepted indices back to the **exact original `rcrs` item dicts**, updates `apkg:last`, and yields a **new bundle** with the narrowed `items` and all bundle metadata intact. Supports optional callable hooks (`--label FN`, `--group FN`, `--preview FN`, and `--actions {{key: lam{...}}}` executed live in the parent shell via an `fzf --expect` loop). Canceling (`Esc` / `Ctrl-C`) returns nonzero status (`1`), leaves `apkg:last` untouched, and yields no value so downstream `\|>` stages short-circuit safely. |
| `apkg save [SLUG] [BUNDLE]` | Stage (`Bundle -> Bundle`) | Writes `BUNDLE` to the handoff store (acting like `tee` mid-pipeline) and yields `BUNDLE` unchanged. |
| `apkg filter FN [BUNDLE]`, `apkg map FN [BUNDLE]`, `apkg sort-by FN [BUNDLE]` | Sugar Stages (`Bundle -> Bundle`) | Thin 2-line wrappers over `:update items` so item-level lambdas stay closed as bundles without nested `lam{ ... $1 }` boilerplate. Docs and skill references must show their exact desugared native `:update items` equivalents so users can see there is no magic—just pre-selecting the `items` key over native `rcrs` operations. |
| `apkg merge BUNDLE ...` | Combinator (`Bundle... -> Bundle`) | Combines items from multiple bundles (e.g., triangulating Codex + Antigravity + Claude Code) while preserving each item's provenance/source tag. |
| `apkg open [latest\|SLUG\|PATH]` | Interactive convenience (`-> Bundle`) | Runs `apkg load \|> apkg summary \|> apkg browse`; yields the filtered bundle (or opens directly in editor with `--jump`). |
| `apkg jump [--cwd DIR] [BUNDLE]` | Endpoint | Opens each item having a `path` in the resolved editor (jumping to `path:line` when supported), resolving relative paths against `--cwd`, then the bundle's `cwd`, then `$PWD`. Defaults to `apkg:last` when omitted. Skips items without `path` and warns if none are openable. |
| `apkg handback [--note TEXT] [--inline\|--path] [--copy] [--no-save] [BUNDLE]` | Endpoint | Packages `BUNDLE`'s items plus optional `note` and bundle metadata into a compact handback JSON document (`schema_version: 1`, `note`, `source_bundle`, `selected_items`). Defaults to `apkg:last` when omitted. Saves to the handoff store by default (`--no-save` skips disk write). *Call (settled by assistant):* For cross-sandbox reliability, emits (and copies when `--copy` is set) a compact inline JSON block when ≤ 4 KiB, and the saved `.handback.json` path reference when larger, with `--inline` and `--path` overrides. |
| `apkg each FN [BUNDLE]` | Programmable Endpoint | Runs a user-supplied `rcrs` callable (`lam{ ... }`) once per item in `BUNDLE` inside the current evaluator (e.g., executing filtered file moves or Unix commands with exact `rcrs` argument safety). |
| `apkg preview-actions [BUNDLE]` | Read-only Endpoint | Renders any passive `action` dicts on `BUNDLE`'s items (defaulting to `apkg:last`) in a clear dry-run summary without executing them. |
| `apkg inspect-script [BUNDLE]` | Read-only Endpoint | Prints an attached companion `.rc` script (defaulting to `apkg:last`) with line numbers and runs `rcrs --check` on it so the user can review before running it explicitly. |

#### Pipeline Composition Examples

```rc
# Pull out just the prose summary using native rcrs data ops
apkg ask -q codex 'Tell me about this' |> :get summary

# Local producer -> agent triages -> deterministic filter -> human picks -> VS Code
apkg-git status
  |> apkg ask codex 'group these changes by design risk and explain each'
  |> apkg filter lam{ :get group '' $1 |> ':eq?' 'high' }
  |> apkg browse
  |> apkg jump

# Equivalent filter without sugar (shown in docs to make the layer transparent):
#   |> :update items lam{ :filter lam{ :get group '' $1 |> ':eq?' 'high' } $1 }

# Companion handoff -> human narrows -> second agent verifies -> handback
apkg load latest
  |> apkg browse
  |> apkg ask claude 'verify just these items against the spec'
  |> apkg handback --copy

# Pure file management (no agent) -> human picks -> explicit rcrs lambda endpoint
apkg-dir ~/Downloads
  |> apkg filter lam{
      if (~ **{:get group '' $1} 'archive' 'dmg') :to-boolean true
      if not :to-boolean false
  }
  |> apkg browse
  |> apkg each lam{ mv -- **{:get path $1} ~/Archive/ }
```

#### Interactive Preview & Editor Safety Rules

- **Lossless ID round-trip:** Every row sent to `fzf` carries an internal 1-based
  index or item ID in field 1 (hidden via `--with-nth 2..`, returned via
  `--accept-nth 1`). `rcrs` looks up the returned IDs against the in-memory
  items vector, preserving all fields, nested values, and arbitrary filename
  bytes.
- **Safe `fzf --preview`:** Rather than interpolating untrusted item text into a
  shell preview command, `apkg browse` writes the current items snapshot to a
  private temp file and passes a dedicated `rcrs` preview helper script invoked
  with only the snapshot path and `{1}` (the numeric index). The helper reads
  the record by index and prints `group`, `tags`, `detail`, `action`, and—when
  `path` is present—a bounded excerpt around `line`/`end_line` (resolving
  relative paths against bundle `cwd`). When a caller supplies `--preview FN`,
  named functions run in the preview helper subprocess while lexical `lam{...}`
  closures are precomputed into the snapshot in the parent shell (for bounded
  item counts) so closures work without crossing `exec`.
- **In-picker quick jump & custom `--actions`:** Bind `ctrl-o` by default inside
  `fzf` to open the highlighted item in the editor without closing the picker.
  Additional `--actions {{key: lam{...}}}` bindings run via an `fzf --expect`
  loop in the parent `rcrs` shell so custom lambdas have full access to lexical
  variables, shell state, and nested `apkg` pipelines before returning to the
  picker.
- **Editor resolution (our call):** `$RCRS_APKG_EDITOR` -> `code` on `PATH` ->
  `/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code` on macOS
  (invoked as `code -g -- <path>:<line>` or `code -g <path>:<line>`, verifying
  exact `code` flag handling for leading-dash paths) -> `$VISUAL` -> `$EDITOR`.
  Paths are always passed as separate argv elements.

#### Outer Control Room Provider Adapters (`apkg ask`)

By default, every provider runs in **strict local read-only mode**—disabling
MCP servers, hooks, plugins, and web search where the CLI supports it (matching
`src/tutorial/coach.rs`'s conservative posture) while still permitting local
read-only workspace/file inspection, and enforcing `bundle.schema.json` using
the CLI's native structured-output flag. Passing `--inherit-config` opts back
into the user's normal harness config (MCP/plugins/web) while keeping local
filesystem writes blocked. Passing `--no-tools` disables even local file tools
and **fails closed** with a clear diagnostic on any provider that cannot enforce
tool-disabling natively:

- **`codex`:** Default strict mode uses `codex exec --sandbox read-only
  --ephemeral --skip-git-repo-check --ignore-user-config --ignore-rules
  --disable apps --disable plugins --disable hooks --disable multi_agent_v2
  --web-search disabled -c 'approval_policy="never"' -c 'mcp_servers={}'
  --output-schema <schema> -o <outfile> --color never -` (including
  `--skip-git-repo-check` so file management works outside Git repos). With
  `--no-tools`, adds `--disable shell_tool` (and verifies any remaining read
  tools are disabled on the installed CLI; fails closed if not enforceable).
  With `--inherit-config`, drops the config/MCP/plugin/hook/web-search
  restrictions while retaining `--sandbox read-only`.
- **`agy`:** Default strict mode uses `agy --print --sandbox --mode plan
  --disable-slash-commands --output-format json --json-schema <schema>` plus
  `--settings` overrides disabling MCP/hooks where supported by the installed
  `agy` CLI (extracting the schema-validated JSON payload from `agy`'s output
  envelope). With `--no-tools`, fails closed unless the installed `agy` CLI
  provides a verified native flag to disable all tools.
- **`claude`:** Default strict mode uses `claude --bare --print
  --permission-mode plan --disallowedTools 'mcp__*,WebFetch,WebSearch'
  --no-session-persistence --output-format json --json-schema <schema>` (with
  `$RCRS_APKG_CLAUDE_BIN` override when `claude` is outside `PATH`). With
  `--no-tools`, adds `--tools ''`. With `--inherit-config`, drops `--bare` and
  `--disallowedTools` while keeping `--permission-mode plan`.
- **Custom adapter escape hatch (our call):** `$RCRS_APKG_CUSTOM_CMD` (or
  `apkg ask custom ...`) invoking an executable that reads the prompt on stdin
  and writes a bundle JSON document on stdout, mirroring `src/tutorial/coach.rs`.
  Fails closed on `--no-tools` unless explicitly opted in, since the kit cannot
  enforce tool restrictions on an arbitrary external binary.

#### Local Starter Producers (`examples/apkg/producers.rc`)

To verify that `apkg` is immediately useful for everyday file management and
exploration even with no agent involved, include three small local producers
that emit standard `apkg` bundles or item vectors:

- `apkg-dir` — scans a directory (depth-bounded) into structured file records
  (`path`, `group` by type/extension, size/mtime in `detail`).
- `apkg-git` — turns `git status --porcelain=v1 -z` or recent `git log` commits
  into inspectable records ready for `|> apkg browse |> apkg jump`.
- `apkg-symbols` — pipes `rcrs --analyze FILE` JSON into `apkg` records for
  jumping directly to diagnostics or symbol spans in `rcrs` scripts.

### 4. Companion Agent Skill (`plugins/rcrs/skills/apkg/SKILL.md`)

Added inside the existing `plugins/rcrs/` plugin alongside `writing-rcrs`:

- **Discovery across all three harnesses:**
  - **Codex & Claude Code:** Automatically shipped through the existing
    `rcrs@rcrs-local` plugin under `plugins/rcrs/skills/apkg/SKILL.md`. Update
    `plugins/rcrs/README.md` with refresh/usage instructions.
  - **Antigravity:** Document `agy plugin install ./plugins/rcrs` (and optional
    workspace `.agents/plugins.json`) in `plugins/rcrs/README.md` so Antigravity
    loads `writing-rcrs` and `apkg` directly from the same plugin source.
- **Skill guidance for agents:**
  1. **When to use:** Design reviews, codebase orientation/tours, multi-file
     investigation findings, directory/file triage and reorg plans, or explicit
     user requests for an `apkg` bundle.
  2. **Prose + bundle together:** Always write a short, clear prose orientation
     in chat (focusing on architecture, trade-offs, and decisions—not listing
     every path), AND write a schema-valid `.apkg.json` bundle to the handoff
     directory.
  3. **Optional live `.rc` exploration script:** When the question is better
     answered by live exploration (e.g., querying `git` or slicing files
     interactively), also write a small read-only `.rc` script following
     `writing-rcrs` conventions, verify it with `rcrs --check`, and reference it
     in the bundle's `script` field without asking the user to auto-run it blind.
  4. **One-line handoff:** End the reply with the copyable command
     `apkg open <slug>` (or `apkg open latest`).
  5. **Consuming handbacks:** When the user replies with a `.handback.json`
     path or pasted handback JSON, treat `selected_items` and `note` as the
     scoped focus and avoid re-summarizing unselected items.
  6. **Passive actions only:** For file management or refactoring plans, encode
     proposed changes in item `action` fields and let the human filter/preview
     in `rcrs` before anything mutates disk.

### 5. Trial Protocol & Friction Log (`experiments/apkg-trial/README.md`)

Because the goal of Option 1 is empirical learning before committing to Rust
changes, include a lightweight trial guide with three repeatable real-world
scenarios and an observation log:

1. **Companion design review:** Ask Codex, Antigravity, or Claude Code (with the
   `apkg` skill) to review a recent `rcrs` architecture change -> read prose
   orientation -> `apkg open latest` -> jump to 1–2 files in VS Code ->
   `apkg handback --note '...'` on the remaining questions.
2. **Outer Control Room exploration:** From `rcrs`, run
   `b={apkg ask codex '...'}` or `b={apkg ask agy '...'}` -> read immediate
   `summary` -> `apkg browse $b |> apkg jump`.
3. **File management & directory triage:** Combine `apkg-dir` (no agent) and an
   agent-proposed passive `action` bundle on a messy scratch directory ->
   filter in `apkg browse |> apkg preview-actions`.

Record two separate columns in the friction log:

- **Collaboration signal:** Did Companion mode or Outer Control Room mode
  actually reduce prose fatigue and help build a mental model, or did it feel
  like extra ceremony?
- **`rcrs` language & library friction:** Concrete pain points hit while writing
  and using `examples/apkg/` (missing stdlib operations, ergonomics of `|>` /
  `lam{...}` / JSON / `fzf` bridging, or places where a native `MenuHost`
  `:browse` builtin would clearly outperform `fzf`).

## What Is Left to the Builder

- Internal file layout and helper decomposition under `examples/apkg/` and
  `plugins/rcrs/skills/apkg/references/`.
- Exact `fzf` formatting, preview width/line-context window size, and ANSI
  styling (preserving the lossless ID round-trip and no-shell-interpolation
  rules).
- Verifying the exact live CLI JSON output envelopes for `codex exec
  --output-schema`, `agy --print --output-format json --json-schema`, and
  `claude --print --output-format json --json-schema` (including whether a
  strict `additionalProperties: false` schema copy is required for any provider)
  and documenting verified CLI versions.
- Designing automated offline verification tests using stand-in executables
  (mock `fzf`, mock editor recorder, mock agent CLI) covering filenames with
  spaces, apostrophes, leading dashes, empty/canceled selections, malformed
  JSON, missing `path` fields, and passive-action safety.
