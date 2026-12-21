# 01. Modularity and organization

Reviewed `main` at `cd465a4de8003fde81bc82d7b960442ae6a4ed4a`. This review treats the command-line shell, its interactive extension interfaces, and its source tooling as the product. Priorities are P0 release blocker, P1 address before committing to a stable public contract where practical, P2 follow-up, and P3 optional. The findings concern architecture and the cost of future changes. Runtime defects require separate verification.

## Assessment

The project has a recognizable core and reasonably distinct subsystems. The strongest boundaries are around evaluation, structured data, history, job control, terminal rendering, and source analysis. The binary is already the place where these come together. The largest architectural pressure is the growth of the interactive session and its preference system, where several independent features now share the same mutation and event lifecycle. Source tools also carry more presentation-layer dependencies than their work requires.

I found no P0 architectural blocker in this static review. I would keep the single native Cargo package for the first release. Make a few contracts explicit, particularly the programmable menu and callback interfaces, and reduce avoidable coupling incrementally. A multi-crate reorganization would add release and compatibility work with limited immediate benefit unless the project commits to an independently consumable parser or Rust library.

## Present structure

The root manifest defines one package, version `0.1.0`, with publishing disabled (`Cargo.toml:1–16`). The library exports nine modules and the binary adds config, help, LSP, session and tutorial modules (`src/lib.rs:1–9`, `src/main.rs:1–8`). The browser lab is a separate Cargo package (`explainer/lab/Cargo.toml:1–11`).

```mermaid
flowchart TB
    CLI[main / CLI] --> Session[session / configuration / help]
    CLI --> Core[core: syntax and evaluation]
    CLI --> LSP[LSP and analysis mode]
    Session --> Core
    Session --> Editor[editor]
    Session --> Completion[completion]
    Session --> Themes[themes]
    Session --> History[history]
    LSP --> Analysis[analysis]
    Analysis --> Core
    Analysis --> Completion
    Analysis --> Help[help catalog]
    Completion --> Core
    Completion <--> Editor
    Editor <--> Themes
    Editor <--> Help
    Core --> Data[data and format adapters]
    Core --> Jobs[jobs]
```

Arrows represent selected direct source dependencies. The bidirectional pairs are module references inside one library crate and are legal Rust. They identify boundaries that would complicate extracting components or reasoning about change impact.

At the reviewed revision, `src/` contains 40,749 physical lines of Rust, including comments, blank lines and inline tests. Six files account for 16,360 lines (40.1% of this total).

| File | Lines | Principal responsibilities |
| --- | ---: | --- |
| `src/session/preferences.rs` | 3,889 | Settings schema, precedence, transactions, live application, CLI and tests |
| `src/editor/preferences.rs` | 3,064 | Preference widgets, edit state, browser event handling, layout and tests |
| `src/core/eval.rs` | 2,792 | Runtime state, expansion, AST evaluation, process execution, builtins |
| `src/editor/mod.rs` | 2,723 | Public editing interfaces, draft, history recall, actions, event loop |
| `src/session.rs` | 2,012 | Composition, host commands, input loop, prompt and editor adapters |
| `src/core/syntax.rs` | 1,880 | Tokenization, AST, parsing, recovery, profile and editor syntax queries, tests |

These are size indicators. The preference modules include approximately 1,200 and 500 lines of inline tests respectively (`src/session/preferences.rs:2679`, `src/editor/preferences.rs:2560`). The growth of a file is less important than whether a feature can change within a well-defined owner.

## Findings

### M1 — P1. Define the supported extension and Rust API boundaries

The CLI has a useful dependency inversion. `Shell` exposes word and typed builtin handlers, while the binary installs the actual functionality (`src/core/eval.rs:471–493`, `src/core/eval/structured.rs:303`, `src/session.rs:114–164`). The language core does not import the session or terminal editor as part of its normal execution. The same extension mechanism also supports a shell that executes bundled completion scripts (`src/completion/catalog.rs:150–199`). This is a sound foundation for an extensible shell.

The host contract is spread across several registrations and dispatch mechanisms. `main::new_shell` registers batch help, `Session::new` registers separate typed and reentrant word dispatchers, and host inventory is derived from help catalog commands (`src/main.rs:370–391`, `src/session.rs:114–249`, `src/help.rs:14–18`, `src/help_catalog.rs:652–669`). For example, `menu define` has a typed dispatch path while other menu commands are handled in the word dispatch path. Interactive capability checks are partly local to each command. The runtime checks the builtin hook and uses its integer result to update status (`src/core/eval.rs:2177–2190`). This setup lets features ship quickly, but expanding the command surface requires synchronized knowledge of dispatch, argument shapes, availability, `whatis`, completion and documentation.

The Rust-facing library surface is also broad. Top-level `pub mod` exports expose the editor, completion, themes, jobs and help catalog along with `Shell` and analysis, and integration tests consume many of these APIs. The manifest's `publish = false` is evidence that crates.io distribution is not presently configured. It does not document a stability policy for those public names.

**Proposal.** Before promising stable extension contracts, document which shell commands, typed values, callback schemas, return statuses and compatibility-mode behaviors are guaranteed. Distinguish the CLI and shell-language contracts from internal Rust APIs. Preserve existing public Rust imports used by integration tests while moving implementation-only types behind narrower visibility as needed. Prefer small domain-specific host-command registration functions for menu, theme, config and help, with a consistent way to declare callable names, context and argument support. Where practical, derive the host inventory from those registrations and cross-check it against the existing catalog rather than creating another complete metadata database.

A general plugin framework would be a major design change. The current closure-based handler is simple, permits reentrant callbacks intentionally, and works for built-in script hosts too. Keep it as the execution mechanism until a concrete additional host requires a broader abstraction.

### M2 — P1. Make preference effects and ownership explicit across the editor and session

The preference subsystem has a particularly important boundary. `Setting` and `Kind` describe the settings and their valid forms, and `State` records startup, saved, local, last and applied values (`src/session/preferences.rs:23–51`, `:1312–1404`). It already captures the real compatibility requirement of legacy runtime commands and a declarative saved profile coexisting. `Preferences::refresh` observes direct changes and re-resolves references even when the profile file has no new revision (`:1949–1992`). The persistence implementation is placed in `src/config.rs`, and the preference browser emits edit operations instead of evaluating arbitrary shell source (`src/editor/preferences.rs:1–48`). These are worth preserving.

There are two structural costs. First, `PreferenceRow` carries values and labels, but the editor infers the kind of control from preference IDs and value shapes. `Pending::new` special-cases binding and abbreviation prefixes, prompt/external-command IDs, and environment entries, including `environment.ifs` (`src/editor/preferences.rs:425–483`). The session has its own schema and dynamic ID resolution (`src/session/preferences.rs:23–51`, `:398–436`). Adding a new value kind or changing an entry's semantics can therefore require a coordinated change to two modules and the UI copy.

Second, the preference state owns references to key and menu registries, while the application path also takes mutable `Shell`, `ThemeManager`, completion `Registry`, and menus or bindings (`src/session/preferences.rs:1361–1396`, `:1432–1449`, `:1825–1861`). `EditSession::refresh_preferences` snapshots completion settings, route/binding generations, provider variable, keymap and environment generation both before and after refresh to decide whether editing overlays should reset (`src/session.rs:1066–1102`). In the preference browser, edits call the session's reconfiguration routine even after an error and forced reload (`src/session/preferences_browser.rs:58–95`). That adapter is sensible, but multiple feature lifecycles are entangled with a Boolean change result. New setting categories need knowledge of these consumers as well as the preference schema.

**Proposal.** Send a typed description of the preferred edit control through `PreferenceRow` (or a smaller descriptor paired with the row), including optional choice/preview capabilities. Preserve stable preference IDs and stored native values. Give a successfully resolved or refreshed preference operation a structured effect result carrying the relevant changed domains, for example theme, bindings, completion sources, environment, history policy and terminal integration. The session should decide which pending work to cancel and which views to redraw from those effects. Existing `State` precedence and persistence transaction logic should remain authoritative in the session. Continue to use the existing menu, theme and binding registries as actual state owners.

Some settings, especially key bindings and PATH-dependent external editors, require coordinated validation. Preserve the existing path-first resolution and binding batch planning (`src/session/preferences.rs:1833–1865`). A central store that duplicated every registry value could create stale state and introduce bugs in direct legacy commands. Start by introducing the typed editor-facing descriptor and change result in place, then extract registry adapters only as shared code becomes apparent. This is particularly valuable before new settings or alternate UIs begin relying on the existing control-inference rules.

### M3 — P2. Tighten dependency direction for syntax consumers and presentation primitives

Several libraries have dependencies in both directions:

- Completion owns token-based source context and completion providers but yields the editor's `Choice`, `Completion` and `CategorizedCompletion` types (`src/completion.rs:17–21`, `:553–582`, `src/editor/mod.rs:220–245`). The editor depends in return on completion context for syntax-aware editing (`src/editor/mod.rs:408–423`, `:709`). Source analysis imports completion's `Context` and `Position` even when no candidate generation is required (`src/analysis.rs:4–6`, `:156–208`). The completion catalog depends on a live `Shell` to run bundled programs (`src/completion/catalog.rs:150–199`).
- Theme programs produce `editor::PromptNode`, while `editor::prompt` imports `Style`, `ColorCapability` and `StyledRun` from themes (`src/themes/program.rs:1–14`, `src/editor/prompt.rs:1–22`). The session's prompt-program adapter already composes these two outputs cleanly (`src/session/prompt_program.rs:17–55`).
- The help catalog imports `Shell` for convenience and takes editor actions directly from the editor inventory. The editor help and preference browsers depend on the catalog's generic text ranking function (`src/help_catalog.rs:3–4`, `:38–44`, `:725–772`, `src/editor/help_browser.rs:5`, `src/editor/preferences.rs:8`).

**Proposal.** Give cursor context, shell quoting and replacement-range queries a syntax-oriented owner shared by editor, completion and analysis. Keep candidate generation and external providers in completion, and move the small request/result types to a domain-facing module that avoids requiring the editor. Re-export existing types/functions through their current module paths during migration. Likewise, let one presentation-primitives module own the semantic prompt nodes, styles and styled runs, leaving prompt program evaluation to themes and layout drawing to editor. Move generic ranking to a shared text utility only if the help/editor mutual reference becomes a real extraction obstacle. The editor action inventory is a useful single source and should not be replicated for help.

This cleanup concerns dependency direction within one compiling library. Extract a module only when it gives callers a smaller meaningful interface. The practical benefits are a clearer model for LSP and analysis, alternate completion frontends and an easier eventual syntax-only build. The current separation of candidates from acceptance is worth keeping. `State::apply_completion` already gives the editor ownership of the draft mutation (`src/editor/mod.rs:763–778`).

### M4 — P2. Give the session and editor loop smaller responsibilities while retaining their current lifecycle

`Session` is the long-lived owner of menus, themes, completion state, preferences, key configuration and previous duration, using `Rc<RefCell<...>>` where the host callback closures also need access (`src/session.rs:46–56`, `:77–116`). `EditSession` is scoped to one editor interaction and holds shell and history borrows, prompt context, git state, captures, picker and menu callback state, prompt evaluation and viewport (`:846–866`). This division is grounded in the actual lifecycle. The editor's independent state includes the draft, cursor, editing mode and undo/history operations, and the editor is entered through `Hooks` (`src/editor/mod.rs:256–444`, `:458–469`, `:939–969`). Tests can provide hook implementations without a running shell.

The editor hook interface now spans many capability groups, from both foreground and asynchronous menu functions to prompts, preferences, validation, key bindings, history, help, pickers and styling. A host can inherit defaults for optional methods, but the editor's large `read_with_menu` function coordinates a wide set of responsibilities beginning at `src/editor/mod.rs:1049`, including the preference picker reuse path. The session's `EditSession` hook implementation has similarly wide reach. For example, completion requests construct a live environment, combine static draft definitions with runtime functions and preference candidates, then choose synchronous or worker execution (`src/session.rs:1544–1619`). Preference reconfiguration resets prompt evaluation, caches and git workers (`:936–964`). These are legitimate application-level policies and will accumulate as more interactive features arrive.

**Proposal.** Keep `Session` the composition root. Encapsulate prompt capture state and menu callback state with their own lifecycle methods inside the session first. Move completion request assembly, start/poll/cancel, and preference change handling into locally testable components with explicit inputs. In the editor, continue the existing `ActionEffect` approach (`src/editor/mod.rs:2223–2240`) by extracting coherent transitions for menu and overlay state, history/search state and input dispatch. Prefer moving related methods and state together before reorganizing public hooks into capability groups. An aggregate hook facade can retain existing behavior for test hosts and downstream callers.

One interactive event loop has advantages for terminal ownership, ordering, and a fork-based shell. Avoid introducing an actor system or an async runtime just to subdivide the code. Keep the editor's `Input`/`Terminal`, renderer, bindings, menu and picker modules, and extract behavior where a lifecycle can have a single owner. Use scripted key sequences and PTY tests to verify behavior during each move.

### M5 — P2. Centralize process lifecycle invariants; keep execution policies specific to their domains

Process primitives are already factored into `core/process.rs` (fork, descriptors, wait, exit). `jobs.rs` owns process groups, foreground terminal transfer and termios restoration (`src/core/process.rs:12–87`, `src/jobs.rs:172–254`). The evaluator uses these primitives and owns language-specific expansion, evaluation and child status (`src/core/eval.rs:853`, `:1376`, `:1730`, `:2192`). Structured data evaluation and directory operations already have child modules. This is the right level for most process semantics.

Other subsystems implement their own worker lifecycle. Completion forks a single-threaded child, returns bounded JSON over a socket, and performs cooperative cancellation with a reap grace period (`src/session/completion_worker.rs:1–16`, `:31–72`, `:98–130`). Prompt/menu capture uses process groups, pipes, deadlines and a distinct typed wire protocol (`src/session/capture.rs:31–40`, `:91–143`, `:185–220`). Completion subprocesses, Git and tutorial processes have their own subprocess-group cancellation (`src/completion/provider.rs:291`, `src/themes/git.rs:126`, `src/tutorial/process.rs:21`). These components have different I/O needs and different teardown paths. Any new provider or callback needs to understand terminal ownership, cancellation and when to restore shell state.

**Proposal.** Document and make reusable the process-level invariants that genuinely recur, such as who owns the pid and group, which component reaps, descriptor lifetime, whether the child is allowed access to the tty, and how cancellation is signaled. The worker types should retain separate policies for serialization, frame limits, timeouts, foreground execution and process-group ownership. Consider extracting narrow shared internal helpers after mapping the overlapping code and behavior in tests. A large process-manager abstraction would obscure the distinction between shell jobs and ephemeral editor workers. Keep `Shell` as the owner of evaluator and job semantics and preserve the intentional single-threaded architecture.

Rearranging this code poses outsized regression risk. Defer the mechanical move until normal pipelines, subshells, command substitutions, foreground utility/picker callbacks and cancellation have been validated under PTY and failure scenarios on supported platforms. The architectural observation alone establishes no leaked-process or job-control defect.

### M6 — P2. Treat the syntax-only interface as a first-class extraction seam when needed

The parser is reused by evaluator, analysis and the browser lab. The browser lab directly includes `src/core/syntax.rs` using a path attribute and defines its own `Value`, `Dialect`, `Error`, and `display_text` adapters. Its `native_dictionary_prefix` is a stub (`explainer/lab/src/lib.rs:6–67`). Production `core::Error` includes an optional `process::Outcome` (`src/core/mod.rs:19–26`). The parser also special-cases `config preferences` and tests the standalone profile declaration against the parsed AST (`src/core/syntax.rs:550–607`), and config then reads the native dictionary and applies its own profile interpretation (`src/config.rs:56–79`). This explains the amount of adaptation the lab needs. An ordinary browser or editor parser consumer needs access to syntax and diagnostics with few host assumptions.

**Proposal.** Keep syntax, tokenization, byte spans, dialect configuration and recovery in a syntax boundary with its own syntax diagnostic type, converted to `core::Error` at the evaluator boundary. Place the profile interpretation behind a dedicated helper within that boundary that can reuse the actual lexer/parser. Preserve the single parser and any public language tooling result shapes. If browser/embedded usage becomes a supported independent product, create a shared syntax crate or a small host-independent syntax package then, with the wasm consumer compiling the same code and real supporting types rather than providing manually mirrored substitutes.

Compiling the full native runtime for wasm would additionally require adapting process execution and terminal handling. The current lab has a deliberate scope, and native shell/process semantics remain tied to Unix. A parser crate adds build and distribution costs, and the value type used by the native AST needs a careful dependency choice. Leave the lab path adapter in place until the syntax-only contract warrants that work (P3 for the separate crate itself).

## Preserve these existing separations

- `data` owns the value model and the JSON/TOML/YAML adapters (`src/data/mod.rs:5–17`, `:96–133`). Language semantics such as structured pipelines stay in `core/eval/structured.rs`. Host features which exchange structured values can share that model without coupling each format adapter to the evaluator.
- `analysis::analyze` builds diagnostics and a flow index from the parser, without evaluating source, and emits a versioned serialization (`src/analysis.rs:92–135`). LSP separately owns transport and workspace/source resolution (`src/lsp.rs:1–8`, `src/lsp/transport.rs:7`, `src/lsp/workspace.rs:16–23`). Keep source queries read-only and share them with CLI/editor tools.
- The completion catalog's bundled `.rc` programs and restricted host bridge are a practical use of the language itself (`src/completion/catalog.rs:15–39`, `:150–199`). The boundary between candidate supply and editor selection is more useful than moving the whole completion implementation into the shell interpreter.
- Menus and prompt themes already have declarative definitions and validation modules (`src/editor/menu/config.rs`, `src/themes/schema.rs`, `src/themes/program.rs`). Keep candidate identity, selection/acceptance and terminal foreground handoff defined at the editor/session seam as frontend options grow.
- Existing low-level modules should continue to house terminal input, rendering, process primitives, history persistence and the data-format adapters. Avoid merely shifting lines between large files when the underlying ownership remains unchanged.

## Practical sequencing

1. **Before committing to stable interfaces (P1).** Specify supported CLI and extension contracts and check host commands against availability and help inventory. Establish the preference control description and effect result. Preserve compatibility paths and existing saved profiles.
2. **Near-term follow-up (P2).** Refactor session command registration and the prompt/menu/completion lifecycle in small changes. Each should pass the existing interactive, preference, completion and menu integration tests before moving to the next. Keep the hook facade and current candidate/acceptance behavior.
3. **Further follow-up (P2).** Move syntax context and presentation primitives into clear one-owner modules. Use source-analysis, editor and theme checks to protect existing callers. Extract common process lifecycle primitives after validating the existing independent execution paths.
4. **Optional (P3).** Split a syntax crate or other library components only when independent consumption is a concrete release goal. Evaluate code size, build complexity, public type migration and tests against that goal.

## Verification and limits

This is a source-level review of the selected baseline. I inspected module declarations, import direction, runtime entry points, configuration, state structures, worker implementations, public types and the location of tests. Size metrics come from `wc -l` over `src/**/*.rs` and include inline tests. The dependency diagram is selective and manually derived from source imports and fully qualified references. I did not build or run Cargo tests, launch a native shell, run browser lab tests, or verify Linux/macOS behavior for this document. Proposals should be validated against existing behavior before implementation.
