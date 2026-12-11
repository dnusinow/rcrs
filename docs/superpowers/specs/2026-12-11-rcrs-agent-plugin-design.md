# Writing rcrs with an agent

## What we want to learn

When an agent hands over a shell command, can the person at the prompt tell
what it will do, trust it with their filenames, and change it tomorrow?
Generating a plausible script is already cheap. Our hypothesis is that
rcrs can reduce the effort of reasoning about splitting, quoting, and shell
state during review, even when the agent knows Bash well.
The experiment should be able to show where Bash is just as straightforward.

We chose to focus on everyday interaction with the operating system. The
plugin should help an agent give someone a one-liner they can type, a
function they can keep, or a script they can run from another tool.
The examples and packaging below are proposed starting points.

## Approaches

1. **Reference only.** A small syntax guide would be cheap to maintain.
   It would leave the choice of idiom and the quality of the handoff to
   the agent.
2. **A guide to idiomatic scripts.** Add worked examples and judgment about
   how to compose commands. This would teach our current preferences, with
   little evidence about which ones actually help.
3. **A guide with repeatable experiments.** We chose this approach.
   Keeping a few tasks, fixtures, and follow-up edits costs more, but lets
   us test the advice and change it when a simpler solution wins.

## What the agent should do

Use native rcrs by default for requests to write, adapt, debug, or review
rcrs, including interactive functions and startup files. Also consider it
for a generic helper when the user has chosen rcrs as their shell or invoked
the plugin. Respect an existing script's interpreter, portability needs,
and explicit requests for Bash or classic rc. Installing the plugin alone
shouldn't redirect every shell command an agent runs.

- Start with the command someone would type. Keep a single useful Unix
  command intact. Introduce a function when repetition, arguments, or
  changes to the caller's shell justify one. Use a standalone file for a
  separate process with a clear input, output, and exit status.
- Make the review questions easy to answer. Which arguments will the
  program receive? What changes in the current shell or on disk? What
  happens on empty input or a failed command? Keep selection separate from
  effects when the user might want to preview it.
- Keep filenames as individual arguments. Use ordinary pipes for bytes,
  data pipes for structured values, and an explicit conversion at the
  boundary. Prefer existing tools when they already solve the task. Explain
  the one decision the reader is most likely to want to change.
- Check syntax in the intended mode. For code safe to exercise, run a
  representative case and a failure or awkward input in a scratch directory.
  Inspect actual arguments, stdout, stderr, status, and shell state as
  relevant. Use a stand-in for an effectful command. Say what was checked.
  Never source an unknown startup file just to validate it.
- Give a copyable invocation in the right shell. For a reusable helper,
  show one useful variation. Keep a one-liner answer short. Show how to
  load a function without silently modifying the user's shell configuration.

## What ships

Keep a portable plugin under `plugins/rcrs/` with a root `plugin.json`,
one `skills/writing-rcrs/SKILL.md`, small on-demand references, and
runnable examples. Include local installation and invocation directions
and link them from the repository README. The installed skill should work
with an rcrs executable outside this checkout. Keep the experiments in the
repository, separate from the instructions loaded for ordinary requests.

Use Codex as the first host. Verify local discovery with an isolated Codex
configuration and check that the packaged skill can be read from its
installed location. Keep the core guidance portable. Other hosts can be
tested later. Target the native Plan9Port mode of rcrs built from the same
revision on the development host. Record the OS and revision tested. For
an unfamiliar installation, consult its help and report missing features
instead of assuming an older release has them.

The quick reference covers quoting and concatenation, lists and argument
boundaries, substitution and splitting, functions and scope, branching,
status and redirection, and the differences between native rcrs and classic
rc. Cover typed results, stdout and status separately. Include the common
ways to consume a value and a few examples of plausible mistakes. Use
the installed shell's `help … |> emit json`, `--check`, and `--analyze`
where appropriate. A script can pass both static checks and still fail
because its final value has no consumer. Check advice against the
[language specs](../../spec.md) and the running shell as the language evolves.

No new shell features, server, background hooks, automatic logging, or
global configuration changes are needed. Leave the exact file names below
the skill, test harness, and local packaging details to the implementer.

## First three experiments

| Request | What the reviewer should be able to predict | Small change at the prompt |
| --- | --- | --- |
| Show the last five commits touching a given file. | One Git invocation works for a path containing spaces or starting with a dash. No files change. | Include the author in each line. |
| Give me a function to jump to the root of the current Git worktree. | It changes the caller's directory, including for a root with spaces and an apostrophe. Outside a worktree it fails and leaves the directory alone. | Print the destination only after a successful jump. |
| Read a JSON array of records with string `path` and boolean `changed` fields. Pass the changed paths to a supplied tool in one invocation. | Paths keep their order and exact argument boundaries, including spaces, a literal star, and a newline. Empty selections and malformed JSON never launch the tool. Bad input and tool failures are visible to the caller. | Preview the selected paths as JSON instead of running the tool. |

Use disposable repositories and a harmless argument recorder. Specify the
input and expected behavior in neutral language before showing any solution.
The first task is a control. If both shells make it equally easy, record
that. The second exercises the boundary between a script and a live session.
The third tests whether the reader can follow data into a Unix process.

## How to learn from the results

Keep two comparisons separate. Give fresh agents the same task in rcrs
with and without the plugin to see what the guidance changes. Compare a
working rcrs solution with idiomatic Bash for the same task to study the
language. For the rcrs pair, give both agents the same binary, built-in
help, and access to the same project language documentation. Only one gets
the plugin, including its reference material. This tests the benefit of
installing the whole package. Allow the same external tools and record
the interpreter, model, available documentation, and any repairs. Keep
worked solutions out of the baseline context.

Check the first answer and the edited answer against the same fixtures.
For human review, ask the reader to predict the arguments, side effects,
and failure behavior before running the code, then try the follow-up edit.
Record where they hesitated or needed help. Keep human observations distinct
from agent judgments and automated results. A shorter answer alone proves
little. Preserve counterexamples and turn recurring mistakes into a focused
example, a reference correction, or a separate language issue.

Version one is ready when the plugin is discoverable in a local test,
its packaged examples pass syntax and behavior checks outside the source
tree, and the three tasks have reproducible fixtures, expected results,
follow-up prompts, and a lightweight place to record findings.

For the initial trial, run the worktree jump and its follow-up edit with
three fresh agent contexts using the same model. Use Bash, unassisted
rcrs, and rcrs with the plugin. Record first attempts and any repairs.
Distinguish a skill loaded explicitly for a trial from automatic discovery
in the host. A familiar example is a regression check. Human trials and
unseen tasks can follow after delivery. Report untested conditions and
reserve conclusions about ease of review and broader language advantages
until there is direct evidence.
