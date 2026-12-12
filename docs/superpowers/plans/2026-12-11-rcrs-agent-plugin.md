# rcrs agent plugin implementation plan

> **For agentic workers:** Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task by task. Checkboxes track each step.

**Goal:** Help agents write small, reviewable rcrs helpers and give us a repeatable way to evaluate the advice.

**Architecture:** Ship one portable skill with a Codex marketplace entry. A separate test driver runs the packaged examples and accepts replacement functions for the three-way trial.

**Tech stack:** Native rcrs, Git, Bash, Python 3 standard library, Codex CLI.

**Spec:** [Writing rcrs with an agent](../specs/2026-12-11-rcrs-agent-plugin-design.md)

## Global constraints

- Use native Plan9Port mode from this checkout. Keep the installed skill independent of the checkout.
- Run sample effects in temporary directories. Leave the user's startup files and plugin configuration alone.
- Keep instructions, executable evidence, agent observations, and future human observations distinguishable.

## Review focus

- A name beginning with a dash or containing a wildcard must reach Git literally.
- Failed root discovery must leave the caller in place, even when HOME exists.
- A path containing a newline must survive JSON input as one argument.
- Empty selections and invalid input must never invoke a tool.
- An installed example must work from an unrelated directory.

## Task 1. Establish the baseline and runnable contracts

**Files:** `experiments/rcrs-agent/{README.md,check.py}`, `plugins/rcrs/skills/writing-rcrs/examples/{history.rc,jump.rc,changed.rc}`.

- [x] Give fresh Bash and rcrs agents the same jump request followed by the same edit. Save their first attempts before repairs, without exposing examples.
- [x] Write the fixture driver. Run `python3 experiments/rcrs-agent/check.py` after `cargo build --locked`. Confirm it fails with missing examples.
- [x] Exercise history against six commits and a decoy file, check the last five subjects and author variation. Source `jump.rc`, call `workroot` from a nested directory and outside Git, then check status, output, and actual caller directory. Accept `--jump FILE --shell PATH` and `--print` for candidate functions.
- [x] Pass JSON on stdin to `changed.rc TOOL` or `changed.rc --preview`. Record exact arguments in order, check one invocation, no calls for empty or invalid input, nonzero tool failure, and equivalent preview JSON.
- [x] Implement the three examples. Check syntax and run the driver from outside the checkout. Record the neutral prompts and the expected behavior in the experiment README.
- [x] Commit the executable examples and their fixtures together.

## Task 2. Package the writing skill

**Files:** `.agents/plugins/marketplace.json`, `plugins/rcrs/{plugin.json,README.md}`, `plugins/rcrs/skills/writing-rcrs/{SKILL.md,references/*.md}`, top-level `README.md`.

- [x] Use an isolated temporary Codex home to check for `rcrs@rcrs-local`. Confirm the absent package cannot be discovered before adding the manifests.
- [x] Write the short decision guide and focused references from the design. Cover native and classic modes, scope, arguments, data flow, failures, and safe verification. Link package-relative examples. Check language claims with local help and runnable probes.
- [x] Add the portable manifest and repository marketplace entry. Document installation, invocation, troubleshooting, and a link to the experiments. Add a compatibility manifest only if the tested CLI requires it.
- [x] With temporary HOME and CODEX_HOME, run `codex plugin marketplace add`, `codex plugin add rcrs@rcrs-local`, and `codex plugin list --json`. Verify installed files and rerun the driver against the installed package via `--plugin DIR`.
- [ ] Commit the package and docs.

## Task 3. Test the guidance and record the comparison

**Files:** `experiments/rcrs-agent/results.md` and any focused corrections to the previous tasks.

- [x] Run the same jump trial and follow-up with a fresh agent using the installed skill. Keep model, runtime, external tools, and rcrs language documentation access consistent.
- [x] Run all submitted functions through the candidate interface above. Record first attempts, edits, repairs, host details, and limits. Include a blank human review exercise and reserve conclusions about human effort.
- [x] Review the full change, fix material issues, rerun the package checks and relevant Cargo tests, and report remaining limitations.
- [ ] Commit the results separately and verify the final commit scope.
