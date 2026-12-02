#!/usr/bin/env python3
"""Compare the imported execution fixtures with a pinned plan9port binary."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile


UPSTREAM = Path(__file__).resolve().parent / "upstream" / "enzv-rc"
SIMPLE_CASE = re.compile(
    r'^\s*\{name: "([^"]+\.rc)"(?:, args: \[\]string\{([^}]+)\})?\},$', re.M
)
SETUPS = {
    "simple_path_custom_script.rc": {"bin/hello": 'echo script-ok "$@"'},
    "simple_slash_command_path_semantics.rc": {
        "bin/hello": 'echo bin-hello "$@"',
        "hello": 'echo dot-hello "$@"',
    },
}


def run(binary, plan9, name, arguments):
    with tempfile.TemporaryDirectory(prefix="rcrs-reference-") as tmp:
        directory = Path(tmp).resolve()
        (directory / "case.rc").write_bytes((UPSTREAM / "testdata" / name).read_bytes())
        (directory / "home").mkdir()
        for relative, source in SETUPS.get(name, {}).items():
            path = directory / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"#!/bin/sh\n{source}\n")
            path.chmod(0o755)
        env = {
            "PATH": "/usr/bin:/bin",
            "HOME": str(directory / "home"),
            "TMPDIR": str(directory),
            "PLAN9": str(plan9),
            "LC_ALL": "C",
            "RCRS_COMPAT": "1",
        }
        result = subprocess.run(
            [binary, "./case.rc", *arguments],
            cwd=directory,
            env=env,
            capture_output=True,
            timeout=10,
        )
        # Temporary directory prefixes and the shell's own name are host
        # context. Preserve the diagnostic body for compatibility checks.
        stdout = result.stdout.replace(os.fsencode(directory), b"<tmp>")
        stderr = result.stderr.replace(os.fsencode(directory), b"<tmp>")
        stderr = re.sub(rb"(?m)^(?:rc \([^)]+\)|rcrs): ", b"<shell>: ", stderr)
        if name == "procsub_write.rc":
            # The descriptor number belongs to the implementation. On hosts
            # where reopening the pipe is denied, compare the actual reason.
            stderr = re.sub(
                rb"(?m)^(?:<shell>: )?/dev/fd/\d+: (?:rc \([^)]+\): )?",
                b"<process-substitution>: ",
                stderr,
            )
        return result.returncode, stdout, stderr


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rcrs", type=Path)
    parser.add_argument("plan9", type=Path, help="plan9port checkout or installation")
    parser.add_argument("--fixture", action="append", help="run one named fixture")
    options = parser.parse_args()
    plan9 = options.plan9.resolve()
    reference = plan9 / "bin" / "rc"
    candidate = options.rcrs.resolve()
    for binary in [reference, candidate]:
        if not os.access(binary, os.X_OK):
            parser.error(f"{binary} is not executable")

    cases = {
        name: re.findall(r'"([^"]+)"', args)
        for name, args in SIMPLE_CASE.findall((UPSTREAM / "ref_test.go").read_text())
    }
    cases.update({name: [] for name in SETUPS})
    if options.fixture:
        for name in options.fixture:
            if name not in cases:
                parser.error(f"unknown execution fixture {name}")
        cases = {name: cases[name] for name in options.fixture}

    failures = 0
    for name, args in cases.items():
        try:
            expected = run(reference, plan9, name, args)
            actual = run(candidate, plan9, name, args)
        except subprocess.TimeoutExpired as error:
            print(f"{name}: {error.cmd[0]} timed out")
            failures += 1
            continue
        if expected != actual:
            print(f"{name}\n  plan9port: {expected!r}\n       rcrs: {actual!r}")
            failures += 1
    print(f"{len(cases) - failures}/{len(cases)} plan9port execution fixtures matched")
    return int(failures != 0)


if __name__ == "__main__":
    raise SystemExit(main())
