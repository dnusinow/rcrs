# What did the agent have to get right?

All three first drafts passed the [Jump task](README.md#prompts). The
interesting difference is how the reader verifies that **one successful
Git answer becomes one argument to `cd`**. Bash expresses the capture
compactly. In rcrs, passing the path is straightforward once you have it,
but the reader has to understand the capture rules first.

## Jump trial, December 11–12, 2026

| Agent | First draft | First edit | Final edit |
| --- | --- | --- | --- |
| Bash | Passed | Printed a trailing `n` instead of a newline | Passed after fixing `printf` quoting |
| Native rcrs | Passed | Passed | Unchanged |
| Native rcrs with the skill | Passed | Passed | Unchanged |

Each row started in a fresh context with `gpt-6.2-sol` at medium effort.
The agent saved a draft before testing, then received the same follow-up
in that context. All had local tools including Git. Both rcrs agents had
the checkout's native executable, its help, `docs/spec.md` and `docs/specs/`.
Only the guided agent was asked to read the installed skill. It found a
near-exact worked example. This checks whether the agent can find and
adapt the example. Automatic skill selection and performance on an unseen
task remain open questions.

The host was macOS on Apple silicon, Darwin 27.2.0, Git 2.56.1 and
`/bin/bash` 3.2.57. The default Plan9Port build came from this checkout
at `a282300` with local completion edits. `9baf047` added the fixtures
and examples without changing the interpreter. The initial installation
used Codex CLI 0.176.0. After the trials we tightened input validation in
`changed.rc` and checked installation again with CLI 0.177.1. In an
isolated profile, `skills/list` found `rcrs:writing-rcrs` enabled from
outside the checkout. All three installed examples passed `check.py`.

### Saved answers

These are the initial definitions. None changed during initial testing.
Save any one in a file and use [the candidate commands](README.md#run-the-checks).
For the follow-up, substitute the indicated final lines and add `--print`.
The probe observes the directory in the shell that called the function.
It also simulates Git reporting a directory that `cd` cannot enter. During
review we added the reverse case, where Git prints a real directory and
then fails. The guard on `$bqstatus` matters even with a valid path.

**Bash**

```bash
workroot() {
    local root
    root=$(git rev-parse --show-toplevel) || return
    builtin cd -- "$root" >/dev/null
}
```

```diff
-    builtin cd -- "$root" >/dev/null
+    builtin cd -- "$root" >/dev/null || return
+    printf '%s\n' "$PWD"
```

The command writing the first edit lost the format quotes and saved
`printf %sn "$PWD"`. Checking exact output caught the stray `n`. That
was a file-generation mistake. It tells us little about Bash itself.
Keeping `local` separate lets the assignment report Git's status. The
quoted expansion protects the path when it reaches `cd`.

**Native rcrs without the skill**

```rc
fn workroot {
    ifs='
' workroot_path=() {
        workroot_path=`{git rev-parse --show-toplevel >[2]/dev/null}
        if (! ~ $bqstatus '' 0) return 1
        if (~ $"workroot_path '') return 1
        cd $"workroot_path
    }
}
```

```diff
-        cd $"workroot_path
+        cd $"workroot_path && printf '%s\n' $"workroot_path
```

The function suppresses Git's diagnostic. `$"workroot_path` joins words
with spaces, which can hide multiple output lines. The trial used roots
with spaces and an apostrophe. It did not exercise roots containing newlines.

**Native rcrs with the skill**

```rc
fn workroot {
    ifs='
' root=() {
        root=`{git rev-parse --show-toplevel}
        if (! ~ $bqstatus '' || ! ~ $#root 1) return 1
        cd $root
    }
}
```

```diff
-        cd $root
+        cd $root && printf '%s\n' $root
```

The literal newline between the quotes limits splitting to lines.
The guard checks substitution status and counts the words before `cd`.
An empty list could otherwise turn `cd` into a trip home. The temporary
bindings restore the caller's `ifs` and `root`. The agent fixed quoting
in its test probe without changing the submitted function.

### Two other observations

- **History** served as a control. The same literal Git command works in
  both shells. `--` ends option parsing, while `--literal-pathspecs` keeps
  Git from matching the decoy file. The useful knowledge here is Git's.
- **Changed files** got a separate two-agent rcrs probe for the initial
  request. Both drafts parsed. The unguided draft failed at runtime with
  `null list in concatenation` because `$record-path` expanded `$record`
  plus a suffix. Renaming the callbacks with underscores fixed it. The
  [reference](../../plugins/rcrs/skills/writing-rcrs/references/data.md)
  now explains both spellings. The guided draft used inline lambdas and
  passed on its first run. Both final scripts preserved the exact arguments
  including a newline, skipped `[]`, and failed on malformed JSON and tool
  failure. The guided agent had a working example here too. A later fixture
  exposed a gap in that example when a skipped row lacked a path. The
  shipped version checks every row, including paths with NUL bytes, before
  invoking the tool or previewing.

## What to try with a reader

No human review time, predictions or preferences were collected. Use the
[blank worksheet](README.md#run-a-comparison) to record those separately.
One useful next task is a function that asks a project tool for a directory
and opens it in an editor. Have the tool sometimes print a plausible path
and then fail. Before running it, ask which drafts launch the editor and
which line proves it. Then change the function to handle two results.

That edit would help distinguish two questions. Does ordinary list expansion
make the final argument list easier to predict? Does checking a single line
of output and its status cost enough effort to justify a reusable idiom?
