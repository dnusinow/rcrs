# Can you tell what this command will do?

Try a task below before reading the [worked examples](../../plugins/rcrs/skills/writing-rcrs/examples).
Compare the first answer and a small change to it. A correct first answer
can still be hard to change.

## Prompts

Give the initial request first. Save the answer before revealing the edit.

| Task | Initial request | Follow-up |
| --- | --- | --- |
| History | Show the subjects of the last five commits touching a file I name. Its name might start with a dash or contain spaces or a literal star. | Include the author's name before each subject. |
| Jump | Give me a function called `workroot` to jump to the root of my current Git worktree, even if the directory has spaces or an apostrophe. It should be quiet on success. Outside a worktree it should fail and leave me where I am. | Now change `workroot` so it prints the destination only after a successful jump. Keep the other behavior. |
| Changed files | Read a JSON array from stdin. Each record has a string `path` and boolean `changed`. Call the executable I supply once with the changed paths in order, one argument per path. Skip the call for an empty selection or bad input. Report bad input and tool failure with nonzero status. | Let me preview the exact selection as JSON without running the tool. |

## Run the checks

From the checkout, with Git, Cargo and Python 3 available, run

```sh
cargo build --locked
python3 experiments/rcrs-agent/check.py
```

The driver checks the syntax of each packaged example, then runs it away
from the source tree in a fresh temporary directory. Pass `--plugin DIR`
to test an installed copy containing `skills/`. Pass `--shell /path/to/rcrs`
to test another build. The driver clears inherited shell and Git settings
and uses a temporary home. It executes real programs with your permissions.
Only test code you have reviewed.

- **History** creates six commits and a decoy whose name matches the glob.
  Expect exactly the last five changes, newest first, and a clean worktree.
- **Jump** sources the definition in each test shell and checks its stdout,
  stderr on success, status, and the directory the next command sees. Cases include
  a nested directory, the root itself and a non-repository. A Git stand-in
  reports a missing directory on success or a real directory on failure.
- **Changed files** records actual argument arrays, including duplicates,
  an empty string, a dash, a star and a newline. It checks invocation count,
  unsuccessful tools, malformed JSON, missing or mistyped fields, NUL bytes
  even in skipped paths, empty input arrays and preview output. Valid paths
  are strings without NUL and fit in one process invocation.

To score a different jump function, put only its definition in a file.
The test uses the same probe in both languages. Add `--print` for the edit.

```sh
python3 experiments/rcrs-agent/check.py --jump ./workroot.rc
python3 experiments/rcrs-agent/check.py --jump ./edited.rc --print
python3 experiments/rcrs-agent/check.py --shell /bin/bash --jump ./workroot.bash
```

## Run a comparison

Use fresh contexts, the same model and effort, the same tools, and the
same prompts. Assign Bash, native rcrs, and native rcrs with the installed
skill. Give both rcrs agents the same binary, built-in help, and language
specs. Keep this folder and solutions out of their context. Give only the
last agent the package. Ask each to save its first complete draft before
testing, then its final answer. Repeat for the follow-up in the same context.
Record whether the skill was explicitly loaded or automatically selected.

For human review, hide the condition and vary the order of the answers
where possible. Before executing anything, predict the arguments, what
changes, and what the next command sees on failure. Then attempt the edit.
Record where you needed to look something up. A worked example may teach
an agent exactly this task. Try a new variation before generalizing.

| Observation | Notes |
| --- | --- |
| Task, date, OS, tools, versions, model, context | |
| First draft and edited draft behavior | |
| Repairs, diagnostics, and documentation used | |
| Human predictions and differences from actual behavior | |
| Where the reader hesitated during the edit | |
| What to change in the guide, tests, or language | |

When you've made your predictions, compare them with the
[first trial and its saved answers](results.md).
