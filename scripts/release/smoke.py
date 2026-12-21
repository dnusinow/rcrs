#!/usr/bin/env python3
"""Exercise an actual release archive outside the checkout."""
import argparse
import os
from pathlib import Path
import pty
import re
import select
import signal
import subprocess
import sys
import tempfile
import time


def run(*args, env, cwd):
    return subprocess.check_output(args, env=env, cwd=cwd, text=True)


def interactive(binary, menu, env, cwd):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execve(binary, [str(binary)], env)

    transcript = bytearray()

    def expect(marker, timeout=20):
        deadline = time.monotonic() + timeout
        while marker not in transcript:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([fd], [], [], remaining)[0]:
                raise AssertionError(f"Missing {marker!r}: {bytes(transcript[-4000:])!r}")
            chunk = os.read(fd, 8192)
            if not chunk:
                raise AssertionError(f"PTY closed: {transcript!r}")
            transcript.extend(chunk)

    def send(command):
        os.write(fd, command)

    try:
        # The startup profile selects the classic rc prompt.
        expect(b"% ")
        transcript.clear()
        quoted_menu = "'" + str(menu).replace("'", "''") + "'"
        send(f". {quoted_menu}\r".encode())
        expect(b"% ")
        transcript.clear()
        send(b"menu show picker.editor-actions\r")
        expect(b"'frontend' 'palette'")
        transcript.clear()
        # Open the palette, search for an editor action and accept it.
        send(b"\x1bx")
        send(b"beginning-of-line")
        expect(b"Actions > beginning-of-line")
        transcript.clear()
        send(b"\r")
        expect(b"% ")
        transcript.clear()
        send(b"echo PACKAGING_READY\r")
        expect(b"\x1b[?2004lPACKAGING_READY\r\n")
        transcript.clear()
        (cwd / "packaging-completion-file").touch()
        send(b"echo packaging-comp\t\r")
        expect(b"\x1b[?2004lpackaging-completion-file\r\n")
        transcript.clear()
        # One foreground process reports readiness after its SIGINT handler
        # has been installed. A separate echo could still own the terminal.
        python = "'" + sys.executable.replace("'", "''") + "'"
        foreground_script = 'import time; print("PACKAGING_SLEEP", flush=True); time.sleep(30)'
        send(f"{python} -c '{foreground_script}'\r".encode())
        expect(b"\x1b[?2004lPACKAGING_SLEEP\r\n")
        # Wait for the foreground child to take the terminal before sending Ctrl-C.
        deadline = time.monotonic() + 10
        while (group := os.tcgetpgrp(fd)) <= 0 or group == pid:
            if time.monotonic() >= deadline:
                raise AssertionError("Foreground job did not take the terminal")
            time.sleep(0.01)
        transcript.clear()
        send(b"\x03")
        expect(b"\x1b[?2004h")
        transcript.clear()
        send(b"echo PACKAGING_RESUMED\r")
        expect(b"\x1b[?2004lPACKAGING_RESUMED\r\n")
        transcript.clear()
        send(b"exit\r")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            finished, status = os.waitpid(pid, os.WNOHANG)
            if finished:
                pid = None
                assert os.waitstatus_to_exitcode(status) == 0, status
                return
            time.sleep(0.05)
        raise AssertionError(f"Shell did not exit: {transcript!r}")
    finally:
        os.close(fd)
        if pid is not None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    archive = args.archive.resolve()
    with tempfile.TemporaryDirectory(prefix="rcrs-release-") as directory:
        root = Path(directory)
        home = root / "home"
        home.mkdir()
        prefix = root / "install with spaces"
        env = {
            "HOME": str(home),
            "PATH": f"{prefix}/bin:{os.defpath}",
            "TERM": "xterm-256color",
            "LC_ALL": "C",
            "XDG_CONFIG_HOME": str(home / "config"),
            "XDG_STATE_HOME": str(home / "state"),
        }
        extracted = root / "extracted"
        extracted.mkdir()
        run("tar", "-xzf", str(archive), "-C", str(extracted), env=env, cwd=root)
        package, = extracted.iterdir()
        installer = package / "install.sh"

        def install(*extra):
            return run("sh", str(installer), "--prefix", str(prefix), *extra, env=env, cwd=root)

        binary = prefix / "bin/rcrs"
        binary.parent.mkdir(parents=True)
        binary.write_text("existing executable")
        result = subprocess.run(
            ["sh", str(installer), "--prefix", str(prefix)],
            env=env, cwd=root, capture_output=True, text=True,
        )
        assert result.returncode != 0 and "Existing installation" in result.stderr
        assert binary.read_text() == "existing executable"
        binary.unlink()

        print(install().strip())
        version = run(binary, "--version", env=env, cwd=root).strip()
        assert archive.name.startswith(version.replace(" ", "-") + "-"), version
        assert run(binary, "-c", "echo hello", env=env, cwd=root) == "hello\n"
        manual = prefix / "share/man/man1/rcrs.1"
        assert manual.is_file()
        man_env = dict(env, MANPATH=str(prefix / "share/man"))
        manual_path = run("man", "-w", "rcrs", env=man_env, cwd=root)
        assert "rcrs.1" in manual_path, manual_path
        rendered = run("man", "-P", "cat", "rcrs", env=man_env, cwd=root)
        assert "SYNOPSIS" in re.sub(r".\x08", "", rendered)
        share = prefix / "share/rcrs"
        assert (share / "LICENSE").is_file()
        assert (share / "THIRD-PARTY.txt").is_file()
        assert "libc " in (share / "RUST-LICENSES.txt").read_text()
        for example in sorted((share / "menus").glob("*.rc")):
            run(binary, "--check", str(example), env=env, cwd=root)
        menu = share / "menus/palette.rc"
        assert menu.is_file()
        run(binary, "--init", env=env, cwd=root)
        config = home / "config/rcrs/rc"
        with config.open("a") as stream:
            stream.write("\ntheme use rc\n# packaging check\n")
        original = config.read_bytes()
        interactive(binary, menu, env, root)
        history = home / "state/rcrs/history"
        assert history.is_file() and history.stat().st_size > 0
        history_bytes = history.read_bytes()

        print(install().strip())
        run(binary, "--init", env=env, cwd=root)
        assert config.read_bytes() == original
        assert history.read_bytes() == history_bytes
        print(install("--uninstall").strip())
        assert not binary.exists() and not manual.exists() and not share.exists()
        assert config.read_bytes() == original
        assert history.read_bytes() == history_bytes

        run("sh", str(installer), env=env, cwd=root)
        default_binary = home / ".local/bin/rcrs"
        assert run(default_binary, "--version", env=env, cwd=root).strip() == version
        run("sh", str(installer), "--uninstall", env=env, cwd=root)
        assert not default_binary.exists()
        print(f"Verified {version}: manual, menus, terminal, upgrade and removal")


if __name__ == "__main__":
    main()
