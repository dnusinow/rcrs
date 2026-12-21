# rcrs pre-release architectural review

**Review baseline:** `main`, commit `cd465a4de8003fde81bc82d7b960442ae6a4ed4a`, 2026-12-21.  
**Scope:** the Unix shell, native and classic language modes, daily interactive experience, script execution, source tooling, extensions, coach, and distributable artifacts.

## Executive summary

rcrs has a credible architecture for a distinctive Unix shell. Its byte-oriented rc lineage, separate structured-value channel, direct argv construction, and rc-programmable extensions give it a coherent identity. Its real implementation already covers the conventional shell runtime and substantial interactive functionality. Rust has enabled meaningful type and ownership boundaries while preserving low-level Unix control. There is no architectural case for restarting in another language or replacing the current shell runtime with a framework.

The current architecture has four concentrations of risk.

- **Implicit execution:** prompt and completion helpers cross a critical trust boundary. A repository may influence commands that run before the user submits a command. This matters even on a local workstation and when agents inspect downloaded or shared projects.
- **Interactive process control:** a normal interrupt can terminate the shell during evaluator-side work or allow the remaining commands in an interrupted function to run. This is a fundamental reliability issue for the daily-driver scope.
- **Public language contracts:** native rcrs intentionally changes rc's flat word-list model, adds first-class values, and provides both byte and value pipelines. The design direction is promising. Inconsistent runtime failure handling, conditional parsing, exported function behavior and collection-operation signatures need decisions while the cost of changing them is still low.
- **Accumulating interactive complexity:** the evaluator, editor, preferences and session grew together as features arrived. The code has useful existing seams, but some extension commands, state ownership and worker lifecycle policies are spread across several modules. A few targeted changes would make future work easier and safer.

The baseline passed all **342 Cargo tests**, the unchanged Rakitzis trip suite, the release build and the extracted archive smoke test on Apple Silicon. This is a good foundation for a first release. The review found specific issues outside those tests and additional evidence is needed for the advertised compatibility and platform matrix.

**Recommendation:** prepare a focused release-candidate revision. Address the P0 findings below, settle the high-impact language and security contracts, and publish a clearly scoped `0.1.0` once its documented release gates pass. Preserve the core architecture and defer broad reorganization until there are tests that protect behavior across the affected seams.

## Priorities and evidence

| Priority | Meaning |
| --- | --- |
| P0 | Resolve, verify, or explicitly exclude the affected release artifact or claim before publishing. |
| P1 | Decide before establishing the relevant public contract; fix ordinary-use defects during the release-candidate revision where practical. |
| P2 | Subsequent engineering and maintenance improvements. |
| P3 | Optional work contingent on a concrete future requirement. |

The detailed reviews distinguish observations, reproduced behavior, source-confirmed risks with external prerequisites, evidence gaps, and proposals. The P0 list combines defects and release evidence requirements; a missing verification result is not itself a demonstrated runtime defect. Priorities are recommendations from this review, not an approved implementation plan.

## P0 release gates

| Finding | Required outcome | Detailed evidence |
| --- | --- | --- |
| Ctrl-C during evaluator-side control flow or substitution can terminate the shell, and an interrupted function can continue executing. | Introduce a coherent interrupt/unwind outcome and verify it across loops, substitutions, functions, ordinary jobs and pipelines in PTYs. | [Feature review](05-feature-gaps.md#p0--interrupting-shell-code-must-return-to-the-prompt) |
| Automatic Git prompt evaluation invokes Git with repository execution capabilities. | Default inspection does not run repository-controlled commands; verify a benign marker regression across macOS and Linux. Keep dirty-state introspection behind appropriate trust. | [S7-01](07-security.md#s7-01-p0--default-prompt-runs-git-with-repository-execution-capabilities) |
| Default pytest completion discovers markers by invoking pytest in the project. | Use passive/static discovery by default or require trust for providers that load project code. Verify an interactive completion regression. | [S7-02](07-security.md#s7-02-p0--completion-can-execute-project-code-before-submission) |
| Native distributed completion data has missing bundled upstream notices. | Ship the adapted Zsh data's applicable notices, confirm per-file provenance and licensing, and verify inclusion in the actual packages. | [Dependency review](03-dependencies.md#p0--ship-completion-notices-and-confirm-per-file-provenance) |
| Public explainer artifact notice coverage has not been established. | Identify attribution for actual distributed site assets (including WASM and generated JS), supply missing notices, and verify output or defer affected artifact distribution. | [Dependency review](03-dependencies.md#p0--complete-distribution-notices-for-the-explainer-artifact) |
| Promised classic compatibility is not fully evidenced. | Run the existing pinned upstream checks across supported OS families with explicit fixture dispositions. The local trip suite passed; the plan9port executable reference comparison remains outstanding. | [RC-01](02-rc-language-design.md#rc-01--p0--validate-classic-compatibility-as-part-of-the-release), [V-2](08-release-validation.md) |
| The complete candidate platform matrix remains unverified in this review. | Complete the release workflow, record results and exercise installed shells on real terminals. Scope the initial support promise to evidenced platforms. | [V-1](08-release-validation.md) |

The Git case was reproduced with the exact subprocess invocation in a temporary fixture and traced to the default prompt in source. The end-to-end rcrs PTY regression remains outstanding. The pytest finding is supported by the bundled provider's source and upstream pytest behavior, and needs a live fixture test. The asset notice findings concern distribution coverage and provenance; the review does not determine the licensing status of every original or adapted asset.

## Architectural overview

```mermaid
flowchart TD
    OS[Unix process and terminal APIs] <-->|exec, wait, fds, tty| Runtime[Core evaluator and job control]
    Input[Script or interactive source] --> Syntax[Byte lexer, parser, AST]
    Syntax --> Runtime
    Runtime <-->|values| Data[Structured values and format adapters]
    SourceTools[CLI analysis, LSP, browser lab] --> Syntax
    Runtime <--> Session[Interactive session and host builtins]
    Session <--> Editor[Editor, renderer, history, menus]
    Session <--> Preferences[Live preferences and persisted config]
    Session --> Helpers[Prompt and completion workers, editor programs]
    Helpers <--> External[Git, user extensions, command integrations]
```

This selective diagram shows the principal architectural boundaries. The bidirectional session/editor relationship represents control and state exchange; the detailed [modularity review](01-modularity.md) maps module references and internal dependency direction.

### 1. Modularity and organization

The single native Cargo package with a reusable library and CLI composition root is a good fit. Existing module boundaries around `core`, `data`, `jobs`, `history`, `analysis` and terminal rendering deserve protection. The most concentrated code is the interactive preference system, evaluator, editor and session. Six of the largest Rust source files account for about 40% of the 40,749 physical Rust lines, including inline tests.

The important concern is change coupling. The preference editor infers control behavior from string IDs while the session separately owns the setting schema and effects. Changing a feature can require edits to registration, runtime dispatch, help, completion and context checks. Several helpers separately manage process launch, cancellation, descriptors and reaping. Module-level references also make analysis, completion and UI more interdependent than necessary.

**Recommendation:** retain the existing CLI/library shape (M1–M6). Give preference controls and applied changes explicit typed representations, centralize the lifecycle invariants shared by workers, and make host-command registration and extension availability easier to discover. Gradually isolate feature-specific state inside the session and editor. Define the supported extension schemas before stabilizing them. Extract a syntax-only package only if browser/embedded consumption warrants maintaining that extra package.

[Detailed modularity review](01-modularity.md)

### 2. Deviations from original rc

The original rc design made ordered word lists, quoting, status, functions and Unix composition unusually simple. rcrs deliberately builds on that foundation with nested values, dictionaries, lambdas, explicit projection and an in-process data pipe. Separate classic modes provide a useful compatibility path while allowing native language development. Preserve predictable argument boundaries, byte-oriented Unix interoperability, checked command substitution with explicit separators, and the native value channel.

The most important pre-release language decisions are about consistency.

| Subject | Finding and recommended decision |
| --- | --- |
| Lists, names and functions | Native lists can occupy a single argument, underscore-prefixed names interact with flattening, and functions share a namespace with other values. These are compatibility changes. Specify the forwarding, name and shadowing rules and teach native versus classic use explicitly (RC-02). |
| Conditional syntax and function export | Alternate conditional syntax behaves differently across source entry points, and some native functions lose executability when imported by another rcrs session. Fix parser/import behavior or narrow the documented export contract (RC-03, RC-04). |
| Data pipeline | Keep the simple incoming-value-as-final-argument rule. Normalize collection transforms such as `update`, `select-keys`, `rename-keys` and `conj` and document order-sensitive variadic operations. Avoid command-specific pipe behavior (RC-05). |
| Byte pipe boundary | Current typed producers require explicit `emit` before a Unix byte pipe; this differs from the earlier design direction of automatic native-text serialization at the byte boundary. Decide intentionally which behavior should apply and cover grouping, redirection, status and explicit alternative formats (RC-06). |
| Failure and status | Expected typed operation failures can terminate evaluation instead of being recoverable with `\|\|`, unlike ordinary command statuses and checked substitution. Settle the failure taxonomy and ensure shell control-flow composition works consistently (RC-07). |
| Value binding and scope | Define callable capture, dynamic lookup and how results are named or reused. The unresolved general result-assignment syntax can be deferred if the existing explicit behavior is clearly specified (RC-08). |

The project should have a normative language reference distinguishing native semantics from both classic dialects, with runnable cases for the major decisions. Classify observed deviations as intentional, defect, or deferred. This is especially valuable for new users and tools generating scripts.

[Detailed rc language review](02-rc-language-design.md)

### 3. Dependencies and excluded libraries

Eight direct native dependencies resolve to 29 external crates (eight direct, 21 indirect). Each direct dependency has a recognizable purpose: Unix FFI, grapheme segmentation/width, structured formats and arbitrary precision numbers. The compact native graph is useful. Its value derives from the chosen boundaries and modest distribution burden; adding a targeted library can still reduce maintenance risk.

Preserve specialized format readers and the dialect-aware hand-written parser. They embody semantic requirements that a generic parser/line editor cannot supply without additional adaptation. Keep the existing editor because its programmable menus, typed values and session behavior are integral to the product. Evaluate smaller typed Unix wrappers and terminal input primitives in bounded prototypes. Development-only property testing and fuzzing would offer disproportionate value around parsing, quoting, formats and descriptor behavior. The dependency graph needs a fresh advisory and license check, and the build/release and web graphs require separate review.

The larger dependency burden includes embedded completion and theme material, optional installed tools, editors and the explainer toolchain. These are different kinds of obligations. The native and explainer notice gaps are P0. Runtime integrations should remain optional with predictable fallbacks, and tooling versions should be identified when they affect behavior.

[Detailed dependency review](03-dependencies.md)

### 4. Rust as the implementation language

The case for retaining Rust is stronger after reviewing the actual code. Byte vectors and Unix `OsStr` preserve non-UTF-8 arguments. Exhaustive enums are a good foundation for the AST and structured value system. `OwnedFd`, RAII-style drop guards and explicit ownership suit descriptor cleanup and terminal restoration. The parser is also reused in CLI analysis and the WebAssembly lab. The project uses no mandatory language runtime scheduler or garbage collector, although the native callable registry does implement reachability collection over function IDs and captured environments.

| Alternative | Main tradeoff for this shell |
| --- | --- |
| C | Retains the direct rc process model and straightforward Unix calls, while requiring explicit memory and resource ownership for the current parser, data model, Unicode editor and complex runtime state. |
| C++ | RAII, variants and smart pointers can express much of the current design, with additional ownership conventions and native runtime linkage decisions. |
| Go | A viable language for shell implementations, with byte strings and a convenient runtime. The current arbitrary evaluator continuation after `fork` would need a different execution/snapshot strategy owing to the Go runtime's process constraints. |
| Rust | Direct native control and strong compile-time modeling. Raw syscalls, post-fork behavior, descriptor numbers, process-global state and semantic correctness still require careful review. |

The high-priority runtime invariant is that forked children continue arbitrary evaluator code. This relies on a process-wide single-threaded execution model; `Shell` being non-`Send` alone does not establish that condition for an embedding host. Preserve the current isolated CLI model. Document and enforce the assumptions at fork sites, explicitly audit descriptor ownership across launch and error paths, and treat multithreaded embedding as a separate architecture decision. If concurrency later becomes necessary, assess an exec-based evaluator worker with a real state protocol. Measure actual startup, pipelines, callback latency and retained memory before considering more changes to the execution model.

[Detailed language choice review](04-language-choice.md)

### 5. Shell capabilities and feature gaps

The existing runtime offers the basics needed for a standalone daily shell: script, stdin and `-c` execution, language control flow and functions, Unix pipelines, substitutions, redirections, background jobs and terminal job control. The editor, history, completion and configurable UI are already substantial. The biggest remaining gaps involve the semantics of existing features.

| Priority | Finding | Recommended outcome |
| --- | --- | --- |
| P0 | Ctrl-C terminates the interactive shell while evaluating a loop or capturing a command's output. A function can continue after interrupting an external child. | One interrupt/unwind boundary spanning evaluator and job control, with correct cleanup, prompt restoration and tested effects. |
| P1 | Native Plan9Port `umask` can fall through to an external utility and succeed without changing the shell's creation mask. | A real native builtin and actual file-permission tests, including child and subshell inheritance. |
| P1 | Directory changes leave an inherited exported `PWD` stale. | Choose a physical or logical directory policy and apply it consistently across every navigation route, with failed-change behavior covered. |
| P1 | `sigexit` can mask an intended nonzero exit or be skipped on evaluation errors. Some signal dispatch can be delayed. | Specify native cleanup, exit status and signal handling and test equivalent paths in classic mode separately. |
| P1 | Classic Plan9Port `-l` and `-s` behavior is incomplete and native account-login startup is undefined. | Establish tested invocation behavior and document the initial support boundary. |
| P2 | Long-lived background-job retention and environment-manager integration need follow-through. | Clear policies for reaping/retaining job status, common launch contexts and tool integrations, with tests supporting those policies. |

Keep the initial installation scope to explicit executable use, terminal profiles, nested shells and scripts. Traditional account-login shell and SSH invocation should be a separate tested support commitment. POSIX sh syntax, Bash/Zsh source compatibility, Plan 9 namespaces and every convenience command from other shells need no parity promise. Interoperation with existing executables and other shells is already part of the design.

[Detailed feature-gap review](05-feature-gaps.md)

### 6. Maintainability for developers and agents

The shell has extensive specs, an internals explainer, a shared parser for execution and source tooling, and substantial integration tests. These are assets for both humans and agents. In particular, keeping runnable examples and help metadata connected to the real runtime is more valuable than generating additional descriptive documents independently of the code.

Use the existing help catalog to make public usage, operation signatures, live preference IDs and mode availability discoverable and mechanically cross-checkable. The reviewer found generic conversion signatures and a setting lookup that does not expose canonical live IDs. A user or agent can currently infer incorrect behavior from partial help even when a command is implemented correctly. Keep the language server and script skill, and ensure their checks run against the intended binary, dialect and compatibility mode.

The most valuable engineering improvements are small, consistent change paths: document the existing module map and focused test commands in a contributor entry point, separate coherent portions of the large preference controllers, share PTY fixture lifecycle setup, and split large integration tests by behavior as they evolve. Use fast checks on main as well as candidate packaging checks, and exercise the VS Code, Emacs and agent helper interfaces when they change. Add generated/fuzz tests for non-executing parser, value, format and analysis boundaries, with minimized regressions checked into the normal suite.

The existing agent-writing experiments provide some evidence that examples and diagnostics help, but the guided tasks sometimes had near-exact examples and no human comprehension/time measurements were collected. It would be premature to claim that rcrs is inherently easier for either humans or agents than Bash. Separate evaluating contributor productivity on the Rust implementation from evaluating generated shell scripts, and use held-out realistic tasks if comparing those outcomes.

[Detailed maintainability review](06-maintainability.md)

### 7. Security, including AI-assisted shell use

Shell security is about authority granted by operating-system permissions and command execution. External exposure can be as ordinary as entering a shared working directory, inspecting a file or repository, or receiving process output. The user or agent operating a shell normally has substantial access to its host. Prompt rendering, completion and analysis have especially important trust boundaries because they occur before deliberate command submission.

The two P0 automatic-execution findings demonstrate that **inspection can be active** in an extensible shell. Time limits and subprocess isolation help responsiveness but do not establish a side-effect boundary. Define a common policy for built-in passive inspection, trusted user extension callbacks, and submitted commands, including executable resolution, environment inheritance and project hooks. Extend this policy across theme preview, completion, and any providers capable of contacting external services.

An agent-oriented shell launch also needs a documented clean invocation. `-p` currently skips the interactive profile but still imports encoded environment functions capable of running exit hooks; a relative XDG config base can also resolve against the current directory. Design and test a clean-execution option with an explicit environment and function-import policy that respects classic compatibility. Static analysis remains a valuable execution-free preflight, and the agent host must continue to control authorization and containment.

rcrs already has useful foundations for safer script construction: explicit argument boundaries, limited globbing of expanded values, byte-aware path handling, structured parsing and explicit code evaluation. Make the distinction between typed/untrusted data and shell source prominent in the language guide and agent skill. Quoting does not account for utility option parsing, dynamic command position, or authorization. Agent-generated commands still need independent inspection and the host's permission checks.

Further work concerns terminal diagnostics and raw programmable insertion, history privacy/file identity, descriptor inheritance and worker cleanup, bounded analysis and workspace reads, and what data the opt-in AI coach sends. Many protections already exist, including escaped completion labels, bounded protocol reads, history permissions, and opt-in coaching. The security review has concrete regression targets for the remaining paths (S7-03–S7-11).

[Detailed security review](07-security.md)

### 8. Platform support and publication

Keep the current native archive/Homebrew layout, included manual, optional menu and theme scripts, and documentation site. Its smoke test is a strong model for installed behavior. Use the complete platform and reference validation matrices for a candidate before tagging. Preserve PTY coverage for process groups, descriptor restoration, suspend/resume and foreground callbacks. Establish release evidence, support expectations and a source-build toolchain policy. Subsequent upgrades should be tested against a previous installed version, including saved config/history formats.

[Detailed release validation review](08-release-validation.md)

## Suggested revision sequence

This sequence merges overlapping recommendations from all eight reports. Each group can be revised and reviewed through separate changes, with regression tests at the ordinary entry points before proceeding. Language choices in the second group deserve explicit design review because they can affect existing users' scripts.

| Order | Work | Demonstrate completion |
| --- | --- | --- |
| 1. Interactive reliability and trust | Repair interrupt propagation. Fix default Git prompt and pytest marker inspection. Inventory every built-in implicit helper, establish the trust policy, and make regression fixtures for accidental execution and cancellation. | PTY tests for evaluator-side Ctrl-C, sourced functions and ordinary jobs survive and unwind correctly. Default inspection leaves benign markers absent in untrusted fixture projects. |
| 2. Language and execution contracts | Resolve native conditional syntax and export, data-last operation order, `\|` versus `\|>` serialization, status/error recovery, and function/value binding conventions. Make a deliberate choice about `umask`, `PWD`, native exit hooks, classic flag parity, and clean agent invocation. | Accepted native/classic contract, runnable examples, focused tests for words/argv, child env, scope, statuses and process state. Ensure documented help and LSP results are consistent. |
| 3. Unsafe and worker boundaries | Document the single-threaded evaluation-process assumption, audit FD ownership and CLOEXEC restoration, identify worker-specific cancellation/reaping responsibilities, and harden shell-owned rendering and insertion. | Focused Unix descriptor, callback lifecycle, terminal and process tests on both OS families; scope supported evaluator interfaces. |
| 4. Release readiness | Include completion and explainer notices, resolve any attribution uncertainty, run dependency audits, upstream comparisons, platform/archive tests and a real terminal trial. Prepare versioned support/stability and installation notes. | Reproducible candidate record, checked installed artifacts with digests and notices, documented fixture exceptions and supported platform evidence. |
| 5. Incremental maintainability | Use typed preference metadata/effects, consistent host registration and lifecycle ownership, better contributor navigation, focused verification and property/fuzz tests. Profile concrete bottlenecks before larger changes. | New features have localized change paths with synchronized runtime, help, completion and test behavior. |

The first four groups contain release gates and P1 decisions. Their precise implementation scope depends on the chosen `0.1.0` contract. The fifth can proceed incrementally after the foundational contracts and release-critical fixes. A large crate split, a new terminal framework, a language rewrite, additional dialects, database-backed history and a native async runtime are all low-value initial-release projects given current evidence.

## Validation summary and limits

- Current checkout: `cd465a4` on `main`. The review began with a clean worktree. The review records are documentation additions to that tree.
- Local Apple Silicon, Darwin 27.3.0; Rust 1.100.1; Cargo 1.100.1. The serial Cargo suite passed all 342 tests. The pinned Rakitzis trip suite passed on the built rcrs. Manual lint, native release build and the extracted archive smoke test passed.
- Reviewers performed independent source inspection, targeted isolated command/PTY observations, local dependency metadata inspection and primary-source research. They found behavior outside current acceptance assertions. The macOS PTY interruption defects, stale `PWD`, ineffective native `umask`, exit hook behavior and several native-language inconsistencies were reproduced. The exact Git worker command was reproduced separately from its rcrs source call chain.
- An executable comparison against pinned plan9port, the candidate CI platform matrix, live pytest marker discovery regression, full end-to-end Git prompt regression, current dependency advisory/license audit, live AI provider flags and external editor/terminal product integration remain unverified in this review. No proof of exhaustive security coverage or comparative performance is claimed.

## Independent review records

| Document | Focus |
| --- | --- |
| [01 – Modularity and organization](01-modularity.md) | Runtime, interactive subsystems, state ownership and module dependencies |
| [02 – rc compatibility and language design](02-rc-language-design.md) | Historical design, four mode combinations, semantic deviations and compatibility |
| [03 – Dependency strategy and provenance](03-dependencies.md) | Direct/transitive inventory, omitted libraries, runtime and build tools, attribution |
| [04 – Implementation language and runtime design](04-language-choice.md) | Rust, C, C++, Go, memory/process model, embedding and hybrids |
| [05 – Shell capability and first-release scope](05-feature-gaps.md) | Runtime defects, signal and job behavior, environment and login integration |
| [06 – Maintainability for developers and coding agents](06-maintainability.md) | Code navigation, contracts, contributor test paths, agent and editor tools |
| [07 – Shell security and agent integrations](07-security.md) | Threat model, passive inspection, environment/argv, persistence, helpers and AI |
| [08 – Platform support, validation, and release engineering](08-release-validation.md) | Candidate evidence, package/install/upgrade behavior and CI |

Each report is tied to the review revision and supplies concrete source locations, findings, tradeoffs and proposed validation. They are retained as decision inputs for the revision project.
