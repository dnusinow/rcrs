#!/usr/bin/env python3
"""Antigravity (agy) lifecycle hook adapter for Beads (bd).

Mirrors the Claude Code, Codex, and Cursor Beads hooks for Antigravity:
  - SessionStart: injects `bd prime` workflow context and persistent memories.
  - PreInvocation: fast no-op on normal model calls; bootstraps resumed sessions
    that missed SessionStart, and re-injects `bd prime` once after context
    compaction (detected via transcript compaction/checkpoint entries, step-count
    shrinkage, or an explicit `/compact` turn).

Always emits strict Antigravity protojson on stdout and fails open with `{}` if
`bd` is unavailable or the workspace has no Beads database.
"""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

COMPACTION_TYPE_TOKENS = ("COMPACT", "CHECKPOINT", "SUMMAR")
COMPACTION_PREFIX = (
    "[Beads] Context was compacted. Restored bd workflow context below.\n\n"
)


def emit(obj: dict[str, Any]) -> None:
    json.dump(obj, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")


def inject_system_message(text: str) -> dict[str, Any]:
    return {
        "injectSteps": [
            {
                "systemMessage": {
                    "systemMessage": text,
                }
            }
        ]
    }


def resolve_workdir(payload: dict[str, Any]) -> Path:
    cwd = payload.get("cwd")
    if isinstance(cwd, str) and cwd:
        p = Path(cwd)
        if p.is_dir():
            return p

    workspace_paths = payload.get("workspacePaths")
    if isinstance(workspace_paths, list):
        for raw in workspace_paths:
            if isinstance(raw, str) and raw:
                p = Path(raw)
                if p.is_dir():
                    return p

    # Fallback: .agents/hooks/beads-hook.py -> repository root
    return Path(__file__).resolve().parent.parent.parent


def state_file_path(payload: dict[str, Any]) -> Path | None:
    artifact_dir = payload.get("artifactDirectoryPath")
    if isinstance(artifact_dir, str) and artifact_dir:
        return Path(artifact_dir) / "scratch" / ".beads_hook_state.json"

    conversation_id = payload.get("conversationId")
    if isinstance(conversation_id, str) and conversation_id:
        digest = hashlib.sha256(conversation_id.encode("utf-8")).hexdigest()[:16]
        return Path(tempfile.gettempdir()) / f"beads-agy-hook-{digest}.json"

    return None


def load_state(path: Path | None, conversation_id: str) -> dict[str, Any]:
    if path is None:
        return {}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    if not isinstance(data, dict):
        return {}
    if conversation_id and data.get("conversationId") != conversation_id:
        return {}
    return data


def save_state(path: Path | None, state: dict[str, Any]) -> None:
    if path is None:
        return
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp_path = path.with_suffix(f".tmp.{os.getpid()}")
        tmp_path.write_text(json.dumps(state), encoding="utf-8")
        os.replace(tmp_path, path)
    except OSError:
        pass


def get_file_size(path_str: str) -> int:
    if not path_str:
        return 0
    try:
        return os.path.getsize(path_str)
    except OSError:
        return 0


def entry_is_compaction(entry: dict[str, Any]) -> bool:
    step_type = str(entry.get("type", "")).upper()
    if any(token in step_type for token in COMPACTION_TYPE_TOKENS):
        return True

    source = str(entry.get("source", "")).upper()
    if source not in ("USER_EXPLICIT", "MODEL"):
        content = entry.get("content")
        if isinstance(content, str) and "<CONTEXT_SUMMARY>" in content:
            return True

    return False


def detect_transcript_compaction(
    transcript_path: str, prev_offset: int
) -> tuple[bool, int]:
    if not transcript_path:
        return False, prev_offset

    try:
        size = os.path.getsize(transcript_path)
    except OSError:
        return False, prev_offset

    if prev_offset < 0:
        return False, size

    shrank = size < prev_offset
    start_offset = 0 if shrank else prev_offset
    if size == start_offset:
        return False, size

    try:
        with open(transcript_path, "rb") as fh:
            fh.seek(start_offset)
            chunk = fh.read(size - start_offset)
    except OSError:
        return False, prev_offset

    # Only advance past complete newline-terminated JSON lines.
    last_nl = chunk.rfind(b"\n")
    if last_nl == -1:
        return False, start_offset

    complete = chunk[: last_nl + 1]
    new_offset = start_offset + len(complete)

    compacted = False
    for raw_line in complete.splitlines():
        raw_line = raw_line.strip()
        if not raw_line:
            continue
        try:
            entry = json.loads(raw_line.decode("utf-8", errors="replace"))
        except ValueError:
            continue
        if isinstance(entry, dict) and entry_is_compaction(entry):
            compacted = True
            break

    return compacted, new_offset


def run_bd_prime(workdir: Path) -> str | None:
    bd_bin = shutil.which("bd")
    if not bd_bin:
        return None
    try:
        proc = subprocess.run(
            [bd_bin, "-C", str(workdir), "prime"],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None

    if proc.returncode != 0:
        return None

    output = proc.stdout.strip()
    return output or None


def handle_session_start(payload: dict[str, Any]) -> dict[str, Any]:
    conversation_id = str(payload.get("conversationId") or "")
    transcript_path = str(payload.get("transcriptPath") or "")
    workdir = resolve_workdir(payload)
    spath = state_file_path(payload)

    prime_text = run_bd_prime(workdir)
    state = {
        "conversationId": conversation_id,
        "primed": prime_text is not None,
        "hasBeads": prime_text is not None,
        "lastNumSteps": 0,
        "lastTranscriptOffset": get_file_size(transcript_path),
        "compactionCount": 0,
    }
    save_state(spath, state)

    if prime_text:
        return inject_system_message(prime_text)
    return {}


def handle_pre_invocation(payload: dict[str, Any]) -> dict[str, Any]:
    conversation_id = str(payload.get("conversationId") or "")
    transcript_path = str(payload.get("transcriptPath") or "")
    invocation_num = payload.get("invocationNum")
    initial_num_steps = payload.get("initialNumSteps")
    last_user_input = str(payload.get("lastUserInput") or "").strip()

    spath = state_file_path(payload)
    state = load_state(spath, conversation_id)

    if state.get("hasBeads") is False:
        return {}

    if not state.get("primed"):
        workdir = resolve_workdir(payload)
        prime_text = run_bd_prime(workdir)
        new_state = {
            "conversationId": conversation_id,
            "primed": prime_text is not None,
            "hasBeads": prime_text is not None,
            "lastNumSteps": (
                initial_num_steps if isinstance(initial_num_steps, int) else 0
            ),
            "lastTranscriptOffset": get_file_size(transcript_path),
            "compactionCount": 0,
        }
        save_state(spath, new_state)
        if prime_text:
            return inject_system_message(prime_text)
        return {}

    prev_offset = state.get("lastTranscriptOffset")
    if not isinstance(prev_offset, int):
        prev_offset = -1

    prev_steps = state.get("lastNumSteps")
    if not isinstance(prev_steps, int):
        prev_steps = None

    transcript_compacted, new_offset = detect_transcript_compaction(
        transcript_path, prev_offset
    )
    steps_dropped = (
        isinstance(initial_num_steps, int)
        and prev_steps is not None
        and initial_num_steps < prev_steps
    )
    slash_compact = invocation_num == 0 and (
        last_user_input == "/compact" or last_user_input.startswith("/compact ")
    )

    state_changed = False
    if new_offset != prev_offset:
        state["lastTranscriptOffset"] = new_offset
        state_changed = True
    if isinstance(initial_num_steps, int) and initial_num_steps != prev_steps:
        state["lastNumSteps"] = initial_num_steps
        state_changed = True

    if transcript_compacted or steps_dropped or slash_compact:
        workdir = resolve_workdir(payload)
        prime_text = run_bd_prime(workdir)
        state["compactionCount"] = int(state.get("compactionCount", 0)) + 1
        save_state(spath, state)
        if prime_text:
            return inject_system_message(COMPACTION_PREFIX + prime_text)
        return {}

    if state_changed:
        save_state(spath, state)
    return {}


def main() -> int:
    try:
        raw = sys.stdin.read()
        payload = json.loads(raw) if raw.strip() else {}
    except (OSError, ValueError):
        emit({})
        return 0

    if not isinstance(payload, dict):
        emit({})
        return 0

    event = payload.get("hookEventName", "")
    if event == "SessionStart":
        emit(handle_session_start(payload))
    elif event == "PreInvocation":
        emit(handle_pre_invocation(payload))
    else:
        emit({})
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
