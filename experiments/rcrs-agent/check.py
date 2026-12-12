"""Exercise the shipped examples or a trusted candidate workroot function."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def run(*args, cwd, stdin="", success=True, env=None, quiet=False):
    result = subprocess.run(args, cwd=cwd, input=stdin, capture_output=True,
                            text=True, timeout=10, env=env)
    if (result.returncode == 0) != success:
        raise AssertionError(f"{args}: exit {result.returncode}, stderr {result.stderr!r}")
    if quiet:
        expect(result.stderr, "", "unexpected diagnostic")
    return result.stdout


def expect(got, want, case):
    if got != want:
        raise AssertionError(f"{case}: expected {want!r}, got {got!r}")


def history(shell, script, repo):
    name = "-reader's notes*.txt"
    for number in range(1, 7):
        (repo / name).write_text(str(number))
        run("git", "add", "--", name, cwd=repo)
        run("git", "commit", "-qm", f"change {number}", cwd=repo)
    (repo / name.replace("*", "X")).touch()
    run("git", "add", "-A", cwd=repo)
    run("git", "commit", "-qm", "decoy", cwd=repo)
    for extra, prefix in [([], ""), (["%an %s"], "Reader ")]:
        output = run(shell, script, name, *extra, cwd=repo)
        subjects = [f"{prefix}change {number}\n" for number in range(6, 1, -1)]
        expect(output, "".join(subjects), "log")
    run(shell, script, cwd=repo, success=False)
    expect(run("git", "status", "--porcelain", cwd=repo), "", "history side effects")
    print("PASS history and author edit")


def jump(shell, script, repo, show):
    # Source and observe the result in the same shell. The probe works in both languages.
    nested = repo / "nested"
    nested.mkdir()
    outer = repo.parent
    outside = outer / "outside"
    outside.mkdir()
    fake = outer / "fake"
    fake.mkdir()
    git = fake / "git"
    git.write_text('#!/bin/sh\necho "$GIT_OUTPUT"\nexit "$GIT_STATUS"\n')
    git.chmod(0o755)
    for label, start, dest, succeeds in [
        ("nested", nested, repo, True),
        ("already at root", repo, repo, True),
        ("outside", outside, outside, False),
        ("failed cd", nested, nested, False),
        ("failed git with output", nested, nested, False),
    ]:
        shutil.copyfile(script, start / "candidate")
        env = os.environ.copy()
        if label in ("failed cd", "failed git with output"):
            env["PATH"] = str(fake) + os.pathsep + env["PATH"]
            env["GIT_OUTPUT"] = str(outer / "missing" if label == "failed cd" else repo)
            env["GIT_STATUS"] = "0" if label == "failed cd" else "1"
        probe = """. ./candidate || exit 2
workroot && echo ok || echo fail
/bin/pwd
"""
        output = run(shell, "-c", probe, cwd=start, env=env, quiet=succeeds)
        printed = f"{dest}\n" if succeeds and show else ""
        status = "ok" if succeeds else "fail"
        expect(output, f"{printed}{status}\n{dest}\n", label)
    print("PASS workroot" + (" with destination" if show else ""))


def changed(shell, script, folder):
    tool = folder / "record args"
    log = folder / "calls"
    tool.write_text("""#!/usr/bin/env python3
import json, os, sys
with open('calls', 'a') as out:
    print(json.dumps(sys.argv[1:]), file=out)
sys.exit(int(os.getenv('TOOL_STATUS', '0')))
""")
    tool.chmod(0o755)
    paths = ["one file", "it's here", "*", "two\nlines", "-n", "", "one file"]
    rows = [{"path": path, "changed": True} for path in paths]
    skip = {"path": "skip", "changed": False}
    rows.insert(2, skip)
    data = json.dumps(rows)
    bad_rows = [{"path": "bad\0name", "changed": False},
                {"path": "bad\0name", "changed": True},
                {"changed": False}, {"changed": True, "path": 7},
                {"path": "skip", "changed": "false"}, {"path": "skip"}]
    invalid = ["[{", "{}"] + [json.dumps([rows[0], row]) for row in bad_rows]
    for source in invalid:
        for action in (tool, "--preview"):
            output = run(shell, script, action, cwd=folder, stdin=source, success=False)
            expect(output, "", "unexpected output on bad input")
            expect(log.exists(), False, f"unexpected call for {source}")
    for source in ("[]", json.dumps([skip])):
        run(shell, script, tool, cwd=folder, stdin=source)
        expect(log.exists(), False, f"unexpected call for {source}")
    for source, expected in [(data, paths), ("[]", [])]:
        preview = run(shell, script, "--preview", cwd=folder, stdin=source)
        expect(json.loads(preview), expected, "preview")
        expect(log.exists(), False, "preview side effects")
    for status in (0, 7):
        run(shell, script, tool, cwd=folder, stdin=data, success=status == 0,
            env=dict(os.environ, TOOL_STATUS=str(status)))
        expect([json.loads(line) for line in log.read_text().splitlines()], [paths], "argv")
        log.unlink()
    # A supplied executable can share a name with a shell function.
    tool.rename(folder / "deliver")
    run(shell, script, "deliver", cwd=folder, stdin=data,
        env=dict(os.environ, PATH=str(folder) + os.pathsep + os.environ["PATH"]))
    expect(json.loads(log.read_text()), paths, "executable lookup")
    print("PASS changed paths, empty selection, bad input, tool failure and preview")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plugin", type=Path, default=ROOT / "plugins/rcrs")
    parser.add_argument("--shell", type=Path, default=ROOT / "target/debug/rcrs")
    parser.add_argument("--jump", type=Path, help="test only this trusted workroot definition")
    parser.add_argument("--print", action="store_true", help="expect the follow-up edit")
    args = parser.parse_args()
    if args.print and not args.jump:
        parser.error("--print requires --jump")
    shell = args.shell.resolve(strict=True)
    examples = args.plugin.resolve() / "skills/writing-rcrs/examples"
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp).resolve()
        repo = folder / "reader's worktree"
        repo.mkdir()
        path = os.environ["PATH"]
        os.environ.clear()
        os.environ.update(PATH=path, HOME=str(folder), GIT_CONFIG_NOSYSTEM="1",
                          GIT_CEILING_DIRECTORIES=str(folder), GIT_AUTHOR_NAME="Reader",
                          GIT_COMMITTER_NAME="Reader", GIT_AUTHOR_EMAIL="test@example.org",
                          GIT_COMMITTER_EMAIL="test@example.org")
        run("git", "init", "-q", cwd=repo)
        if args.jump:
            jump(shell, args.jump.resolve(strict=True), repo, args.print)
            return
        for name in ("history.rc", "jump.rc", "changed.rc"):
            run(shell, "--check", examples / name, cwd=folder)
        history(shell, examples / "history.rc", repo)
        jump(shell, examples / "jump.rc", repo, False)
        changed(shell, examples / "changed.rc", folder)


if __name__ == "__main__":
    main()
