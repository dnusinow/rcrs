# 05 — Shell capability and first-release scope

Reviewed revision `cd465a4`. This review concerns the usable Unix shell and scripting contract. It complements the separate language-compatibility, security, and distribution reviews.

**Recommendation.** The advertised scope is reasonable for an initial release as a standalone interactive and scripting shell. Fix command interruption first. Resolve or explicitly constrain the process-state, cleanup, and invocation behavior below before stabilizing the scripting interface. Keep system login-shell support outside the initial supported installation scope unless it is implemented and tested.

## Priority findings

| Priority | Finding | Evidence |
| --- | --- | --- |
| P0 | Ctrl-C can kill the interactive shell during evaluation, and can allow subsequent commands in an interrupted function to run. | Reproduced in a controlling PTY. |
| P1 | The default dialect cannot change the shell's file creation mask through `umask`. An external utility may even return success without changing subsequent file permissions. | Reproduced with actual created-file modes. |
| P1 | The native shell exports an inherited stale `PWD` after changing directories. | Reproduced with the actual cwd and child environment. |
| P1 | Exit cleanup can lose the requested exit status, and evaluator errors bypass the exit hook. Signal handlers have limited dispatch opportunities. | Reproduced cleanup behavior, static analysis of signal dispatch. |
| P1 | Classic Plan9Port login and status-reporting flags are incomplete. Native login-shell invocation has no separate startup contract. | Reproduced `-l` and `-s` behavior. |
| P2 | Interactive job lifecycle and common environment-manager integrations need explicit boundaries and documentation. | Static analysis and existing roadmap. |

P0 means a blocker for an initial release with the current advertised daily-shell scope. P1 is a behavior or contract to settle before declaring a stable shell. P2 is a follow-up. P3 denotes optional conveniences.

### P0 — Interrupting shell code must return to the prompt

The foreground-job mechanism is already substantial. `src/jobs.rs:164-199` resets child dispositions and gates launch until the process group is ready. The controller assigns the terminal and restores it in `src/jobs.rs:351-373,391-402`. The editor handles interrupt and EOF outcomes in `src/session.rs:644-679`. However, once a command is submitted, `Session::evaluate` calls the interpreter directly (`src/session.rs:790-798`). Ordinary shell expressions, control flow, function bodies, and expansion execute in the shell process. The only interpreter signal handlers are installed when a special function is defined (`src/core/eval.rs:1034-1055,1193-1220`). The interactive evaluator has no default interruption boundary.

The capture path forks and waits outside the foreground-job path (`src/core/eval.rs:1716-1727`). The loop path evaluates in the parent (`src/core/eval.rs:994-1009`). When a simple external job receives SIGINT, its status is recorded (`src/core/eval.rs:1657-1672`), then an enclosing function or list can keep evaluating (`src/core/eval.rs:1243-1284`).

**Reproduced.** On macOS 27.3 (26C62), arm64, using the existing local `target/debug/rcrs`, I started a fresh `rcrs -p` using Python `pty.fork()`, a minimal environment, isolated HOME/XDG paths, `RCRS_HISTORY_PERSIST=0` and `TERM=xterm`. After submitting each input and waiting briefly for evaluation, I wrote the terminal Ctrl-C byte (0x03):

| Submitted command | Observed result |
| --- | --- |
| `while (true) true` | Shell process died from SIGINT (wait status 2). |
| ``x=`{/bin/sleep 10}`` | Shell process died from SIGINT (wait status 2). |
| `fn testfn { /bin/sleep 10; echo ran >after }; testfn` | Shell survived but the scratch file `after` was created, demonstrating that the rest of the interrupted function ran. |
| `/bin/sleep 10` | Shell survived, showed status 130, and ran a newly entered `echo survived` command. |

This is a basic usability and safety issue for an interactive language built around substitutions and programmable commands. The Plan9Port manual also describes an interactive interrupt as stopping current execution and returning to command entry. [Plan9Port rc(1), function and note semantics](https://9fans.github.io/plan9port/man/man1/rc.html).

**Acceptance.** Introduce a coherent interrupt outcome in the evaluator and its process/wait coordination. It must unwind the current interactive command, release temporary redirections and capture/process-substitution resources, reclaim terminal modes, and allow another command. Preserve the meaning of explicitly installed handlers. A PTY regression matrix on Linux and macOS should cover the four probes above, a pipeline, nested shell, a structured callback/loop, Ctrl-C while waiting, and multiple commands on one line. Check status and persistent effects using child output or files, and check bounded cleanup. The current package smoke test exercises foreground handoff/interruption (`scripts/release/smoke.py:78-101`), while `tests/jobs.rs:74-253` exercises terminal restoration and stop/resume at the controller level. Extend coverage through the actual interactive evaluator.

### P1 — Provide a native file creation mask

The file creation mask is process state. An ordinary child process cannot update it in the shell. `umask` is implemented, but only for the Rakitzis dialect (`src/core/eval.rs:2272-2298`), and exposed only in that dialect's help (`src/help_catalog.rs:179-189`). The default native dialect consequently searches for an external command by that name (`src/core/eval.rs:1879-1908,1911-1985`).

**Reproduced.** Starting the shell with umask 022 in a scratch directory, I invoked `target/debug/rcrs -c 'umask 077; echo hi > file'`. On this macOS host the command returned 0 with no stderr, yet the resulting file mode was 0644. Repeating with `--dialect=rakitzis` produced 0600. Availability of an external `umask` utility is platform-dependent. The permission discrepancy is the concern, especially when a script uses a restrictive mask to protect generated files.

**Acceptance.** Make the existing process-state builtin available in native mode for both dialects, and advertise it in the matching help inventory. Preserve classic Plan9Port compatibility policy. Test actual permissions for shell redirections, external children, subshell inheritance, invalid masks, and mode restoration across temporary execution contexts where applicable. The Rakitzis trip suite already has substantive mask tests (`tests/upstream/rakitzis/trip.rc:52-72`).

A related follow-up is process resource limits. A parent-changing `ulimit` equivalent cannot generally be supplied by an ordinary external child either. It can follow unless a declared use case requires changing resource limits within a persistent shell. Scripts can already use external limit-setting wrappers where installed.

### P1 — Keep exported directory metadata trustworthy in native mode

All inherited environment variables are imported (`src/core/eval.rs:132-157`) and subsequently passed to children (`src/core/eval.rs:1914-1933`). Directory changes call `env::set_current_dir` and update directory history, without synchronizing `PWD` (`src/core/eval/directories.rs:128-135`). Editor directory navigation directly calls `set_current_dir` as well (`src/core/eval/directories.rs:23-35,80-84`). The README promises practical directory navigation and child-environment interoperability (`README.md:27-38,48-52`).

**Reproduced.** In a scratch directory containing `one` and `two`, start rcrs in `one` with `PWD` set to its absolute path, then execute:

```rc
cd ../two
/bin/pwd
/usr/bin/printenv PWD
```

The first command succeeded. The next two printed paths ending in `/two` and `/one` respectively. Programs that trust the environment path can therefore identify the wrong project or resolve the wrong relative resource. This is a native Unix integration concern independently of classic rc's variable contract.

**Acceptance.** Choose and document a native `PWD` policy (physical cwd is a reasonable starting point), initialize it against the real directory, synchronize it after all successful directory-changing routes, and preserve it after failure. Decide whether `OLDPWD` should be provided as well. Test aliases/symlinks according to the chosen policy, `cd`, `pushd`, `popd`, autocd and editor navigation, plus child scope when a subshell changes directory. Preserve classic compatibility where upstream intentionally differs. No requirement to implement every POSIX `cd` option follows from this issue.

### P1 — Establish the exit-hook and signal cleanup contract

`Shell::finish` executes `sigexit` by resetting flow, running the function, and returning the resulting status (`src/core/eval.rs:507-515`). The script/command and stdin paths use `?` before calling `finish` (`src/main.rs:301-311,350-366,417-425`). An evaluator or syntax error in script processing can therefore leave through a path that skips the exit hook.

**Reproduced, native default.**

```rc
fn sigexit { echo cleaned }
exit 7
```

Printed `cleaned` and exited **0**. With the same function and `return 7` at top level instead of `exit 7`, the process exited 1 with `rcrs: return outside of function` and printed no cleanup output. So a native script's innocent successful cleanup can mask a failure, and a fatal evaluator diagnostic can bypass cleanup. The man page currently describes shell execution as returning its resulting status (`docs/man/rcrs.1:185-190`).

Signals are currently queued in one process-wide atomic bitset and dispatched after ordinary command-list evaluation (`src/core/eval.rs:1193-1240,1243-1284,2484-2494`). Short commands can trigger the handler as expected. For example, `fn sigterm { echo caught; exit 42 }; /bin/kill -TERM $pid; echo after` printed `caught` and returned 42. However, a busy single-command loop, a long-running external command/wait, or blocked stdin/editor input may delay dispatch. The process wait helper retries EINTR (`src/core/process.rs:63-84`). I did not measure dispatch time across all these paths. The special signal function model is useful and should be made reliable as part of the interruption fix.

**Acceptance.** Test and document whether native exit hooks preserve the original outcome except when explicitly exiting with a different status. Cover explicit exit, normal EOF, `-e`, fatal parse/evaluation error after hook registration, foreground interrupt, user-defined signal functions, TERM and HUP at an idle prompt and during waits. Specify any excluded termination events. Ensure cleanup runs at most once and does not unexpectedly execute in a forked child's scope. Establish classic-mode behavior with the pinned upstream references before changing it. An unconditional POSIX-style status restoration could conflict with rc's own semantics. The imported `fn_sigexit.rc` tests ordinary output and the trip suite checks isolation in children (`tests/upstream/enzv-rc/testdata/fn_sigexit.rc:1-2`, `tests/upstream/rakitzis/trip.rc:575-581`), but these specific native failure cases need coverage.

### P1 — Clarify startup, login and option compatibility

The CLI options parser accepts `-l` and `-s` (`src/main.rs:105-112`), but `new_shell` simply sets flags (`src/main.rs:370-391`). The main interactive branch calls the XDG startup profile only for editing sessions and absent `-p` (`src/main.rs:234-268`, `src/session.rs:375-415`). There is no invocation path distinguishing a leading dash in argv[0] or executing a classic login profile. `-s` has operational handling only in the Rakitzis input-selection path. The manual calls `-l` a login flag and documents Rakitzis `-s` (`docs/man/rcrs.1:75-85`).

**Reproduced.** With a scratch HOME containing `lib/profile` whose only command was `echo loaded-profile`, `rcrs --rc-compat -l -c 'echo ran; if (flag l) echo login-flag'` printed `ran` and `login-flag` only. `rcrs --rc-compat -s -c 'false; echo ran'` printed `ran` without the requested failure-status output. Plan9Port documents both login profile execution and non-success-status reporting. It also treats its `-p` as a no-op, which differs from rcrs's startup suppression. [Plan9Port rc(1), Invocation](https://9fans.github.io/plan9port/man/man1/rc.html).

The current install guidance sensibly starts rcrs as a nested shell or with an explicit Ghostty command (`docs/specs/trial.md:24-34,40-71`), which does not require a traditional Unix login startup sequence. However, promotion to the account shell can affect SSH remote execution, fresh login session environment initialization, and tools that invoke the configured shell. Account-shell support requires an explicit startup and invocation policy, including the shell name with leading dash, interactive versus noninteractive input, `-c`, profile loading, and escape/clean-start behavior.

**Acceptance.** In native mode, document the supported installation model and startup combinations, including existing `SHELL` export policy (`README.md:50-52`). In classic mode, implement the required reference semantics or document a bounded compatibility level and test those differences. Decide what the accepted flags do per dialect and mode, and make CLI/man/help agree. Do not recommend system-wide account-shell installation until actual clean login, SSH remote-command and PTY behavior are verified. An initial release focused on explicit executable use and terminal profiles can ship with that restriction.

## Additional lifecycle and ecosystem work (P2)

- **Job retention and job-target commands.** The implementation already supports `jobs`, `fg` and `bg` with numeric IDs, PID-based `wait`, terminal-mode preservation, and a two-attempt exit for stopped jobs (`src/core/eval.rs:2394-2439,2525-2532`, `src/jobs.rs:405-435,500-552`). Completed background jobs remain in the table after notifications until consumed by wait (`src/jobs.rs:461-484,500-520`), so a long-lived shell that launches many jobs needs a retention policy or bound. Specify terminal disconnect/hangup and background lifecycle behavior, currently limited to stopped jobs at explicit exit/EOF. The existing spec explicitly requires only stopped-job cleanup (`docs/specs/job-control.md:7-10`), so hanging up all running jobs is a policy choice. For interactive users, a job-ID-based termination command is a practical follow-up, as ordinary external `kill` cannot look up rcrs job table entries. Maintain rc's PID-based scripting interface. Extend actual PTY coverage to background terminal reads, mixed-stage stopped pipelines, quickly exiting commands, and nested or no-controlling-terminal sessions as called for in `docs/specs/job-control.md:14-16`.
- **Environment-manager interoperability.** Existing XDG config, directory hooks, path syncing, and starter zoxide/direnv recipes are substantial (`README.md:27-38,85-89`, `examples/rcrc:89-114`). The existing roadmap specifically leaves an every-prompt hook open, useful for reloading changes to `.envrc` in the same directory (`docs/specs/daily-driver.md:61-64`). Document the existing recipe's trigger and shell-specific activation alternatives. A bounded prompt hook and structured environment delta API can follow if tool integrations need them. Sourcing arbitrary Bash/Zsh activation code is outside the language's scope.
- **Discoverability of the process model.** Include a concise script-author reference on status versus diagnostics, pipeline truth and exit conversion, working directory and variable export rules, signal functions, job IDs versus PIDs, and explicit invocation of another interpreter. The current interactive help, tutorial, syntax check, analysis, LSP and agent-plugin work provide a strong base. Keeping those explanations consistent with actual runtime behavior is more valuable than adding a collection of unrelated shell syntax.

## Initial-release boundary

The project describes a Unix rc implementation with deliberate native extensions (`README.md:1-5`, `docs/spec.md:26-48,55-99`). The first release can deliver:

- A predictable interpreter with rc functions, list arguments, expansion, sourcing, external execution, ordered redirections, ordinary and structured pipelines, usable background jobs and status handling. It already has these execution mechanisms. The remaining blockers are reliability paths and clearly specified distinctions between native rc and each classic compatibility mode.
- A functioning daily prompt with default completion, multiline editing/history, Vi and Emacs keymaps, readable prompt, terminal handoff and history import. The first-release daily-driver roadmap defines its principal UX goals (`docs/specs/daily-driver.md:7-27,69-75`). This is enough to justify an initial release alongside an existing shell.
- Installed CLI startup and script entry points with help, manual, tutorial, check/analyze and reproducible package smoke checks. Acceptance must include both supported Unix platforms and a real terminal trial as required by `docs/release.md:19-22,52-55`. Release correctness does not depend on an exhaustive library of prompt themes, completions for every package, or support for every terminal.

Explicitly outside the initial requirement are POSIX sh grammar and semantics, Bash/Zsh source compatibility, aliases as a separate language construct, Bash arithmetic and parameter expansion syntax, POSIX word splitting and shell-specific completion APIs, and Plan 9 namespaces. Existing rc functions, external tools, native lists and data operations address many overlapping workflows. Keep invoking `/bin/sh`, Bash, or Zsh for scripts written in their languages. Expanding the POSIX feature surface would create a different shell and is P3 unless tied to a demonstrated workflow.

The upstream parser and runtime fixtures (`tests/README.md:6-11,27-48`), actual job PTYs (`tests/jobs.rs:74-253`), language and CLI tests, and the release smoke test cover meaningful existing behavior. Passing them alone cannot establish the interruption, permission, environment and cleanup cases above. I performed targeted probes with a previously built local debug binary and isolated temporary files and PTYs. I did not rebuild it, run the full suite, compare live upstream executables, or verify Linux. Repeat the probes against release artifacts on both supported platforms before classifying fixes as complete.
