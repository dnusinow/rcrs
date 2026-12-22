# 07 — Shell security and agent integrations

Baseline `cd465a4de8003fde81bc82d7b960442ae6a4ed4a`. Static source review with isolated benign macOS reproductions. Linux and live provider integrations were not tested.

## Assessment

| ID | Priority | Finding | Evidence |
| --- | --- | --- | --- |
| S7-01 | P0 | Default Git prompt can execute repository-configured commands | Reproduced exact child invocation and default prompt in PTY |
| S7-02 | P0 | Pytest marker completion can execute project Python code | Source and pytest documented behavior |
| S7-03 | P1 | Helper execution lacks a unified trust and environment policy | Concrete execution paths |
| S7-04 | P1 | Clean startup contract leaves environment function execution enabled and permits relative config paths | Environment hook reproduced, path issue static |
| S7-05 | P1 | Agent-facing code/data boundary needs an explicit stable contract | Existing runtime and docs |
| S7-06 | P1 | Coach and extension authority and disclosure need explicit presentation | Source and existing mitigations |
| S7-07 | P1 | Terminal diagnostics and editor insertion are inconsistently protected | Concrete unsanitized code paths |
| S7-08 | P2 | History and profile storage identity and privacy controls | Static review |
| S7-09 | P2 | Descriptor restoration, worker cancellation, resource budgets | Static review |
| S7-10 | P2 | LSP/editor workspace containment | Static review |
| S7-11 | P3 | Publish a vulnerability reporting and release security policy | Release process |

### Threat model

An ordinary user intentionally executing a command, sourcing a trusted rc file or installing an extension grants execution under their OS account. The shell is a general-purpose interpreter. Forked shell workers isolate shell state and help maintain responsiveness.

Downloaded or shared working trees, files, filenames, repository metadata, structured documents, completion results, process output and model responses can contain adversarial content. Opening a directory, viewing a prompt, requesting completion, analyzing a file and reading a coach answer should have defined side-effect and disclosure boundaries. A coding agent may assemble commands based on this content. The agent host owns authorization and OS containment, including for constructed rcrs commands.

Parent environment, configuration and selected executables convey authority. This is normally appropriate on a personal workstation, but editors, agents and environment managers can assemble these inputs dynamically. Establish what a clean invocation trusts. A process with arbitrary execution under the same UID can already alter the user's files. Setuid/setgid shell operation is outside the reviewed deployment model.

## S7-01 (P0) — Default prompt runs Git with repository execution capabilities

**Verified child-command and default-prompt behavior.** Native terminal sessions select Workbench (`src/session.rs:72-75`), which contains a Git segment (`src/themes/mod.rs:369-391`). Entering the editor or refreshing the directory starts Git without prompting (`src/session.rs:877-888,913-928`). Its exact child command in the current directory is (`src/themes/git.rs:44-63`):

```text
git --no-optional-locks -c core.fsmonitor=false status --porcelain=v2 --branch --untracked-files=no --ignore-submodules=dirty
```

Disabling fsmonitor and optional locks helps, but Git can also run clean filters during worktree status checks. A malicious same-owner `.git/config` in an unpacked repository can define a filter used by a tracked file, so an implicit prompt operation can execute repository-selected code. Git ownership checks do not cover an archive extracted by the current user. A normal clone does not copy the source repository's local Git configuration, which limits this scenario.

**Reproduction.** With isolated HOME, minimal PATH and system Git config disabled, I committed a fixture file and a `.gitattributes` entry assigning it a filter. I configured the repository's clean filter to write a harmless marker inside the temporary directory, then changed the tracked content to a different string of the same byte length and changed its mtime. Apple Git 2.54.0 produced the expected modified-file record and created the marker with the exact worker arguments above. A different-length change in the initial run did not execute the filter because the stat check sufficed. The same-length case belongs in regression tests. I then built the same kind of fixture independently and launched the existing local debug rcrs executable in an isolated PTY, with the same minimal environment, fresh configuration/state paths, history persistence disabled, and arguments `--dialect=plan9port --structured-data -p`. The marker appeared within 650 ms, before any shell command was submitted. No live user configuration or credentials were involved.

**Fix.** Make default prompt inspection independent of repository-controlled execution. Use a bounded passive branch/ref reader with a safe fallback for unsupported Git layouts, or require explicit repository trust for dirty-state execution. An OS-confined worker that prohibits repository execution would also be viable if verified on both platforms. Preserve the difference between an unknown dirty state and a clean tree. Apply the policy to built-in Git introspection and theme previews. Explicit user-authorized Git commands can retain normal functionality.

**Validation.** In a genuine terminal test, open the marker fixture, navigate by directory picker and preview themes. The default must leave the marker absent. Test same-owner archives, Git files/worktrees, symlinks, environment-selected Git config and multiple supported Git versions.

[Git security guidance](https://git-scm.com/docs/git/2.42.2.html#_security) · [Git filter drivers](https://git-scm.com/docs/gitattributes#_filter)

## S7-02 (P0) — Completion can execute project code before submission

**Source-confirmed exposure, external behavior documented.** Bundled completions are enabled without configuration (`README.md:312-320`). Pytest completion after `-m` or `--markers` calls `pytest --markers` (`src/completion/catalog/pytest.rc:31-38,40-63`). Dynamic catalog execution uses `comp-run` (`src/completion/catalog.rs:92-122,265-283`) and runs subprocesses inside the working directory with inherited process environment (`src/completion/provider.rs:307-320`). Pytest marker discovery includes dynamically registered project markers and can load project `conftest.py` modules. Importing them and initializing plugins can execute project code merely from requesting completion. Pytest was unavailable on this host for a dynamic reproduction.

**Fix.** Default to static marker declarations from supported configuration formats. Gate discovery that loads project code behind explicit trust for the project. Apply this policy to every bundled dynamic probe (S7-03). A short subprocess deadline cannot prevent immediate side effects.

**Validation.** In a temporary test repository, use an instrumented `conftest.py` with a benign local marker on import. Request completion for `pytest -m ` in a real editor session. Default completion must leave the marker absent. A trusted discovery mode should list an ordinary plugin-registered marker.

[Pytest marker discovery and plugin registration](https://docs.pytest.org/en/stable/example/markers.html)

## S7-03 (P1) — Unify implicit helper authority, environment and executable resolution

- Executable completion providers receive the full unsent source buffer and parsed context. The Bash/Zsh bridges pass source in argv and intentionally source registered scripts, with some startup suppression (`src/completion/provider.rs:87-162`). Catalog subprocesses receive inherited process environment with altered PATH and optional variable overrides (`src/completion/catalog.rs:265-276,409-413`).
- Dynamic completions include potentially authenticated or network-capable queries, such as GitHub listing, Docker context queries and Terraform state/output (`src/completion/catalog/gh.rc:10-35`, `docker.rc:12-37`, `terraform.rc:9-42` in the same directory). Terraform receives JSON output values, although only keys are returned to the completion UI. This is capability exposure and requires a deliberate policy. There is no evidence here of an unauthorized remote action by these providers.
- Prompt Git uses process PATH (`src/themes/git.rs:47`), Starship resolves through the shell path and gives the subprocess almost all single-word shell variables (`src/session/starship.rs:15-41`), and the external editor resolves through the shell path (`src/session/buffer_editor.rs:64-70`). Native command execution reconstructs environment from shell variables and exports eligible functions (`src/core/eval.rs:1911-1961`). The differing inheritance rules are not presented as a unified policy.
- Prompt, picker and menu functions are evaluated in a forked shell, still able to execute programs and access files or network (`src/session/capture.rs:113-149`). Callback pinning is a useful integrity measure (`src/session.rs:1128-1155`). It provides no isolation from external side effects.

**Fix.** Establish a single execution policy for default inspection helpers, user-trusted extension callbacks and explicitly submitted commands. Identify which helpers may read host settings, execute project hooks, inherit credentials, contact services and access the terminal. Resolve default helper executable identity from trusted installation paths or explicit settings, including treatment of relative/empty PATH elements. Use explicit child environments and static fallbacks where appropriate. Make full-buffer access clear in custom provider registration. Retain extensible user scripting under a documented trust contract.

**Validation.** Use recorder executables and synthetic credentials to inspect exact argv, CWD and environment. Test untrusted relative PATH entries, shadowed utilities, project-specific config, empty PATH, environment-manager changes and user-registered providers. Exercise network-capable completion against dummy endpoints and verify passive defaults perform no unnecessary network requests.

[Rust Command resolution and inheritance](https://doc.rust-lang.org/std/process/struct.Command.html)

## S7-04 (P1) — Define clean launch and executable environment imports

`config::path` accepts nonempty relative `XDG_CONFIG_HOME` (`src/config.rs:15-20`), so a relative base can source a project-local `rcrs/rc`. History already rejects relative XDG_STATE_HOME (`src/history.rs:32-41`). Startup profile loading checks the opened file is regular, avoiding FIFO issues, but does not establish owner and trusted path components (`src/config.rs:152-172`). Intentional managed dotfile symlinks should remain supported (`:175-192`).

`Shell::new` imports encoded environment functions (`src/core/eval.rs:132-157`, `src/core/environment.rs:81-86`), and native mode defines them as callables (`src/core/eval/structured.rs:228-253`). They may shadow commands. `finish()` automatically invokes an imported `sigexit` (`src/core/eval.rs:507-515`). The `-p` flag only suppresses interactive profile evaluation (`src/main.rs:265-268`). Noninteractive shell construction still imports functions and runs finish (`:350-378`). The built-in completion evaluator already discards imported functions explicitly (`src/completion/catalog.rs:164-166`).

**Reproduction.** Using the existing local debug executable, minimal environment and scratch directory, I supplied the environment entry `fn#sigexit={ /usr/bin/printf inherited-exit-hook }` and invoked native Plan9Port `-p -c '/usr/bin/printf command-output'`. Stdout was `command-outputinherited-exit-hook`, exit 0. This demonstrates the actual authority of inherited bindings even in a launch that skips startup. It assumes an attacker can influence the parent environment.

**Fix.** Reject relative XDG base paths per specification. Define an invocation profile for executing trusted scripts in untrusted workspaces. Provide a reliable option to suppress executable environment imports and exit hooks, with a compatibility decision for legacy rc. Document the precise meaning of `-p` and the use of a trusted absolute binary with explicit environment and host-side containment. Verify startup profile ownership and mutability while permitting trusted dotfile symlinks.

**Validation.** Use a temporary CWD-relative profile and injected encoded environment functions as local marker fixtures. Confirm clean mode ignores them, compatibility mode preserves intentional imports, and static checking and analysis do not execute either form.

[XDG Base Directory Specification](https://specifications.freedesktop.org/basedir/latest/)

## S7-05 (P1) — Code/data boundary for agents and third-party tools

The runtime has a sound foundation: variable fields disable globbing (`src/core/eval.rs:1420-1446`), literal source carries its own glob flag (`:1376-1383`), and subprocesses receive distinct argument words (`:1911-1918`). Typed argument conversion preserves data values (`src/core/eval/structured.rs:816-831`). Explicit `eval` reparses joined arguments while `.` reads and executes a file (`src/core/eval.rs:2318-2356`). A vector in command position can supply an executable and arguments (`src/core/eval/structured.rs:833-873`). These execution primitives need prominent authority documentation for agents.

The writing-rcrs skill recommends checking syntax and diagnostics, avoiding sourcing unknown code for syntax inspection, checking exact arguments, and using a harmless recorder (`plugins/rcrs/skills/writing-rcrs/SKILL.md:30-69`). Before stabilizing agent and extension use, extend this contract:

- Pass untrusted values by positional arguments, literal projection and typed parsing. Keep generated shell source and explicit eval for trusted code. Fix command identity when constraining a workflow.
- Preserve word boundaries and separately handle utility option parsing, pathspec interpretation and dynamic command position. Show leading-dash arguments and operand separators where supported. The existing Git example is a useful start (`plugins/rcrs/skills/writing-rcrs/SKILL.md:14-28`).
- Document splitting, glob semantics, binary and UTF-8 boundaries, NUL handling and native/compatibility differences in command-output capture.
- Treat repository content, diagnostics, tool output, history and model responses as untrusted data. The agent host decides which actions are authorized and enforces its own permissions at execution.
- Use the clean launch contract (S7-04) for agent-run validation. Parser success establishes syntax, while action authorization remains separate.

**Validation.** Inspect exact argv using recorder commands with spaces, apostrophes, newlines, wildcard characters, semicolons, braces, dollar signs, leading dashes, invalid UTF-8 and rejected embedded NUL. Cover positional arguments, structured values, word projection and completion insertion. Test synthetic malicious instructions in tool results against a fixed host execution policy.

[MITRE command injection](https://cwe.mitre.org/data/definitions/78.html) · [MITRE argument injection](https://cwe.mitre.org/data/definitions/88.html) · [OWASP AI agent security](https://cheatsheetseries.owasp.org/cheatsheets/AI_Agent_Security_Cheat_Sheet.html)

## S7-06 (P1) — Tutorial coaching, practice authority and provider disclosure

The optional coach is explicitly text-first. Codex is invoked with ephemeral/read-only settings, shell and other integrations disabled, MCP configuration empty. Claude is invoked in bare print mode with tools disabled (`src/tutorial/coach.rs:33-89`). Provider errors omit raw diagnostics which may contain credentials (`:95-101`). The chat adapter disables curl config, sends the key via input config instead of argv, removes its environment entry, requires HTTPS remotely and permits HTTP on literal loopback hosts (`:113-213`). These are useful controls. The tool-disable flags depend on installed provider versions, and no live providers were tested.

The application sends lesson context, help snippets, the user's question and the prior drill goal if one exists (`src/tutorial.rs:453-481`). Content may be confidential or adversarial. Child processes inherit the parent environment except specifically altered settings, and approved custom adapter executables have normal user authority (`src/tutorial/coach.rs:19-31,89,125-142`).

The practice subprocess runs rcrs `-p -c` in a private temporary directory with ordinary account permissions (`src/tutorial.rs:366-382,509-543`). This does not confine file access or networking. The existing user action boundary is good. `:adapt` requests a syntax- and field-size-checked drill (`src/tutorial.rs:84-113,482-495`). `:use` changes displayed practice, and `:try` refuses to automatically execute the generated solution (`:320-333`). Documentation already explains normal permissions and outbound provider context (`docs/tutorial.md:12-18,48-59`).

**Fix.** Keep the separate deliberate submission step. State normal account permissions and the provider destination at the relevant points in the UI. A fresh directory and short timeout can otherwise be mistaken for isolation. Define which credentials and inherited descriptors each adapter actually needs, and describe remote service retention in terms of its provider policy. Verify supported versions of Codex/Claude and fail closed on unsupported flags. If practice is marketed as safe for arbitrary untrusted generated scripts, implement and test OS-level confinement. The prompt requesting harmless behavior cannot enforce authorized execution.

Apply the disclosure model elsewhere. Custom completion providers receive entire unsent source lines, and pickers receive buffer/query/CWD (`src/completion/provider.rs:91-115,144-150`, `src/session/picker.rs:89-101`). This may include unsent credentials even with private history enabled. Document the grant during registration.

**Validation.** With fake adapters and synthetic secrets, inspect command flags, exact prompts, inherited environment, stdout/stderr filtering and limits. Return a hostile drill with a benign marker-producing solution and prove display, `:use` and `:try` do not run it. Verify any introduced practice confinement. Check credentials never enter argv or unrelated helper processes. Test provider selection/endpoint indication and invalid or unsupported provider capability without making live requests.

[OWASP prompt injection prevention](https://cheatsheetseries.owasp.org/cheatsheets/LLM_Prompt_Injection_Prevention_Cheat_Sheet.html)

## S7-07 (P1) — Terminal rendering and programmable insertion

Good existing defenses include escaped control characters and invalid UTF-8 in `display_text` (`src/core/mod.rs:86-108`), escaped native prompt segment text (`src/themes/mod.rs:322-324`), a Starship parser that accepts SGR colors and escapes other controls (`src/themes/program.rs:26-59`), percent encoding of OSC CWD metadata (`src/session/terminal_integration.rs:47-57,88-100`), and quoted completion values with escaped labels (`src/completion.rs:269-279,364-390`).

**Concrete unsanitized paths.** External command lookup failures print the command directly (`src/core/eval.rs:1987-1994`), and the Plan9Port redirection diagnostic includes raw path display (`:1575-1584`) subsequently printed by the session (`src/session.rs:790-805`). A filename containing terminal control bytes can thus produce attacker-controlled escape sequences in the shell's own diagnostic. Potential consequences depend on terminal configuration and include visual spoofing, command-line display manipulation and selection/clipboard protocol operations. No terminal-control payload was emitted into a live terminal in this review.

The custom picker also treats returned `value` as a raw edit to the draft, checking only for NUL (`src/session/picker.rs:104-147`). This can be a legitimate programmable feature, but a provider that forwards an untrusted filename or command output as `value` can introduce shell syntax. README describes the fields without explaining that this is source insertion (`README.md:284-297`). Built-in completion has a literal quoting routine already.

**Fix.** Use a centralized display API for shell-owned rendered data and trusted style tokens with explicit terminal protocol encoding. Preserve ordinary byte output from explicitly executed commands and machine-readable diagnostics according to their output contracts. Audit diagnostics, jobs, menu labels, history views and Unicode directional formatting. Offer/expose a dialect-aware literal insertion API for providers, with raw-source editing an explicitly named extension operation.

**Validation.** Use captured output or terminal emulation for filenames and labels containing CSI, OSC, BEL, CR, newlines, invalid UTF-8 and Unicode formatting characters. Assert attacker data cannot emit terminal controls through shell-owned diagnostics. Verify picker values accepted as literal operands cannot introduce additional commands. Preserve legitimate styling and explicit command output.

[Xterm control sequences](https://www.invisible-island.net/xterm/ctlseqs/ctlseqs.html)

## S7-08 (P2) — History and profile file identity

Interactive history records source and CWD before evaluation (`src/session.rs:644-661`, `src/history.rs:199-244`). Privacy suppresses new records, but changing the setting inside a submitted command takes effect after the record decision (`src/session.rs:502-519,655-661`). Existing history remains available. Clarify per-command/private-session behavior and the difference between disabling persistence and disabling recording. Consider a per-submission private mode and reliable removal of previously recorded secrets.

History uses 0700 directory creation, 0600 files, a lock, final-component O_NOFOLLOW, and exclusive temporary files for compaction (`src/history.rs:418-454,555-576,629-658`). Existing directory permissions/ownership are not verified. The history read path also omits regular-file and O_NONBLOCK checks (`:442-454`). A FIFO at a manipulated state path can hang refresh, hardlinks can lead to unexpected file identity, and the write path changes permissions and truncates an open inode (`:573-575,616-621`). These concerns primarily arise under shared or misconfigured state paths. Privately owned defaults constrain other local UIDs.

Profile handling uses regular-file/nonblocking reads, resolves intended dotfile symlinks and locks an adjacent no-follow regular file (`src/config.rs:152-224`). Keep managed-dotfile support while checking owner/mutability and ensuring publication still addresses the authorized target.

**Validation.** Use isolated paths for testing private recording boundaries, multiple terminals, preexisting permissive directories/files, symlink/hardlink replacement, FIFO, malformed history frames and compaction interruption. Fail without operating on unrelated content. No tests should depend on the actual user's history.

## S7-09 (P2) — Process lifecycle, descriptor flags and resource budgets

Positive existing controls include close-on-exec pipes, exclusive 0600 temporary heredoc files unlinked before writing, and FD-save/restore around redirects (`src/core/process.rs:16-45`, `src/core/eval.rs:1521-1593,2545-2590`). External editor drafts use mkdtemp and 0600 files (`src/session/buffer_editor.rs:11-47`).

Further invariants require verification:

- FD-save uses F_DUPFD_CLOEXEC, then restores via a dup2 helper and ignores errors (`src/core/process.rs:25-45`, `src/core/eval.rs:2573-2590`). An originally close-on-exec target descriptor may be restored as inheritable. Preserve original flags and distinguish script-inheritable descriptors from internal capabilities. [Unix exec descriptor behavior](https://man7.org/linux/man-pages/man2/execve.2.html)
- Completion cancellation cooperates with separately grouped provider subprocesses, but escalation kills the worker PID (`src/session/completion_worker.rs:42-73,98-136`, `src/completion/provider.rs:281-320,333-339`). Verify descendant cleanup when cooperation fails. Tutorial and prompt workers kill process groups on cancellation (`src/tutorial/process.rs:15-24,114-125`, `src/session/capture.rs:213-256`), but detached children or background work with closed pipes may outlive a successful or canceled worker. These are lifecycle concerns, not demonstrated sandbox escapes.
- Forking into Rust callback evaluation assumes a single-threaded shell and careful FD ownership (`src/session/capture.rs:127-138`, `src/session/completion_worker.rs:44-61`). Preserve that invariant when embedding or extending concurrency, or adopt exec-based workers.
- Strict parser nesting lacks the limit in analysis recovery mode (`src/core/syntax.rs:720-736,1017-1035`). Deep nesting could crash strict syntax checks invoked on untrusted text. Native data documents have a depth limit (`src/data/native.rs:73-79`), while some data reads are unbounded (`src/data/operations.rs:72-98`). Establish resource budgets for untrusted static analysis and protocol input, with explicitly controllable limits for ordinary user workloads.

**Validation.** Test CLOEXEC restoration and internal FD visibility, cancellation with benign descendants, closed standard descriptors, worker interruption at lifecycle transitions, bounded parser nesting, and oversized wire/data inputs. Apply finite budgets on both macOS and Linux, and use deterministic finite fixtures.

## S7-10 (P2) — LSP and editor integration containment

LSP offers an execution-free analysis path (`src/lsp.rs:26-35`). Framing bounds headers and bodies (`src/lsp/transport.rs:4-51`). Literal source resolution checks canonical paths against workspace roots, caps traversal and reads only regular files with nonblocking no-follow open and a per-file cap (`src/lsp/workspace.rs:12-14,54-111,118-145`). VS Code gates its process features on trusted local workspaces and restricts executable/startup settings for untrusted workspaces (`editor/vscode/src/extension.ts:35-67`, `editor/vscode/package.json:35-49`).

Containment is nevertheless a path check followed by an independent open. A concurrently replaced intermediate directory can invalidate the check despite final-component no-follow (`src/lsp/workspace.rs:88-106,118-145`). This is a potential race with untrusted modification of a workspace directory. Resolve/open through a root-bound descriptor or establish the opened target's identity with platform facilities. Bound total analysis state as well as per-file and per-message size. Emacs inferior shell and agent LSP client launchers also depend on a trusted executable. Static analysis and explicitly sending executable source have separate authority.

**Validation.** Use hostile literal source paths, out-of-root links, concurrent path replacement, special files, many open documents and a marker file outside workspace. Verify genuine restricted-workspace VS Code gating with a recorder executable, and exercise Emacs/agent static-analysis launch without an executed project rc.

## S7-11 (P3) — Release security communication

Publish a security policy documenting supported trust assumptions, the role of OS-level containment, and a private vulnerability reporting route. Cover implicit prompt/completion behavior, extension installation, AI/tool data disclosure, startup environment and history privacy. Identify security-sensitive supported external tool versions and link to the independently reviewed dependency and release inventory.

## Release gates and follow-through

1. Resolve S7-01/S7-02 and verify interactive entry points with marker fixtures on macOS and Linux.
2. Establish the common helper execution policy and clean startup contract (S7-03/S7-04), then make agent guidance and embedding launchers use them.
3. Stabilize code/data, provider disclosure and terminal rendering contracts (S7-05–S7-07), using fake providers, argv recorders and captured output.
4. Track storage, process and LSP hardening (S7-08–S7-10) against explicit identity and resource invariants. Publish security reporting guidance (S7-11).

No source changes, live user configuration changes or live provider requests were made. This targeted review does not establish exhaustive security coverage.

## Security revision follow-up

The first implementation pass addresses the two release blockers and makes
bundled executable-backed completion an explicit per-directory grant. Configure
`completion.trusted-directories` through the existing live preferences system.
Explicit edits canonicalize absolute paths before saving. Each entry covers its
canonical descendants. Git prompt branches and pytest markers are passive even
in trusted directories. Prompt dirty-state indicators are omitted because
worktree state is unknown. Registered custom providers and user-selected
external themes retain their documented execution authority.

Additional changes include `--clean` startup without encoded environment
functions, absolute XDG configuration paths, profile ownership and write-mode
checks, escaped lookup/redirection diagnostics, private regular single-link
history files, descriptor flag restoration, parser complexity bounds and
workspace source opens through no-follow directory descriptors. Tutorial practice
uses clean invocation, and the UI identifies the coach destination and normal
account permissions.

**Correction to S7-07:** The provider's `value` is carried as data through
`provider_choices`; `src/editor/picker.rs` quotes it as a literal argument at
acceptance. The existing `picker_function_gets_the_query_and_inserts_data_without_running_it`
PTY test demonstrates that shell metacharacters remain literal. The concern
about raw picker insertion is therefore resolved by the existing implementation.

Further security work includes auditing the rest of shell-owned display paths,
explicit external callback and helper environment minimization, verifying
provider CLI capability versions, descendant cancellation and aggregate resource
budgets, strengthening storage-directory identity checks, and cross-platform
verification. A fresh dependency advisory review and a public vulnerability
reporting policy are separate release tasks.
