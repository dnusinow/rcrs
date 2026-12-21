---
title: Evaluator, processes, and jobs
description: Trace a command from the parsed tree to argument expansion, process launch, and terminal job control.
---

`core::Shell` owns bindings, function definitions, status, evaluator control flow, and the shell's children or jobs. It is the entry point to run a script from Rust. Construct it with a dialect and arguments, enable the desired structured-data mode, then call `run(&[u8])`. `run_words(&[OsString])` accepts already-separated words. `run_function` and `capture_function` give callers direct access to a named shell function. [Shell API and evaluator](https://github.com/dnusinow/rcrs/blob/main/src/core/eval.rs)

```text
Shell::run(source)
      |
      v
parse_with_data  -->  Command tree
      |
      v
eval_list / eval_inner
      |
      +--> control flow, assignments, functions
      |
      +--> eval_simple --> expand words + apply redirects
      |                         |
      |                         +--> function or builtin
      |                         +--> external utility
      |
      +--> pipeline   --> wire Unix descriptors and launch children
      +--> data pipe  --> pass values in the current evaluator
```

## A function on one side of an OS pipe

Run this at the rcrs prompt to print `HELLO ADA`.

```rc focus={2}
fn greeting { printf 'hello %s\n' $1 }
greeting Ada | tr a-z A-Z
```

1. Evaluating `fn greeting` stores the function body. The pipeline's tree has two stages. `Shell::pipeline` flattens those stages and allocates a Unix pipe through `process::channel`.
2. The evaluator forks each stage. The left child replaces descriptor 1 with the pipe's write end. The right child replaces descriptor 0 with its read end. Each child closes the original pipe descriptors after wiring them.
3. The left evaluator resolves `greeting` as a shell function and binds `Ada` as its first argument. On the right, shell lookup reaches an external `tr`, which reads the resulting bytes from stdin.
4. The parent closes its pipe ends and collects stage outcomes. The numeric status uses the last failing stage, with Rakitzis-specific normalization. The Plan9Port `$status` representation joins the stage statuses with a literal pipe character.

[Pipeline launch and status handling](https://github.com/dnusinow/rcrs/blob/main/src/core/eval.rs) · [Unix process primitives](https://github.com/dnusinow/rcrs/blob/main/src/core/process.rs)

## Where execution crosses the Unix boundary

A simple command first expands its words. That is where variable references, glob patterns, concatenation, and substitutions gain their actual arguments. The evaluator then applies redirections. Its descriptor guard can restore the originals when a command finishes. A bare `exec` with redirects commits the descriptor changes. When lookup reaches an external utility, the evaluator searches `$path` and builds the child environment. The environment codec handles dialect-specific encodings for names and lists, and named functions can be rendered into environment entries. [Expansion, redirection, and external execution](https://github.com/dnusinow/rcrs/blob/main/src/core/eval.rs) · [Environment codec](https://github.com/dnusinow/rcrs/blob/main/src/core/environment.rs)

This boundary also explains why an embedded parser can cover more syntax than an embedded shell can execute. Running the pipeline above requires pipe descriptors, process launch, executable lookup, and wait semantics. A [data pipe](../data/) can hand values from stage to stage directly, though its stages can still request Unix I/O. [Process primitives](https://github.com/dnusinow/rcrs/blob/main/src/core/process.rs) · [Data pipeline loop](https://github.com/dnusinow/rcrs/blob/main/src/core/eval/structured.rs)

## How terminal jobs fit in

An interactive foreground pipeline is one job with multiple member PIDs. `Jobs::prepare_launch` and `Launch` coordinate starting the children in a shared process group. A foreground launch hands the controlling terminal to that group. Waiting tracks each member as running, stopped, or done. When the job stops or finishes, the shell regains the terminal and restores its modes. A background launch registers the job without giving it the terminal. [Jobs and terminal ownership](https://github.com/dnusinow/rcrs/blob/main/src/jobs.rs)

```text
shell terminal
      |
      | give terminal to foreground process group
      v
job group:  [greeting child] ---bytes---> [tr child]
      |
      | stop or finish
      v
shell terminal + restored terminal modes
```

`jobs`, `fg`, `bg`, and `wait` operate on that bookkeeping. The [interactive session](../interactive/) can poll for notifications and use job counts when rendering the prompt. For behavior that depends on which process owns the terminal, start with the PTY cases in the job tests. [Job control spec](https://github.com/dnusinow/rcrs/blob/main/docs/specs/job-control.md) · [Job control tests](https://github.com/dnusinow/rcrs/blob/main/tests/jobs.rs)

## Directory changes keep session state in sync

`Shell::change_directory` changes the process working directory. It also records a visit when the interactive directory trail is enabled. The directory stack used by `pushd` and `popd` is separate from the trail used by Alt-Left and Alt-Right. The session calls `run_directory_hook` at a prompt or command boundary so an rc function named `rcrs_chpwd` can respond to a directory change. The hook receives the new directory as its first argument and the shell restores the caller's status after it runs. That hook is an existing example of shell code extending session behavior across a Rust API. [Directory transition and hook implementation](https://github.com/dnusinow/rcrs/blob/main/src/core/eval/directories.rs) · [Session loop](https://github.com/dnusinow/rcrs/blob/main/src/session.rs)
