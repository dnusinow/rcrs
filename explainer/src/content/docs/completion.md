---
title: Completion, help, and the tutorial
description: Follow Tab from the draft through provider selection, then see how help and the tutorial reuse structured metadata.
---

Completion starts with a draft and a cursor position. Providers produce candidates, the completion registry turns them into precise edits, and the editor presents or applies those edits. Help and tutorial features use their own catalog for documentation and lookup. [Completion registry](https://github.com/dnusinow/rcrs/blob/main/src/completion.rs) · [Help catalog](https://github.com/dnusinow/rcrs/blob/main/src/help_catalog.rs)

```text
draft + cursor      shell names, cwd and path
      └──────────────────┬────────────┘
                     Context
                        ↓
       registered → static analysis → bundled → fallback
                        ↓
       Completion { replace, common, choices }
                        ↓
              edit buffer / menu
```

## Walk through a Tab press

Register three candidates, then type `mytool st` and press Tab. The edit is scoped to `st`. With the three candidates below, their common prefix is `st`, so the menu gives you a choice. The registration does not require a `mytool` executable.

```rc
complete static mytool -- start stop status
```

1. `context_with_mode` lexes the draft and identifies the position, command, preceding arguments, prefix, and byte range to replace. The position can be a command, argument, variable, or redirection target.
2. `EditSession::complete` adds names from the live shell to the completion environment, including draft-defined functions when completing a command. The registry tries user registrations from the longest matching command path down. For each path, an external provider gets the first chance to return matches, followed by a static registration.
3. Remaining argument requests can use static analysis metadata and then a bundled script. The final fallback is position-dependent, such as variables, command names, or files. Some bundled contexts suppress fallback, for instance where an option expects a specific kind of value.
4. `Registry::collect` filters and deduplicates literal candidates. Candidate-to-choice conversion handles shell quoting and suffixes. `Completion::replace` identifies the original source slice, `common` can extend a shared prefix, and each choice carries the insertion text and a separate display label. Ctrl-F in the menu opens a filter over names, groups, and descriptions. [Context and registry](https://github.com/dnusinow/rcrs/blob/main/src/completion.rs) · [Session adapter](https://github.com/dnusinow/rcrs/blob/main/src/session.rs) · [Editor completion](https://github.com/dnusinow/rcrs/blob/main/src/editor/mod.rs)

## Providers and the bundled catalog

| Source | What it supplies |
| --- | --- |
| `complete static` | Literal values for a command or subcommand path |
| `complete external` | A trusted executable that takes a NUL-separated request beginning with `rcrs-completion-v1` and returns NUL-separated records |
| `complete bash` and `complete zsh` | Adapters for a configured script and completion function in that shell |
| Bundled rcrs scripts | Command-specific logic with built-in helpers for options, filesystem paths, and bounded subprocess queries |

Each executable-protocol record contains a value, description, group, and suffix, in that order. Supported suffix directives are `space`, `slash`, and `none`. The editor chooses whether to add spacing based on the insertion context. [Provider adapters and decoder](https://github.com/dnusinow/rcrs/blob/main/src/completion/provider.rs)

The bundled catalog dispatches to an isolated rcrs evaluator and passes `$comp_command`, `$comp_args`, and `$comp_prefix`. A script such as `git.rc` uses those inputs to choose subcommands, refs, remotes, or paths. `comp-group` and `comp-item` publish candidates back to Rust. Utilities with platform-specific options can select a variant and consult tabular option metadata. [Catalog dispatcher](https://github.com/dnusinow/rcrs/blob/main/src/completion/catalog.rs) · [Git definition](https://github.com/dnusinow/rcrs/blob/main/src/completion/catalog/git.rc) · [Catalog authoring guide](https://github.com/dnusinow/rcrs/blob/main/src/completion/catalog/README.md)

Bundled executable-backed providers run only in directories covered by the user's `completion.trusted-directories` preference. Static flags, filesystem completion and passive metadata continue to work outside trusted directories.

Expensive catalog or registered provider work runs in a forked `CompletionWorker`. The worker sends a bounded JSON reply over a Unix socket. The editor can keep accepting keys while it polls, and the session can cancel obsolete work. If starting the worker fails, the registry can answer using its local path. [Completion worker](https://github.com/dnusinow/rcrs/blob/main/src/session/completion_worker.rs)

## Help uses a separate catalog

`help search save draft` looks up concepts by text. Use `help` to open the terminal browser, or select `browse-help` from the editor action picker to look something up while keeping your current draft. Catalog entries describe commands, settings, editor actions, and concepts. Lookup can account for the dialect, structured data mode, and interactive availability. The session adds live information such as the keys bound to an action. The same catalog feeds other presentations, including language-server documentation. [Catalog lookup](https://github.com/dnusinow/rcrs/blob/main/src/help_catalog.rs) · [Help command and browser adapter](https://github.com/dnusinow/rcrs/blob/main/src/help.rs)

## The tutorial has its own command loop

`rcrs --tutorial` enters the lesson runner. The lesson definitions and progress logic live alongside the terminal view. `:hint` and `:solution` reveal lesson guidance, while `:find TOPIC` connects the lesson interface to the help catalog. The `:try` path uses a temporary practice directory and runs rcrs with bounded process capture so the tutorial can show output and evaluate drills. A configured coach can propose a drill. `Drill::parse` checks the reply's shape, field sizes, and solution syntax before the tutorial offers it as an exercise. [Tutorial runner](https://github.com/dnusinow/rcrs/blob/main/src/tutorial.rs) · [Lessons](https://github.com/dnusinow/rcrs/blob/main/src/tutorial/lessons.rs) · [Process capture](https://github.com/dnusinow/rcrs/blob/main/src/tutorial/process.rs)

For a custom search window fed by an rcrs function, see [pickers and prompt extensions](../extensions/).
