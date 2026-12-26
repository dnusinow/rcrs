#!/usr/bin/env python3
"""Offline verification harness for the pure-rcrs apkg collaboration kit."""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
APKG_DIR = REPO_ROOT / "examples" / "apkg"
CORE_RC = APKG_DIR / "core.rc"
PREVIEW_RC = APKG_DIR / "preview.rc"
BROWSE_RC = APKG_DIR / "browse.rc"
ENDPOINTS_RC = APKG_DIR / "endpoints.rc"
ASK_RC = APKG_DIR / "ask.rc"
PRODUCERS_RC = APKG_DIR / "producers.rc"
APKG_RC = APKG_DIR / "apkg.rc"
README_MD = APKG_DIR / "README.md"
SCHEMA_PATH = APKG_DIR / "bundle.schema.json"
STRICT_SCHEMA_PATH = APKG_DIR / "bundle.strict.schema.json"
PLUGIN_DIR = REPO_ROOT / "plugins" / "rcrs"
SKILL_MD = PLUGIN_DIR / "skills" / "apkg" / "SKILL.md"
BUNDLE_CONTRACT_MD = PLUGIN_DIR / "skills" / "apkg" / "references" / "bundle-contract.md"
PLUGIN_README_MD = PLUGIN_DIR / "README.md"
PLUGIN_JSON = PLUGIN_DIR / "plugin.json"
CLAUDE_PLUGIN_JSON = PLUGIN_DIR / ".claude-plugin" / "plugin.json"
TRIAL_README_MD = REPO_ROOT / "experiments" / "apkg-trial" / "README.md"

ALL_TARGETS = (
    "core",
    "preview",
    "browse",
    "endpoints",
    "ask",
    "producers",
    "skill",
)


def rc_quote(value: str) -> str:
    return "'" + value.replace("'", "''") + "'"


def run_rcrs(
    shell: str,
    script: str,
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    merged_env = os.environ.copy()
    if env:
        merged_env.update(env)
    return subprocess.run(
        [shell, "--clean"],
        input=script,
        text=True,
        capture_output=True,
        cwd=str(cwd or REPO_ROOT),
        env=merged_env,
        timeout=20,
    )


def assert_ok(proc: subprocess.CompletedProcess[str], context: str) -> None:
    if proc.returncode != 0:
        raise AssertionError(
            f"{context} failed (exit {proc.returncode})\n"
            f"stdout:\n{proc.stdout}\n"
            f"stderr:\n{proc.stderr}"
        )


def assert_fail(proc: subprocess.CompletedProcess[str], context: str) -> None:
    if proc.returncode == 0:
        raise AssertionError(
            f"{context} unexpectedly succeeded (exit 0)\n"
            f"stdout:\n{proc.stdout}\n"
            f"stderr:\n{proc.stderr}"
        )


def assert_eq(actual: object, expected: object, context: str) -> None:
    if actual != expected:
        raise AssertionError(
            f"{context}: expected {expected!r}, got {actual!r}"
        )


def assert_true(cond: bool, context: str) -> None:
    if not cond:
        raise AssertionError(context)


def check_schemas() -> None:
    assert_true(SCHEMA_PATH.is_file(), f"missing {SCHEMA_PATH}")
    assert_true(STRICT_SCHEMA_PATH.is_file(), f"missing {STRICT_SCHEMA_PATH}")

    schema = json.loads(SCHEMA_PATH.read_text(encoding="utf-8"))
    strict = json.loads(STRICT_SCHEMA_PATH.read_text(encoding="utf-8"))

    required_root = {"schema_version", "title", "summary", "kind", "items"}
    assert_true(
        required_root.issubset(set(schema.get("required", []))),
        f"bundle.schema.json missing required fields: {required_root}",
    )
    assert_true(
        required_root.issubset(set(schema.get("properties", {}).keys())),
        "bundle.schema.json missing root properties",
    )
    assert_eq(
        schema["properties"]["schema_version"].get("const"),
        1,
        "bundle.schema.json schema_version const",
    )
    assert_eq(
        set(schema["properties"]["kind"].get("enum", [])),
        {"review", "explore", "files", "options", "generic"},
        "bundle.schema.json kind enum",
    )
    item_schema = schema["properties"]["items"]["items"]
    assert_eq(
        item_schema.get("additionalProperties"),
        True,
        "bundle.schema.json item additionalProperties",
    )
    assert_true(
        {"id", "label"}.issubset(set(item_schema.get("required", []))),
        "bundle.schema.json item required fields",
    )

    assert_eq(
        strict.get("additionalProperties"),
        False,
        "bundle.strict.schema.json root additionalProperties",
    )
    strict_props = strict.get("properties", {})
    assert_true(
        required_root.issubset(set(strict_props.keys())),
        "bundle.strict.schema.json missing root properties",
    )
    assert_eq(
        set(strict.get("required", [])),
        set(strict_props.keys()),
        "bundle.strict.schema.json all root keys must be required",
    )
    for opt_key in ("cwd", "created_at", "source", "script"):
        assert_true(
            opt_key in strict_props and "null" in strict_props[opt_key].get("type", []),
            f"bundle.strict.schema.json {opt_key} must be nullable",
        )

    strict_item = strict_props["items"]["items"]
    assert_eq(
        strict_item.get("additionalProperties"),
        False,
        "bundle.strict.schema.json item additionalProperties",
    )
    strict_item_props = strict_item.get("properties", {})
    assert_eq(
        set(strict_item.get("required", [])),
        set(strict_item_props.keys()),
        "bundle.strict.schema.json all item keys must be required",
    )
    for opt_key in ("group", "detail", "path", "line", "end_line", "tags"):
        assert_true(
            opt_key in strict_item_props
            and "null" in strict_item_props[opt_key].get("type", []),
            f"bundle.strict.schema.json item.{opt_key} must be nullable",
        )

    action_schema = strict_item_props["action"]
    action_branches = action_schema.get("anyOf", [])
    obj_branches = [b for b in action_branches if b.get("type") == "object"]
    null_branches = [b for b in action_branches if b.get("type") == "null"]
    assert_true(
        len(obj_branches) == 1 and len(null_branches) == 1,
        "bundle.strict.schema.json item.action must allow object or null",
    )
    act_obj = obj_branches[0]
    assert_eq(
        act_obj.get("additionalProperties"),
        False,
        "bundle.strict.schema.json action additionalProperties",
    )
    assert_eq(
        set(act_obj.get("required", [])),
        {"op", "from", "to", "argv"},
        "bundle.strict.schema.json action required keys",
    )
    for k in ("op", "from", "to", "argv"):
        assert_true(
            "null" in act_obj["properties"][k].get("type", []),
            f"bundle.strict.schema.json action.{k} must be nullable",
        )


def test_core(shell: str) -> None:
    # 1. Schema validation
    check_schemas()

    # 2. Syntax check
    assert_true(CORE_RC.is_file(), f"missing {CORE_RC}")
    chk = subprocess.run(
        [shell, "--check", str(CORE_RC)],
        text=True,
        capture_output=True,
        timeout=20,
    )
    assert_ok(chk, "rcrs --check core.rc")

    with tempfile.TemporaryDirectory(prefix="apkg-core-test-") as tmp:
        tmp_path = Path(tmp)
        store_dir = tmp_path / "store"
        ws_a = tmp_path / "workspace-a"
        ws_b = tmp_path / "workspace-b"
        ws_a_sub = ws_a / "sub"
        ws_a_sibling = tmp_path / "workspace-a-other"
        for d in (ws_a_sub, ws_b, ws_a_sibling):
            d.mkdir(parents=True)

        env = {
            "RCRS_APKG_DIR": str(store_dir),
            "RCRS_APKG_BIN": shell,
            "RCRS_APKG_ROOT": str(APKG_DIR),
        }

        # 3. apkg:root resolution: repo root, examples/apkg, missing diagnostic, and preservation
        for auto_cwd in (REPO_ROOT, APKG_DIR):
            proc = run_rcrs(
                shell,
                f"""
. {rc_quote(str(CORE_RC))}
printf '%s\\n' $'apkg:root'
""",
                cwd=auto_cwd,
                env={"RCRS_APKG_DIR": str(store_dir), "RCRS_APKG_BIN": shell},
            )
            assert_ok(proc, f"apkg:root auto-resolve from {auto_cwd}")
            assert_eq(
                Path(proc.stdout.strip()).resolve(),
                APKG_DIR.resolve(),
                f"apkg:root from {auto_cwd}",
            )

        proc = run_rcrs(
            shell,
            f". {rc_quote(str(CORE_RC))}\n",
            cwd=ws_a,
            env={"RCRS_APKG_DIR": str(store_dir), "RCRS_APKG_BIN": shell},
        )
        assert_fail(proc, "apkg:root missing from unrelated dir")
        assert_true(
            "RCRS_APKG_ROOT" in proc.stderr and "return outside" not in proc.stderr,
            f"expected clean apkg:root diagnostic, got: {proc.stderr!r}",
        )

        preset_root = tmp_path / "preset-root"
        preset_root.mkdir()
        proc = run_rcrs(
            shell,
            f"""
namespace apkg {{ root={rc_quote(str(preset_root))} }}
. {rc_quote(str(CORE_RC))}
printf '%s\\n' $'apkg:root'
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:root preservation")
        assert_eq(proc.stdout.strip(), str(preset_root), "preserved apkg:root")

        # 4. apkg:store-dir creation with mode 0700
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:store-dir |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:store-dir create")
        assert_eq(json.loads(proc.stdout), str(store_dir), "store-dir value")
        mode = stat.S_IMODE(store_dir.stat().st_mode)
        assert_eq(mode, 0o700, "store-dir permissions must be 0700")

        # 5. Review Focus #2: symlinked store rejected (with and without trailing slash)
        real_target = tmp_path / "symlink-target"
        real_target.mkdir(mode=0o700)
        symlink_store = tmp_path / "symlink-store"
        symlink_store.symlink_to(real_target)
        for bad_val in (str(symlink_store), str(symlink_store) + "/"):
            proc = run_rcrs(
                shell,
                f"""
. {rc_quote(str(CORE_RC))}
apkg:store-dir
""",
                cwd=ws_a,
                env={"RCRS_APKG_DIR": bad_val, "RCRS_APKG_BIN": shell, "RCRS_APKG_ROOT": str(APKG_DIR)},
            )
            assert_fail(proc, f"symlink store-dir ({bad_val})")
            assert_true(
                "symlink" in proc.stderr.lower(),
                f"expected symlink diagnostic in stderr, got: {proc.stderr!r}",
            )
            assert_eq(
                list(real_target.iterdir()),
                [],
                "symlink target must remain untouched",
            )

        # 6. Review Focus #2: world-writable store (0777) rejected
        ww_store = tmp_path / "ww-store"
        ww_store.mkdir()
        os.chmod(ww_store, 0o777)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:store-dir
""",
            cwd=ws_a,
            env={"RCRS_APKG_DIR": str(ww_store), "RCRS_APKG_BIN": shell, "RCRS_APKG_ROOT": str(APKG_DIR)},
        )
        assert_fail(proc, "0777 store-dir")
        assert_true(
            "writ" in proc.stderr.lower() or "mode" in proc.stderr.lower(),
            f"expected writable/mode diagnostic in stderr, got: {proc.stderr!r}",
        )
        assert_eq(
            stat.S_IMODE(ww_store.stat().st_mode),
            0o777,
            "refused unsafe directory must not be silently chmod'd",
        )
        assert_eq(list(ww_store.iterdir()), [], "0777 store must remain untouched")

        # 6b. Pre-existing 0755 user-owned dir is verified then tightened to 0700
        ro_store = tmp_path / "mode-755-store"
        ro_store.mkdir()
        os.chmod(ro_store, 0o755)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:store-dir |> :to json
""",
            cwd=ws_a,
            env={"RCRS_APKG_DIR": str(ro_store), "RCRS_APKG_BIN": shell, "RCRS_APKG_ROOT": str(APKG_DIR)},
        )
        assert_ok(proc, "0755 user-owned store-dir")
        assert_eq(
            stat.S_IMODE(ro_store.stat().st_mode),
            0o700,
            "0755 user-owned store must be tightened to 0700",
        )

        # 6c. GNU/Linux stat semantics (-f prints multi-line fs metadata; -c works)
        gnu_bin = tmp_path / "mock-gnu-bin"
        gnu_bin.mkdir()
        gnu_stat = gnu_bin / "stat"
        my_uid = os.getuid()
        gnu_stat.write_text(
            f"""#!/bin/sh
if [ "$1" = "-f" ]; then
    printf '  File: "%s"\\n    ID: 12345678 Namelen: 255\\n' "$4"
    exit 0
fi
if [ "$1" = "-c" ] && [ "$2" = "%u" ]; then
    printf '%s\\n' {my_uid}
    exit 0
fi
if [ "$1" = "-c" ] && [ "$2" = "%a" ]; then
    printf '700\\n'
    exit 0
fi
exit 1
""",
            encoding="utf-8",
        )
        gnu_stat.chmod(0o755)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:store-dir |> :to json
""",
            cwd=ws_a,
            env={
                "RCRS_APKG_DIR": str(store_dir),
                "RCRS_APKG_BIN": shell,
                "RCRS_APKG_ROOT": str(APKG_DIR),
                "PATH": f"{gnu_bin}{os.pathsep}{os.environ.get('PATH', '')}",
            },
        )
        assert_ok(proc, "mock GNU stat store-dir")
        assert_eq(json.loads(proc.stdout), str(store_dir), "mock GNU stat returned store-dir")

        # 6d. Foreign-UID store rejected without chmod
        foreign_store = tmp_path / "foreign-store"
        foreign_store.mkdir()
        os.chmod(foreign_store, 0o755)
        foreign_bin = tmp_path / "mock-foreign-bin"
        foreign_bin.mkdir()
        foreign_stat = foreign_bin / "stat"
        foreign_uid = my_uid + 1
        foreign_stat.write_text(
            f"""#!/bin/sh
if [ "$2" = "%u" ]; then
    printf '%s\\n' {foreign_uid}
    exit 0
fi
if [ "$2" = "%a" ] || [ "$2" = "%Lp" ]; then
    printf '755\\n'
    exit 0
fi
exit 1
""",
            encoding="utf-8",
        )
        foreign_stat.chmod(0o755)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:store-dir
""",
            cwd=ws_a,
            env={
                "RCRS_APKG_DIR": str(foreign_store),
                "RCRS_APKG_BIN": shell,
                "RCRS_APKG_ROOT": str(APKG_DIR),
                "PATH": f"{foreign_bin}{os.pathsep}{os.environ.get('PATH', '')}",
            },
        )
        assert_fail(proc, "foreign-UID store-dir")
        assert_true(
            "owned" in proc.stderr.lower() or "uid" in proc.stderr.lower(),
            f"expected ownership diagnostic in stderr, got: {proc.stderr!r}",
        )
        assert_eq(
            stat.S_IMODE(foreign_store.stat().st_mode),
            0o755,
            "foreign-owned store must not be chmod'd",
        )

        # 7. save -> list (workspace match vs sibling vs --all) -> load latest -> summary
        bundle_a = {
            "schema_version": 1,
            "title": "Design Review",
            "summary": "Check the core algebra boundaries.",
            "kind": "review",
            "cwd": str(ws_a),
            "source": "codex",
            "script": "explore.rc",
            "items": [
                {
                    "id": "1",
                    "label": "High risk item",
                    "group": "high",
                    "detail": "Needs careful validation",
                    "path": "src/a.rc",
                    "line": 10,
                    "tags": ["security"],
                    "extra_field": "kept",
                },
                {
                    "id": "2",
                    "label": "Low risk item",
                    "group": "low",
                    "path": "src/b.rc",
                    "line": 2,
                },
            ],
        }
        bundle_a_json = tmp_path / "bundle-a.json"
        bundle_a_json.write_text(json.dumps(bundle_a), encoding="utf-8")

        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b={{:read json {rc_quote(str(bundle_a_json))}}}
apkg:save 'design-review' $b |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:save")
        saved_yield = json.loads(proc.stdout)
        assert_eq(saved_yield, bundle_a, "apkg:save must yield bundle unchanged")
        saved_files = sorted(store_dir.glob("*.apkg.json"))
        assert_eq(len(saved_files), 1, "one .apkg.json file written")
        saved_doc = json.loads(saved_files[0].read_text(encoding="utf-8"))
        assert_true(
            isinstance(saved_doc.get("created_at"), str) and saved_doc["created_at"],
            "saved bundle must have created_at filled in",
        )

        # list from ws_a_sub (descendant) matches
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:list |> :to json
""",
            cwd=ws_a_sub,
            env=env,
        )
        assert_ok(proc, "apkg:list descendant")
        lst = json.loads(proc.stdout)
        assert_eq(len(lst), 1, "workspace-a/sub should match workspace-a bundle")
        assert_eq(lst[0]["slug"], "design-review", "list slug")
        assert_eq(lst[0]["kind"], "review", "list kind")
        assert_eq(lst[0]["title"], "Design Review", "list title")
        assert_eq(lst[0]["count"], 2, "list count")
        assert_eq(lst[0]["cwd"], str(ws_a), "list cwd")

        # list from ws_a_sibling (prefix trap!) and ws_b do NOT match
        for other_dir in (ws_a_sibling, ws_b):
            proc = run_rcrs(
                shell,
                f"""
. {rc_quote(str(CORE_RC))}
apkg:list |> :to json
""",
                cwd=other_dir,
                env=env,
            )
            assert_ok(proc, f"apkg:list from {other_dir.name}")
            assert_eq(
                json.loads(proc.stdout),
                [],
                f"{other_dir.name} must not match workspace-a bundle",
            )

        # list --all from ws_b returns it
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:list --all |> :to json
""",
            cwd=ws_b,
            env=env,
        )
        assert_ok(proc, "apkg:list --all")
        assert_eq(len(json.loads(proc.stdout)), 1, "list --all finds bundle")

        # load latest -> summary (stderr text + unchanged bundle returned)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:load latest |> apkg:summary |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:load latest |> apkg:summary")
        assert_eq(
            json.loads(proc.stdout),
            saved_doc,
            "apkg:summary must yield bundle unchanged",
        )
        for needle in ("Design Review", "review", "Check the core algebra", "2", "explore.rc"):
            assert_true(
                needle in proc.stderr,
                f"summary stderr missing {needle!r}: {proc.stderr!r}",
            )

        # stray atomic-save temp file is ignored cleanly by list --all with empty stderr
        stray_tmp_path = store_dir / ".tmp-123-aborted-999.apkg.tmp"
        stray_tmp_path.write_text("{aborted write", encoding="utf-8")
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:list --all |> :to json
""",
            cwd=ws_b,
            env=env,
        )
        assert_ok(proc, "apkg:list --all ignores stray .apkg.tmp")
        assert_eq(proc.stderr, "", "apkg:list --all stderr must be empty with stray .apkg.tmp")
        assert_eq(len(json.loads(proc.stdout)), 1, "list --all finds only valid bundle")
        stray_tmp_path.unlink()

        # corrupt .apkg.json is skipped by list, and failed load leaves apkg:last untouched
        corrupt_path = store_dir / "20990101-000000-corrupt.apkg.json"
        corrupt_path.write_text("{not valid json", encoding="utf-8")
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
apkg:load latest |> :get title |> :to json >[1]/dev/null
apkg:load {rc_quote(str(corrupt_path))} >[2]/dev/null || true
:get title $'apkg:last' |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "failed load leaves apkg:last intact")
        assert_eq(json.loads(proc.stdout), "Design Review", "apkg:last preserved on failed load")
        corrupt_path.unlink()

        # load .rcrsdata file format
        rcrsdata_path = tmp_path / "sample.rcrsdata"
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b={{:read json {rc_quote(str(bundle_a_json))}}}
:to rcrs $b > {rc_quote(str(rcrsdata_path))}
apkg:load {rc_quote(str(rcrsdata_path))} |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:load .rcrsdata")
        assert_eq(json.loads(proc.stdout), bundle_a, ".rcrsdata round-trip")

        # 8. ensure-bundle: bare vector auto-wrap + null optionals + invalid rejection
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
"""
            + """v={{ {{label: 'Explicit label', extra: 'x'}}, {{path: 'from-path.rc'}}, {{id: 'custom-id'}} }}
apkg:ensure-bundle $v |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "ensure-bundle bare vector")
        wrapped = json.loads(proc.stdout)
        assert_eq(wrapped["schema_version"], 1, "wrapped schema_version")
        assert_eq(wrapped["kind"], "generic", "wrapped kind")
        assert_eq(wrapped["items"][0]["id"], "1", "synthesized id 1")
        assert_eq(wrapped["items"][0]["label"], "Explicit label", "label kept")
        assert_eq(wrapped["items"][0]["extra"], "x", "extra field kept")
        assert_eq(wrapped["items"][1]["id"], "2", "synthesized id 2")
        assert_eq(wrapped["items"][1]["label"], "from-path.rc", "label from path")
        assert_eq(wrapped["items"][2]["id"], "custom-id", "explicit id kept")
        assert_eq(wrapped["items"][2]["label"], "custom-id", "label from id")

        # Strict-schema output with null optional fields must pass ensure-bundle
        strict_bundle = {
            "schema_version": 1,
            "title": "Strict Output",
            "summary": "All optionals are null.",
            "kind": "options",
            "cwd": None,
            "created_at": None,
            "source": None,
            "script": None,
            "items": [
                {
                    "id": "1",
                    "label": "Null optionals item",
                    "group": None,
                    "detail": None,
                    "path": None,
                    "line": None,
                    "end_line": None,
                    "action": None,
                    "tags": None,
                }
            ],
        }
        strict_file = tmp_path / "strict.json"
        strict_file.write_text(json.dumps(strict_bundle), encoding="utf-8")
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
:read json {rc_quote(str(strict_file))} |> apkg:ensure-bundle |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "ensure-bundle strict nullable optionals")
        assert_eq(json.loads(proc.stdout), strict_bundle, "strict bundle round-trip")

        # Malformed bundles rejected
        bad_cases = {
            "missing_summary": {
                "schema_version": 1,
                "title": "No summary",
                "kind": "review",
                "items": [],
            },
            "non_vector_items": {
                "schema_version": 1,
                "title": "Bad items",
                "summary": "Oops",
                "kind": "review",
                "items": "not-a-list",
            },
            "bad_kind": {
                "schema_version": 1,
                "title": "Bad kind",
                "summary": "Oops",
                "kind": "unknown",
                "items": [],
            },
            "bad_version": {
                "schema_version": 2,
                "title": "Bad version",
                "summary": "Oops",
                "kind": "review",
                "items": [],
            },
            "bad_line_zero": {
                "schema_version": 1,
                "title": "Bad line",
                "summary": "Oops",
                "kind": "review",
                "items": [{"id": "1", "label": "x", "line": 0}],
            },
            "missing_item_id": {
                "schema_version": 1,
                "title": "No id",
                "summary": "Oops",
                "kind": "review",
                "items": [{"label": "x"}],
            },
        }
        for name, payload in bad_cases.items():
            bad_path = tmp_path / f"bad-{name}.json"
            bad_path.write_text(json.dumps(payload), encoding="utf-8")
            proc = run_rcrs(
                shell,
                f"""
. {rc_quote(str(CORE_RC))}
:read json {rc_quote(str(bad_path))} |> apkg:ensure-bundle
""",
                cwd=ws_a,
                env=env,
            )
            assert_fail(proc, f"ensure-bundle rejects {name}")

        # 9. filter, map, sort-by match desugared :update items and preserve metadata
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b={{:read json {rc_quote(str(bundle_a_json))}}}
f_sugar={{apkg:filter lam{{ :get group '' $1 |> :eq? 'high' }} $b}}
f_raw={{:update items lam{{ :filter lam{{ :get group '' $1 |> :eq? 'high' }} $1 }} $b}}
m_sugar={{apkg:map lam{{ :assoc tagged 'yes' $1 }} $b}}
m_raw={{:update items lam{{ :map lam{{ :assoc tagged 'yes' $1 }} $1 }} $b}}
s_sugar={{apkg:sort-by lam{{ :get id $1 }} $b}}
s_raw={{:update items lam{{ :sort-by lam{{ :get id $1 }} $1 }} $b}}
s_rev={{apkg:sort-by lam{{ :get group $1 }} $b}}
:to json {{{{f_sugar: $f_sugar, f_raw: $f_raw, m_sugar: $m_sugar, m_raw: $m_raw, s_sugar: $s_sugar, s_raw: $s_raw, s_rev: $s_rev}}}}
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "filter/map/sort-by")
        ops = json.loads(proc.stdout)
        assert_eq(ops["f_sugar"], ops["f_raw"], "filter matches desugared :update items")
        assert_eq(len(ops["f_sugar"]["items"]), 1, "filter kept 1 item")
        assert_eq(ops["f_sugar"]["title"], "Design Review", "filter kept title")
        assert_eq(ops["f_sugar"]["cwd"], str(ws_a), "filter kept cwd")
        assert_eq(ops["m_sugar"], ops["m_raw"], "map matches desugared :update items")
        assert_eq(ops["m_sugar"]["items"][0]["tagged"], "yes", "map updated item")
        assert_eq(ops["s_sugar"], ops["s_raw"], "sort-by matches desugared :update items")
        assert_eq(
            [it["group"] for it in ops["s_rev"]["items"]],
            ["high", "low"],
            "sort-by group order",
        )

        # 10. merge preserves source tags and disambiguates colliding IDs
        bundle_agy = {
            "schema_version": 1,
            "title": "Agy Review",
            "summary": "Independent pass.",
            "kind": "review",
            "cwd": str(ws_a),
            "source": "agy",
            "items": [
                {"id": "1", "label": "Agy finding 1"},
                {"id": "2", "label": "Keep item source", "source": "custom"},
            ],
        }
        bundle_agy_json = tmp_path / "bundle-agy.json"
        bundle_agy_json.write_text(json.dumps(bundle_agy), encoding="utf-8")

        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b1={{:read json {rc_quote(str(bundle_a_json))}}}
b2={{:read json {rc_quote(str(bundle_agy_json))}}}
apkg:merge $b1 $b2 |> :to json
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:merge")
        merged = json.loads(proc.stdout)
        ids = [it["id"] for it in merged["items"]]
        assert_eq(len(ids), 4, "merged count")
        assert_eq(len(set(ids)), 4, f"merged IDs must be unique, got {ids}")
        assert_eq(merged["items"][0]["source"], "codex", "b1 item 1 source stamped")
        assert_eq(merged["items"][2]["source"], "agy", "b2 item 1 source stamped")
        assert_eq(merged["items"][3]["source"], "custom", "existing item source kept")

        # 11. each runs in parent shell preserving spaces, dashes, apostrophes
        weird_name = "-starts-with-dash's file *.txt"
        bundle_each = {
            "schema_version": 1,
            "title": "Weird Names",
            "summary": "Check quoting.",
            "kind": "files",
            "items": [{"id": "1", "label": "weird", "path": weird_name}],
        }
        bundle_each_json = tmp_path / "bundle-each.json"
        bundle_each_json.write_text(json.dumps(bundle_each), encoding="utf-8")
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b={{:read json {rc_quote(str(bundle_each_json))}}}
"""
            + """seen=()
apkg:each lam{ p={:get path $1}; printf '<%s>\\n' $p } $b
fn record_seen { p={:get path $1}; seen=($seen $p) }
ref_rec={:ref record_seen}
apkg:each $ref_rec $b
printf 'COUNT=%s\\n' $#seen
printf 'SEEN=<%s>\\n' $seen
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:each")
        assert_true(
            f"<{weird_name}>" in proc.stdout,
            f"apkg:each mangled filename: {proc.stdout!r}",
        )
        assert_true(
            "COUNT=1" in proc.stdout and f"SEEN=<{weird_name}>" in proc.stdout,
            f"apkg:each did not mutate parent shell state via :ref: {proc.stdout!r}",
        )

        # 12. preview-actions: read-only dry-run, never executes command
        pwned = tmp_path / "pwned-action"
        bundle_act = {
            "schema_version": 1,
            "title": "Actions",
            "summary": "Passive actions only.",
            "kind": "files",
            "items": [
                {
                    "id": "1",
                    "label": "Move old log",
                    "action": {"op": "move", "from": "a.log", "to": "archive/a.log"},
                },
                {
                    "id": "2",
                    "label": "Dangerous cmd",
                    "action": {"op": "command", "argv": ["touch", str(pwned)]},
                },
                {
                    "id": "3",
                    "label": "Strict null move",
                    "action": {"op": "move", "from": None, "to": "b", "argv": None},
                },
                {
                    "id": "4",
                    "label": "Strict null cmd",
                    "action": {"op": "command", "from": None, "to": None, "argv": None},
                },
            ],
        }
        bundle_act_json = tmp_path / "bundle-act.json"
        bundle_act_json.write_text(json.dumps(bundle_act), encoding="utf-8")
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b={{:read json {rc_quote(str(bundle_act_json))}}}
apkg:preview-actions $b
""",
            cwd=ws_a,
            env=env,
        )
        assert_ok(proc, "apkg:preview-actions")
        assert_true(not pwned.exists(), "preview-actions executed passive action!")
        for needle in ("move", "a.log", "archive/a.log", "command", "touch"):
            assert_true(
                needle in proc.stdout,
                f"preview-actions output missing {needle!r}: {proc.stdout!r}",
            )
        assert_true(
            "move null -> b" not in proc.stdout and '"from":null' in proc.stdout,
            f"preview-actions did not fall through to JSON for null move fields: {proc.stdout!r}",
        )
        assert_true(
            "command null" not in proc.stdout and '"argv":null' in proc.stdout,
            f"preview-actions did not fall through to JSON for null command argv: {proc.stdout!r}",
        )

        # 13. inspect-script: numbered lines + --check without executing payload
        pwned_script = tmp_path / "pwned-script"
        companion_rc = ws_a / "explore.rc"
        companion_rc.write_text(
            f"touch -- {rc_quote(str(pwned_script))}\necho 'ran payload'\n",
            encoding="utf-8",
        )
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b={{:read json {rc_quote(str(bundle_a_json))}}}
apkg:inspect-script $b
""",
            cwd=ws_b,
            env=env,
        )
        assert_ok(proc, "apkg:inspect-script valid")
        assert_true(not pwned_script.exists(), "inspect-script executed companion script!")
        assert_true("   1  touch" in proc.stdout, f"missing numbered line 1: {proc.stdout!r}")
        assert_true("   2  echo 'ran payload'" in proc.stdout, f"missing numbered line 2: {proc.stdout!r}")
        assert_true("rcrs --check: ok" in proc.stdout, f"missing syntax ok line: {proc.stdout!r}")
        assert_true("\nran payload\n" not in proc.stdout, "inspect-script executed payload!")

        bad_rc = ws_a / "bad.rc"
        bad_rc.write_text("if (true { echo oops\n", encoding="utf-8")
        bundle_bad_script = dict(bundle_a, script="bad.rc")
        bundle_bad_script_json = tmp_path / "bundle-bad-script.json"
        bundle_bad_script_json.write_text(json.dumps(bundle_bad_script), encoding="utf-8")
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
b={{:read json {rc_quote(str(bundle_bad_script_json))}}}
apkg:inspect-script $b
""",
            cwd=ws_b,
            env=env,
        )
        assert_fail(proc, "apkg:inspect-script syntax error")


def test_preview(shell: str) -> None:
    assert_true(PREVIEW_RC.is_file(), f"missing {PREVIEW_RC}")
    chk = subprocess.run(
        [shell, "--check", str(PREVIEW_RC)],
        text=True,
        capture_output=True,
        timeout=20,
    )
    assert_ok(chk, "rcrs --check preview.rc")

    with tempfile.TemporaryDirectory(prefix="apkg-preview-test-") as tmp:
        tmp_path = Path(tmp)
        work_dir = tmp_path / "repo"
        other_dir = tmp_path / "other"
        sub_dir = work_dir / "src"
        sub_dir.mkdir(parents=True)
        other_dir.mkdir(parents=True)

        # File with 80 lines for bounded excerpt testing
        long_file = sub_dir / "sample.rc"
        long_file.write_text(
            "".join(f"line-{i:02d} content\n" for i in range(1, 81)),
            encoding="utf-8",
        )

        # Absolute file outside repo cwd
        abs_file = tmp_path / "abs.txt"
        abs_file.write_text("abs-1\nabs-2\nabs-3\n", encoding="utf-8")

        # Adversarial file in work_dir (leading dash, apostrophe, $(touch ...), wildcard)
        marker1_name = "marker1"
        marker1_candidates = (
            tmp_path / marker1_name,
            work_dir / marker1_name,
            other_dir / marker1_name,
            REPO_ROOT / marker1_name,
        )
        marker2 = tmp_path / "marker2"
        pwned_action = tmp_path / "pwned-action"
        evil_name = f"-evil's $(touch {marker1_name}) *.txt"
        evil_file = work_dir / evil_name
        evil_file.write_text(
            "EVIL_LINE_ONE\nEVIL_LINE_TWO\n",
            encoding="utf-8",
        )
        evil_label = f"tab\there\nsecond line $(touch {marker2})"
        evil_detail = f"detail\twith\ttabs\nand $(touch {marker2}) payload"

        snapshot = {
            "cwd": str(work_dir),
            "items": [
                {
                    "id": "1",
                    "label": "Inspect sample range",
                    "group": "high",
                    "tags": ["security", "review"],
                    "detail": "Check bounds around lines 30-32.",
                    "path": "src/sample.rc",
                    "line": 30,
                    "end_line": 32,
                    "action": {"op": "move", "from": "a.rc", "to": "archive/a.rc"},
                },
                {
                    "id": "2",
                    "label": "Has precomputed preview",
                    "group": "custom",
                    "detail": "Should be shadowed by previews[2].",
                },
                {
                    "id": "3",
                    "label": "Null preview falls through",
                    "group": "fallback",
                    "detail": "Strict null preview should render structured view.",
                    "path": str(abs_file),
                    "line": 2,
                    "end_line": None,
                    "tags": None,
                    "action": {"op": "move", "from": None, "to": "dest.txt", "argv": None},
                },
                {
                    "id": "4",
                    "label": "Strict null command and missing file",
                    "group": None,
                    "detail": None,
                    "path": "does-not-exist.rc",
                    "line": None,
                    "end_line": None,
                    "tags": None,
                    "action": {"op": "command", "from": None, "to": None, "argv": None},
                },
                {
                    "id": "5",
                    "label": "Command action not executed",
                    "path": "src",
                    "action": {"op": "command", "argv": ["touch", str(pwned_action)]},
                },
                {
                    "id": "6",
                    "label": "No line number bounded excerpt",
                    "path": "src/sample.rc",
                },
                {
                    "id": "7",
                    "label": evil_label,
                    "detail": evil_detail,
                    "path": evil_name,
                    "line": 1,
                    "end_line": 2,
                },
                {
                    "id": "8",
                    "label": "Null action item",
                    "action": None,
                },
            ],
            "previews": {
                "2": "PRECOMPUTED_CUSTOM_PREVIEW\nSECOND_CUSTOM_LINE\n",
                "3": None,
            },
        }
        snap_json = tmp_path / "snapshot.json"
        snap_json.write_text(json.dumps(snapshot), encoding="utf-8")

        def run_preview(*args: str, cwd: Path = other_dir) -> subprocess.CompletedProcess[str]:
            return subprocess.run(
                [shell, "--clean", str(PREVIEW_RC), *args],
                text=True,
                capture_output=True,
                cwd=str(cwd),
                timeout=20,
            )

        # 1. Structured preview with cwd resolution & bounded line excerpt
        proc = run_preview(str(snap_json), "1")
        assert_ok(proc, "preview item 1")
        assert_eq(proc.stderr, "", "preview item 1 stderr must be empty")
        for needle in (
            "Inspect sample range",
            "high",
            "security",
            "review",
            "Check bounds around lines 30-32.",
            "move",
            "a.rc",
            "archive/a.rc",
            "src/sample.rc",
            "30",
            "line-30 content",
            "31",
            "line-31 content",
            "32",
            "line-32 content",
        ):
            assert_true(needle in proc.stdout, f"item 1 missing {needle!r}:\n{proc.stdout}")
        assert_true("line-01 content" not in proc.stdout, f"excerpt not bounded at start:\n{proc.stdout}")
        assert_true("line-80 content" not in proc.stdout, f"excerpt not bounded at end:\n{proc.stdout}")

        # 2. Precomputed custom preview (no extra blank line when trailing newline present)
        proc = run_preview(str(snap_json), "2")
        assert_ok(proc, "preview item 2 (precomputed)")
        assert_eq(
            proc.stdout,
            "PRECOMPUTED_CUSTOM_PREVIEW\nSECOND_CUSTOM_LINE\n",
            "precomputed preview output",
        )

        # 3. Null preview falls through; absolute path; strict null move action -> JSON
        proc = run_preview(str(snap_json), "3")
        assert_ok(proc, "preview item 3 (null preview + strict null move)")
        for needle in ("Null preview falls through", "fallback", "abs-2", '"from":null'):
            assert_true(needle in proc.stdout, f"item 3 missing {needle!r}:\n{proc.stdout}")
        assert_true("move null -> dest.txt" not in proc.stdout, f"null move leaked:\n{proc.stdout}")

        # 4. Strict null command action -> JSON; missing file handled cleanly
        proc = run_preview(str(snap_json), "4")
        assert_ok(proc, "preview item 4 (strict null cmd + missing file)")
        assert_true('"argv":null' in proc.stdout, f"null cmd did not fall back to JSON:\n{proc.stdout}")
        assert_true("command null" not in proc.stdout, f"null cmd leaked:\n{proc.stdout}")
        assert_true("not found" in proc.stdout.lower(), f"missing file note absent:\n{proc.stdout}")

        # 5. Passive command action not executed; directory path handled cleanly
        proc = run_preview(str(snap_json), "5")
        assert_ok(proc, "preview item 5 (command action + directory)")
        assert_true(not pwned_action.exists(), "preview executed passive command action!")
        assert_true("command" in proc.stdout and "touch" in proc.stdout, f"action absent:\n{proc.stdout}")
        assert_true("directory" in proc.stdout.lower(), f"directory note absent:\n{proc.stdout}")

        # 6. No line/end_line still bounds excerpt from start of file
        proc = run_preview(str(snap_json), "6")
        assert_ok(proc, "preview item 6 (no line bounds)")
        assert_true("line-01 content" in proc.stdout, f"missing line 1:\n{proc.stdout}")
        assert_true("line-80 content" not in proc.stdout, f"unbounded excerpt:\n{proc.stdout}")

        # 7. Review Focus #1: adversarial path + tabs/newlines/$(touch ...) with snapshot cwd
        proc = run_preview(str(snap_json), "7")
        assert_ok(proc, "preview item 7 (adversarial with cwd)")
        assert_eq(proc.stderr, "", "preview item 7 stderr must be empty")
        for needle in (evil_label, evil_detail, "EVIL_LINE_ONE", "EVIL_LINE_TWO"):
            assert_true(needle in proc.stdout, f"item 7 missing {needle!r}:\n{proc.stdout}")
        assert_true(
            all(not p.exists() for p in marker1_candidates),
            "adversarial path executed $(touch marker1)!",
        )
        assert_true(not marker2.exists(), "adversarial label/detail executed $(touch marker2)!")

        # 7b. Review Focus #1: same adversarial relative path WITHOUT snapshot cwd (tests leading-dash ./ prefix)
        snap_no_cwd = tmp_path / "snapshot-no-cwd.json"
        snap_no_cwd.write_text(
            json.dumps(
                {
                    "items": [
                        {
                            "id": "1",
                            "label": evil_label,
                            "detail": evil_detail,
                            "path": evil_name,
                            "line": 1,
                        }
                    ]
                }
            ),
            encoding="utf-8",
        )
        proc = run_preview(str(snap_no_cwd), "1", cwd=work_dir)
        assert_ok(proc, "preview adversarial without snapshot cwd")
        for needle in (evil_label, evil_detail, "EVIL_LINE_ONE", "EVIL_LINE_TWO"):
            assert_true(needle in proc.stdout, f"no-cwd adversarial missing {needle!r}:\n{proc.stdout}")
        assert_true(
            all(not p.exists() for p in marker1_candidates),
            "no-cwd adversarial path executed $(touch marker1)!",
        )
        assert_true(not marker2.exists(), "no-cwd adversarial label/detail executed $(touch marker2)!")

        # 7c. Review Focus #1: NUL byte in path rejected cleanly without error
        snap_nul = tmp_path / "snapshot-nul.json"
        snap_nul.write_text(
            json.dumps(
                {
                    "cwd": str(work_dir),
                    "items": [{"id": "1", "label": "NUL path", "path": "a\x00b.txt"}],
                }
            ),
            encoding="utf-8",
        )
        proc = run_preview(str(snap_nul), "1")
        assert_ok(proc, "preview NUL path")
        assert_eq(proc.stderr, "", "preview NUL path stderr must be empty")
        assert_true("nul" in proc.stdout.lower(), f"NUL path note absent:\n{proc.stdout}")

        # 8. Null action item renders cleanly
        proc = run_preview(str(snap_json), "8")
        assert_ok(proc, "preview item 8 (null action)")
        assert_true("Null action item" in proc.stdout, f"item 8 missing label:\n{proc.stdout}")

        # 9. Native .rcrsdata snapshot format supported
        snap_rcrs = tmp_path / "snapshot.rcrsdata"
        conv = run_rcrs(
            shell,
            f":read json {rc_quote(str(snap_json))} |> :to rcrs > {rc_quote(str(snap_rcrs))}\n",
            cwd=other_dir,
        )
        assert_ok(conv, "convert snapshot to .rcrsdata")
        proc = run_preview(str(snap_rcrs), "1")
        assert_ok(proc, "preview .rcrsdata item 1")
        assert_true("line-30 content" in proc.stdout, f".rcrsdata preview missing line-30:\n{proc.stdout}")

        # 10. Optional 3rd arg PREVIEW_FN (inherited named function from parent native rcrs shell)
        parent_script = f"""
fn apkg_test_prev_ok {{
    _lbl={{:get label $1}}
    _grp={{:get group 'none' $1}}
    printf 'FN_PREVIEW:%s:%s\\n' $_lbl $_grp
}}
fn apkg_test_prev_fail {{
    echo 'custom preview failed' >[1=2]
    return 7
}}
{rc_quote(shell)} {rc_quote(str(PREVIEW_RC))} {rc_quote(str(snap_json))} 2 apkg_test_prev_ok
"""
        proc = subprocess.run(
            [shell, "--clean"],
            input=parent_script,
            text=True,
            capture_output=True,
            cwd=str(other_dir),
            timeout=20,
        )
        assert_ok(proc, "preview with PREVIEW_FN override")
        assert_eq(
            proc.stdout,
            "FN_PREVIEW:Has precomputed preview:custom\n",
            "PREVIEW_FN must override precomputed preview",
        )

        fail_script = f"""
fn apkg_test_prev_fail {{
    echo 'custom preview failed' >[1=2]
    return 7
}}
{rc_quote(shell)} {rc_quote(str(PREVIEW_RC))} {rc_quote(str(snap_json))} 1 apkg_test_prev_fail
"""
        proc = subprocess.run(
            [shell, "--clean"],
            input=fail_script,
            text=True,
            capture_output=True,
            cwd=str(other_dir),
            timeout=20,
        )
        assert_eq(proc.returncode, 7, "PREVIEW_FN exit status must propagate")
        assert_true("custom preview failed" in proc.stderr, f"missing fn stderr: {proc.stderr!r}")

        # 11. Invalid / out-of-range indices and bad invocations
        for bad_idx in ("0", "-1", "9", "99", "01", "abc", "1.5", "", "1; echo pwn"):
            proc = run_preview(str(snap_json), bad_idx)
            assert_fail(proc, f"invalid index {bad_idx!r}")
            assert_true(proc.stderr.strip() != "", f"expected stderr diagnostic for index {bad_idx!r}")

        empty_snap = tmp_path / "empty.json"
        empty_snap.write_text(json.dumps({"items": []}), encoding="utf-8")
        proc = run_preview(str(empty_snap), "1")
        assert_fail(proc, "empty items snapshot index 1")
        assert_true(proc.stderr.strip() != "", "expected stderr diagnostic for empty items")

        proc = run_preview(str(snap_json), "1", "")
        assert_fail(proc, "empty PREVIEW_FN")
        assert_true(proc.stderr.strip() != "", "expected stderr diagnostic for empty PREVIEW_FN")

        proc = run_preview(str(tmp_path / "missing.json"), "1")
        assert_fail(proc, "missing snapshot file")
        assert_true(proc.stderr.strip() != "", "expected stderr diagnostic for missing snapshot")

        for bad_args in ((), (str(snap_json),), (str(snap_json), "1", "fn", "extra")):
            proc = run_preview(*bad_args)
            assert_fail(proc, f"wrong arg count {len(bad_args)}")
            assert_true(proc.stderr.strip() != "", f"expected stderr diagnostic for {len(bad_args)} args")


def test_browse(shell: str) -> None:
    assert_true(BROWSE_RC.is_file(), f"missing {BROWSE_RC}")
    chk = subprocess.run(
        [shell, "--check", str(BROWSE_RC)],
        text=True,
        capture_output=True,
        timeout=20,
    )
    assert_ok(chk, "rcrs --check browse.rc")

    with tempfile.TemporaryDirectory(prefix="apkg-browse-test-") as tmp:
        tmp_path = Path(tmp)
        store_dir = tmp_path / "store"
        work_dir = tmp_path / "repo"
        mock_bin = tmp_path / "mock-bin"
        work_dir.mkdir(parents=True)
        mock_bin.mkdir(parents=True)

        marker_name = "pwned-browse"
        marker_candidates = (
            tmp_path / marker_name,
            work_dir / marker_name,
            REPO_ROOT / marker_name,
        )
        evil_name = f"-starts-with-dash's file $(touch {marker_name}) *.txt"
        evil_file = work_dir / evil_name
        evil_file.write_text("EVIL_BROWSE_CONTENT\n", encoding="utf-8")

        evil_label = f"evil\tlabel\nline2\r$(touch {marker_name})"
        evil_group = "risk\thigh\nnow"
        evil_detail = f"detail\twith\ttabs\nand $(touch {marker_name})"

        bundle = {
            "schema_version": 1,
            "title": "Browse Review",
            "summary": "Check lossless round-trip and lambda hooks.",
            "kind": "review",
            "cwd": str(work_dir),
            "source": "codex",
            "script": "explore.rc",
            "items": [
                {
                    "id": "1",
                    "label": evil_label,
                    "group": evil_group,
                    "detail": evil_detail,
                    "path": evil_name,
                    "line": 1,
                    "custom_meta": {"nested": 42},
                },
                {
                    "id": "2",
                    "label": "Middle item",
                    "group": "mid",
                    "detail": "Second item detail",
                },
                {
                    "id": "3",
                    "label": "Third item",
                    "group": "low",
                    "tags": ["a", "b"],
                    "note_extra": "keep-me",
                },
            ],
        }
        bundle_json = tmp_path / "bundle.json"
        bundle_json.write_text(json.dumps(bundle), encoding="utf-8")

        sentinel_bundle = {
            "schema_version": 1,
            "title": "Sentinel Prior",
            "summary": "Must stay intact on cancel or empty input.",
            "kind": "generic",
            "cwd": str(work_dir),
            "items": [{"id": "s1", "label": "Sentinel"}],
        }
        sentinel_json = tmp_path / "sentinel.json"
        sentinel_json.write_text(json.dumps(sentinel_bundle), encoding="utf-8")

        empty_bundle = {
            "schema_version": 1,
            "title": "Empty Bundle",
            "summary": "No items here.",
            "kind": "generic",
            "cwd": str(work_dir),
            "items": [],
        }
        empty_json = tmp_path / "empty.json"
        empty_json.write_text(json.dumps(empty_bundle), encoding="utf-8")

        mock_fzf = mock_bin / "fzf"
        mock_fzf.write_text(
            """#!/usr/bin/env python3
import json
import os
import shlex
import stat
import subprocess
import sys
from pathlib import Path

log_path = Path(os.environ["MOCK_FZF_LOG"])
script_path = Path(os.environ["MOCK_FZF_SCRIPT"])
steps = json.loads(script_path.read_text(encoding="utf-8"))
existing = []
if log_path.exists():
    existing = json.loads(log_path.read_text(encoding="utf-8"))

idx = len(existing)
step = steps[idx] if idx < len(steps) else {"exit": 130, "stdout": ""}
argv = sys.argv[1:]
stdin_text = sys.stdin.buffer.read().decode("utf-8")

preview_cmd = None
for i, arg in enumerate(argv):
    if arg == "--preview" and i + 1 < len(argv):
        preview_cmd = argv[i + 1]
    elif arg.startswith("--preview="):
        preview_cmd = arg[len("--preview="):]

preview_result = None
snap_path = None
snap_mode = None
if preview_cmd:
    try:
        tokens = shlex.split(preview_cmd)
        if len(tokens) >= 3:
            snap_path = tokens[2]
            sp = Path(snap_path)
            if sp.exists():
                snap_mode = oct(stat.S_IMODE(sp.stat().st_mode))
    except Exception as exc:
        snap_mode = f"parse-error:{exc}"

    run_idx = step.get("run_preview_index")
    if run_idx is not None:
        cmd = preview_cmd.replace("{1}", shlex.quote(str(run_idx)))
        proc = subprocess.run(
            ["/bin/sh", "-c", cmd],
            capture_output=True,
            timeout=10,
        )
        preview_result = {
            "cmd": cmd,
            "returncode": proc.returncode,
            "stdout": proc.stdout.decode("utf-8"),
            "stderr": proc.stderr.decode("utf-8"),
        }

existing.append({
    "argv": argv,
    "stdin": stdin_text,
    "snap_path": snap_path,
    "snap_mode": snap_mode,
    "preview_result": preview_result,
})
log_path.write_text(json.dumps(existing), encoding="utf-8")

out = step.get("stdout", "")
if out:
    sys.stdout.write(out)
    sys.stdout.flush()
sys.exit(step.get("exit", 0))
""",
            encoding="utf-8",
        )
        mock_fzf.chmod(0o755)

        def make_env(log_path: Path, script_path: Path, extra: dict[str, str] | None = None) -> dict[str, str]:
            env = {
                "RCRS_APKG_DIR": str(store_dir),
                "RCRS_APKG_BIN": shell,
                "RCRS_APKG_ROOT": str(APKG_DIR),
                "PATH": f"{mock_bin}{os.pathsep}{os.environ.get('PATH', '')}",
                "MOCK_FZF_LOG": str(log_path),
                "MOCK_FZF_SCRIPT": str(script_path),
            }
            if extra:
                env.update(extra)
            return env

        def run_browse_case(
            name: str,
            steps: list[dict[str, object]],
            rc_script: str,
            *,
            extra_env: dict[str, str] | None = None,
            clean: bool = True,
        ) -> tuple[subprocess.CompletedProcess[str], list[dict[str, object]]]:
            log_path = tmp_path / f"log-{name}.json"
            script_path = tmp_path / f"steps-{name}.json"
            script_path.write_text(json.dumps(steps), encoding="utf-8")
            merged_env = os.environ.copy()
            merged_env.update(make_env(log_path, script_path, extra_env))
            cmd = [shell, "--clean"] if clean else [shell]
            proc = subprocess.run(
                cmd,
                input=rc_script,
                text=True,
                capture_output=True,
                cwd=str(work_dir),
                env=merged_env,
                timeout=20,
            )
            calls = json.loads(log_path.read_text(encoding="utf-8")) if log_path.exists() else []
            return proc, calls

        def assert_no_leftover_snapshots(context: str) -> None:
            if store_dir.exists():
                leftovers = [p.name for p in store_dir.iterdir() if p.name.startswith(".browse-")]
                assert_eq(leftovers, [], f"{context}: leftover temp files in store_dir")

        # 1. Multi-select round-trip + Review Focus #1 + snapshot 0600 + cleanup + apkg:last update
        proc, calls = run_browse_case(
            "multiselect",
            [{"exit": 0, "stdout": "\n1\n3\n", "run_preview_index": "1"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
b={{:read json {rc_quote(str(bundle_json))}}}
res={{apkg:browse $b}}
:to json {{{{result: $res, last: $'apkg:last'}}}}
""",
        )
        assert_ok(proc, "apkg:browse multi-select")
        assert_eq(len(calls), 1, "multi-select fzf call count")
        call0 = calls[0]
        argv0 = call0["argv"]
        assert_true("--multi" in argv0, f"expected --multi in argv: {argv0}")
        assert_true(
            "--delimiter" in argv0 and argv0[argv0.index("--delimiter") + 1] == "\t",
            f"expected --delimiter \\t in argv: {argv0}",
        )
        assert_true(
            "--with-nth" in argv0 and argv0[argv0.index("--with-nth") + 1] == "2..",
            f"expected --with-nth 2.. in argv: {argv0}",
        )
        assert_true(
            "--accept-nth" in argv0 and argv0[argv0.index("--accept-nth") + 1] == "1",
            f"expected --accept-nth 1 in argv: {argv0}",
        )
        assert_true("--expect" in argv0, f"expected --expect in argv: {argv0}")
        expect_val = argv0[argv0.index("--expect") + 1]
        assert_true("ctrl-o" in expect_val.split(","), f"ctrl-o missing from --expect: {expect_val!r}")
        assert_eq(call0["snap_mode"], "0o600", "snapshot file mode must be 0600")
        assert_true(
            call0["snap_path"] is not None and not Path(call0["snap_path"]).exists(),
            f"snapshot file was not cleaned up: {call0['snap_path']}",
        )
        assert_no_leftover_snapshots("multiselect")

        preview_arg = argv0[argv0.index("--preview") + 1]
        assert_true("{1}" in preview_arg, f"--preview missing {{1}}: {preview_arg!r}")
        assert_true(
            "touch" not in preview_arg and "evil" not in preview_arg,
            f"untrusted item text leaked into --preview: {preview_arg!r}",
        )
        prev_res = call0["preview_result"]
        assert_true(prev_res is not None and prev_res["returncode"] == 0, f"preview failed: {prev_res}")
        assert_true("EVIL_BROWSE_CONTENT" in prev_res["stdout"], f"preview missing file content: {prev_res}")
        assert_true(evil_label in prev_res["stdout"], f"preview missing original label: {prev_res}")
        assert_true(evil_detail in prev_res["stdout"], f"preview missing original detail: {prev_res}")
        assert_true(
            all(not p.exists() for p in marker_candidates),
            "adversarial item executed $(touch pwned-browse)!",
        )

        rows = call0["stdin"].splitlines()
        assert_eq(len(rows), 3, f"expected 3 display rows, got {rows!r}")
        for idx, row in enumerate(rows, start=1):
            cols = row.split("\t")
            assert_eq(len(cols), 3, f"row {idx} must have strictly 3 tab columns: {row!r}")
            assert_eq(cols[0], str(idx), f"row {idx} field 1 must be 1-based index")
            assert_true("\r" not in row and "\n" not in row, f"row {idx} contains CR/LF: {row!r}")

        payload = json.loads(proc.stdout)
        res_bundle = payload["result"]
        last_bundle = payload["last"]
        assert_eq(res_bundle, last_bundle, "apkg:last must equal filtered bundle")
        for key in ("schema_version", "title", "summary", "kind", "cwd", "source", "script"):
            assert_eq(res_bundle[key], bundle[key], f"filtered bundle kept {key}")
        assert_eq(
            res_bundle["items"],
            [bundle["items"][0], bundle["items"][2]],
            "filtered items must match exact original intact dicts 1 and 3",
        )

        # 2. --single omits --multi
        proc, calls = run_browse_case(
            "single",
            [{"exit": 0, "stdout": "\n2\n"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse --single $b |> :to json
""",
        )
        assert_ok(proc, "apkg:browse --single")
        assert_true("--multi" not in calls[0]["argv"], f"--single must omit --multi: {calls[0]['argv']}")
        assert_eq(json.loads(proc.stdout)["items"], [bundle["items"][1]], "--single returned item 2")
        assert_no_leftover_snapshots("single")

        # 3. Custom --label, --group, --preview lexical closure, and --actions parent-shell lambda loop
        proc, calls = run_browse_case(
            "hooks",
            [
                {"exit": 0, "stdout": "ctrl-x\n2\n", "run_preview_index": "1"},
                {"exit": 0, "stdout": "ctrl-y\n3\n"},
                {"exit": 0, "stdout": "\n1\n"},
            ],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
b={{:read json {rc_quote(str(bundle_json))}}}
outer_tag='CAP99'
seen_ref=()
fn rec_action {{
    _it=$1 _bun=$2 {{
        _lbl={{:get label $_it}}
        _title={{:get title $_bun}}
        seen_ref=($seen_ref $_lbl^'|'^$_title)
    }}
}}
act_ref={{:ref rec_action}}
act_lam=lam{{ printf 'LAM_ACTION:%s:%s:%s\\n' $outer_tag **{{:get id $1}} **{{:get title $2}} }}
acts={{{{'ctrl-x': $act_lam, 'ctrl-y': $act_ref}}}}
res={{apkg:browse --label lam{{ yield 'LBL:'^$outer_tag^':'^**{{:get id $1}} }} --group lam{{ yield 'GRP:'^$outer_tag^':'^**{{:get group '' $1}} }} --preview lam{{ yield 'PREV:'^$outer_tag^':'^**{{:get id $1}} }} --actions $acts $b}}
printf 'SEEN=%s\\n' $seen_ref
:to json $res
""",
        )
        assert_ok(proc, "apkg:browse custom hooks and --actions loop")
        assert_eq(len(calls), 3, "expected 3 fzf loop iterations (ctrl-x, ctrl-y, Enter)")
        expect_hooks = calls[0]["argv"][calls[0]["argv"].index("--expect") + 1].split(",")
        for k in ("ctrl-o", "ctrl-x", "ctrl-y"):
            assert_true(k in expect_hooks, f"missing key {k!r} in --expect: {expect_hooks}")
        hook_rows = calls[0]["stdin"].splitlines()
        assert_eq(hook_rows[1], "2\tGRP:CAP99:mid\tLBL:CAP99:2", "custom --group/--label row 2")
        assert_true(
            calls[0]["preview_result"] is not None
            and calls[0]["preview_result"]["returncode"] == 0
            and calls[0]["preview_result"]["stdout"] == "PREV:CAP99:1",
            f"lexical closure --preview did not reach preview.rc: {calls[0]['preview_result']}",
        )
        assert_true(
            "LAM_ACTION:CAP99:2:Browse Review" in proc.stdout,
            f"lexical closure --actions lambda did not run with item & bundle: {proc.stdout!r}",
        )
        assert_true(
            "SEEN=Third item|Browse Review" in proc.stdout,
            f":ref action did not mutate parent shell state: {proc.stdout!r}",
        )
        json_tail = proc.stdout[proc.stdout.index("{"):]
        assert_eq(json.loads(json_tail)["items"], [bundle["items"][0]], "final Enter yielded item 1")
        assert_no_leftover_snapshots("hooks")

        # 3b. --actions returning 'exit' exits loop immediately without updating apkg:last
        proc, calls = run_browse_case(
            "action-exit",
            [{"exit": 0, "stdout": "ctrl-q\n2\n"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
namespace apkg {{ last={{:read json {rc_quote(str(sentinel_json))}}} }}
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse --actions {{{{'ctrl-q': lam{{ echo 'QUIT_ACTION'; yield 'exit' }}}}}} $b |> apkg:each lam{{ echo 'DOWNSTREAM_RAN' }}
_rc=$status
printf 'RC=%s\\n' $_rc
printf 'LAST=%s\\n' **{{:get title $'apkg:last'}}
""",
        )
        assert_ok(proc, "action-exit harness")
        assert_eq(len(calls), 1, "action returning 'exit' must stop loop")
        assert_true("QUIT_ACTION" in proc.stdout, f"quit action did not run: {proc.stdout!r}")
        assert_true("DOWNSTREAM_RAN" not in proc.stdout, f"downstream ran after action exit: {proc.stdout!r}")
        assert_true("RC=1" in proc.stdout, f"expected nonzero RC after action exit: {proc.stdout!r}")
        assert_true("LAST=Sentinel Prior" in proc.stdout, f"apkg:last mutated on action exit: {proc.stdout!r}")
        assert_no_leftover_snapshots("action-exit")

        # 3c. --preview stdout-printing lambda and named-function string pass-through
        proc, calls = run_browse_case(
            "preview-stdout-lam",
            [{"exit": 0, "stdout": "\n1\n", "run_preview_index": "1"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
tag='STD9'
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse --preview lam{{ printf 'STDOUT_PREV:%s:%s\\n' $tag **{{:get id $1}} }} $b |> :get items |> :count |> :to json
""",
        )
        assert_ok(proc, "apkg:browse stdout-printing --preview lambda")
        assert_eq(
            calls[0]["preview_result"]["stdout"],
            "STDOUT_PREV:STD9:1\n",
            "stdout-printing preview lambda captured in snapshot",
        )
        assert_no_leftover_snapshots("preview-stdout-lam")

        proc, calls = run_browse_case(
            "preview-named-fn",
            [{"exit": 0, "stdout": "\n2\n", "run_preview_index": "2"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
fn apkg_browse_named_prev {{
    printf 'NAMED_PREV:%s\\n' **{{:get label $1}}
}}
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse --preview apkg_browse_named_prev $b |> :get items |> :count |> :to json
""",
            clean=False,
        )
        assert_ok(proc, "apkg:browse named-fn --preview")
        assert_eq(
            calls[0]["preview_result"]["stdout"],
            "NAMED_PREV:Middle item\n",
            "named-function --preview forwarded to preview.rc",
        )
        assert_no_leftover_snapshots("preview-named-fn")

        # 4. ctrl-o without apkg:jump warns and stays in loop; with apkg:jump invokes it with 1-item bundle + cwd
        proc, calls = run_browse_case(
            "ctrl-o-missing",
            [
                {"exit": 0, "stdout": "ctrl-o\n2\n"},
                {"exit": 0, "stdout": "\n1\n"},
            ],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse $b |> :get items |> :count |> :to json
""",
        )
        assert_ok(proc, "ctrl-o without apkg:jump")
        assert_eq(len(calls), 2, "ctrl-o without apkg:jump must stay in loop")
        assert_true("apkg:jump" in proc.stderr, f"expected apkg:jump stderr note: {proc.stderr!r}")
        assert_eq(json.loads(proc.stdout), 1, "ctrl-o-missing final item count")

        proc, calls = run_browse_case(
            "ctrl-o-present",
            [
                {"exit": 0, "stdout": "ctrl-o\n2\n"},
                {"exit": 0, "stdout": "\n1\n"},
            ],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
namespace apkg {{
    fn jump {{
        printf 'JUMPED:%s:%s\\n' **{{:get cwd $1}} **{{:get {{{{items, 1, id}}}} $1}}
    }}
}}
b={{:read json {rc_quote(str(bundle_json))}}}
_discard={{apkg:browse $b}}
""",
        )
        assert_ok(proc, "ctrl-o with apkg:jump")
        assert_eq(len(calls), 2, "ctrl-o with apkg:jump must stay in loop")
        assert_true(
            f"JUMPED:{work_dir}:2" in proc.stdout,
            f"ctrl-o did not invoke apkg:jump with 1-item bundle preserving cwd: {proc.stdout!r}",
        )

        # 5. Review Focus #4: cancel (130) short-circuits pipeline, leaves apkg:last intact, cleans snapshot
        proc, calls = run_browse_case(
            "cancel",
            [{"exit": 130, "stdout": ""}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
namespace apkg {{ last={{:read json {rc_quote(str(sentinel_json))}}} }}
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse $b |> apkg:each lam{{ echo 'RAN' }}
_rc=$status
printf 'RC=%s\\n' $_rc
printf 'LAST=%s\\n' **{{:get title $'apkg:last'}}
""",
        )
        assert_ok(proc, "cancel harness")
        assert_eq(len(calls), 1, "cancel fzf call count")
        assert_true("RC=1" in proc.stdout, f"expected browse cancel status 1, got: {proc.stdout!r}")
        assert_true("RAN" not in proc.stdout, f"downstream stage ran after cancel: {proc.stdout!r}")
        assert_true("LAST=Sentinel Prior" in proc.stdout, f"apkg:last changed on cancel: {proc.stdout!r}")
        assert_true(
            calls[0]["snap_path"] is not None and not Path(calls[0]["snap_path"]).exists(),
            f"snapshot file leaked after cancel: {calls[0]['snap_path']}",
        )
        assert_no_leftover_snapshots("cancel")

        # 6. Review Focus #4: empty items short-circuits before launching fzf, leaves apkg:last intact
        proc, calls = run_browse_case(
            "empty",
            [{"exit": 0, "stdout": "\n1\n"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
namespace apkg {{ last={{:read json {rc_quote(str(sentinel_json))}}} }}
b={{:read json {rc_quote(str(empty_json))}}}
apkg:browse $b |> apkg:each lam{{ echo 'RAN' }}
_rc=$status
printf 'RC=%s\\n' $_rc
printf 'LAST=%s\\n' **{{:get title $'apkg:last'}}
""",
        )
        assert_ok(proc, "empty harness")
        assert_eq(len(calls), 0, "empty bundle must not launch fzf")
        assert_true("RC=1" in proc.stdout, f"expected empty browse status 1, got: {proc.stdout!r}")
        assert_true("RAN" not in proc.stdout, f"downstream stage ran on empty bundle: {proc.stdout!r}")
        assert_true("LAST=Sentinel Prior" in proc.stdout, f"apkg:last changed on empty bundle: {proc.stdout!r}")
        assert_no_leftover_snapshots("empty")

        # 7. Bare vector auto-wraps into valid bundle
        proc, calls = run_browse_case(
            "bare-vector",
            [{"exit": 0, "stdout": "\n1\n"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
v={{{{ {{{{path: 'alpha.rc'}}}}, {{{{path: 'beta.rc'}}}} }}}}
apkg:browse $v |> :to json
""",
        )
        assert_ok(proc, "apkg:browse bare vector")
        wrapped = json.loads(proc.stdout)
        assert_eq(wrapped["schema_version"], 1, "bare vector wrapped schema_version")
        assert_eq(wrapped["kind"], "generic", "bare vector wrapped kind")
        assert_eq(len(wrapped["items"]), 1, "bare vector picked 1 item")
        assert_eq(wrapped["items"][0]["path"], "alpha.rc", "bare vector item 1 kept")

        # 8. Preview quoting with spaces & apostrophes in RCRS_APKG_ROOT
        quoted_root = tmp_path / "root with 'quote'"
        quoted_root.mkdir()
        shutil.copy2(CORE_RC, quoted_root / "core.rc")
        shutil.copy2(PREVIEW_RC, quoted_root / "preview.rc")
        shutil.copy2(BROWSE_RC, quoted_root / "browse.rc")
        proc, calls = run_browse_case(
            "quoted-root",
            [{"exit": 0, "stdout": "\n2\n", "run_preview_index": "2"}],
            f"""
. {rc_quote(str(quoted_root / 'core.rc'))}
. {rc_quote(str(quoted_root / 'browse.rc'))}
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse $b |> :get items |> :count |> :to json
""",
            extra_env={"RCRS_APKG_ROOT": str(quoted_root)},
        )
        assert_ok(proc, "apkg:browse quoted RCRS_APKG_ROOT")
        assert_eq(calls[0]["preview_result"]["returncode"], 0, f"quoted preview failed: {calls[0]['preview_result']}")
        assert_true("Middle item" in calls[0]["preview_result"]["stdout"], "quoted preview rendered item 2")

        # 9. apkg:open and apkg:open --jump (accept and cancel)
        proc, calls = run_browse_case(
            "open",
            [{"exit": 0, "stdout": "\n1\n"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
b={{:read json {rc_quote(str(bundle_json))}}}
_saved={{apkg:save 'browse-review' $b}}
apkg:open latest |> :to json
""",
        )
        assert_ok(proc, "apkg:open latest")
        assert_true("Browse Review" in proc.stderr, f"apkg:open missing summary stderr: {proc.stderr!r}")
        assert_eq(json.loads(proc.stdout)["items"], [bundle["items"][0]], "apkg:open yielded selected item 1")

        proc, calls = run_browse_case(
            "open-jump",
            [{"exit": 0, "stdout": "\n3\n"}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
namespace apkg {{
    fn jump {{
        printf 'OPEN_JUMPED:%s\\n' **{{:get {{{{items, 1, id}}}} $1}}
    }}
}}
apkg:open --jump latest
""",
        )
        assert_ok(proc, "apkg:open --jump latest")
        assert_true("OPEN_JUMPED:3" in proc.stdout, f"apkg:open --jump did not pass selected item: {proc.stdout!r}")

        proc, calls = run_browse_case(
            "open-jump-cancel",
            [{"exit": 130, "stdout": ""}],
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
namespace apkg {{
    fn jump {{
        echo 'JUMP_SHOULD_NOT_RUN'
    }}
}}
apkg:open --jump latest
printf 'RC=%s\\n' $status
""",
        )
        assert_ok(proc, "apkg:open --jump cancel harness")
        assert_true("JUMP_SHOULD_NOT_RUN" not in proc.stdout, "apkg:open --jump ran after cancel")
        assert_true("RC=1" in proc.stdout, f"apkg:open --jump cancel status not 1: {proc.stdout!r}")

        # 10. Invalid flags, bad hook types, and malformed fzf index output
        for label, bad_cmd in (
            ("unknown-flag", "apkg:browse --bogus $b"),
            ("bad-label", "apkg:browse --label 'not-a-fn' $b"),
            ("bad-actions", "apkg:browse --actions {{{{'ctrl-x': 'not-a-fn'}}}} $b"),
        ):
            proc, _ = run_browse_case(
                label,
                [{"exit": 0, "stdout": "\n1\n"}],
                f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
b={{:read json {rc_quote(str(bundle_json))}}}
{bad_cmd}
""",
            )
            assert_fail(proc, f"apkg:browse rejects {label}")

        for label, bad_out in (("oob-index", "\n99\n"), ("alpha-index", "\nabc\n")):
            proc, calls = run_browse_case(
                label,
                [{"exit": 0, "stdout": bad_out}],
                f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
namespace apkg {{ last={{:read json {rc_quote(str(sentinel_json))}}} }}
b={{:read json {rc_quote(str(bundle_json))}}}
apkg:browse $b
_rc=$status
printf 'RC=%s\\n' $_rc
printf 'LAST=%s\\n' **{{:get title $'apkg:last'}}
""",
            )
            assert_ok(proc, f"bad fzf output harness {label}")
            assert_true("RC=1" in proc.stdout, f"{label} expected RC=1: {proc.stdout!r}")
            assert_true("LAST=Sentinel Prior" in proc.stdout, f"{label} mutated apkg:last: {proc.stdout!r}")
            assert_no_leftover_snapshots(label)

        # apkg:list must never see hidden snapshot files
        proc, _ = run_browse_case(
            "list-clean",
            [],
            f"""
. {rc_quote(str(CORE_RC))}
apkg:list --all |> :to json
""",
        )
        assert_ok(proc, "apkg:list after browse tests")
        listed_paths = [row["path"] for row in json.loads(proc.stdout)]
        assert_true(
            all(".browse-" not in p for p in listed_paths),
            f"apkg:list leaked browse temp file: {listed_paths}",
        )


def test_endpoints(shell: str) -> None:
    assert_true(ENDPOINTS_RC.is_file(), f"missing {ENDPOINTS_RC}")
    chk = subprocess.run(
        [shell, "--check", str(ENDPOINTS_RC)],
        text=True,
        capture_output=True,
        timeout=20,
    )
    assert_ok(chk, "rcrs --check endpoints.rc")

    macos_vscode = Path(
        "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"
    )
    has_macos_vscode = macos_vscode.is_file() and os.access(macos_vscode, os.X_OK)

    def make_editor_recorder(path: Path, log_path: Path, exit_code: int = 0) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            f"""#!/usr/bin/env python3
import json, os, sys
entry = {{"bin": {path.name!r}, "argv": sys.argv[1:], "cwd": os.getcwd()}}
with open({str(log_path)!r}, "a", encoding="utf-8") as fh:
    fh.write(json.dumps(entry) + "\\n")
sys.exit({exit_code})
""",
            encoding="utf-8",
        )
        path.chmod(0o755)

    def make_clipboard_recorder(path: Path, clip_path: Path, exit_code: int = 0) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            f"""#!/usr/bin/env python3
import sys
data = sys.stdin.buffer.read()
with open({str(clip_path)!r}, "wb") as fh:
    fh.write(data)
sys.exit({exit_code})
""",
            encoding="utf-8",
        )
        path.chmod(0o755)

    def read_log(log_path: Path) -> list[dict[str, object]]:
        if not log_path.exists():
            return []
        return [
            json.loads(line)
            for line in log_path.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]

    with tempfile.TemporaryDirectory(prefix="apkg-endpoints-test-") as tmp:
        tmp_path = Path(tmp)
        store_dir = tmp_path / "store"
        other_repo = tmp_path / "other-repo"
        override_dir = tmp_path / "override-repo"
        caller_dir = tmp_path / "caller-dir"
        rel_sub = caller_dir / "rel-sub"
        for d in (other_repo, override_dir, rel_sub):
            d.mkdir(parents=True)

        pwned = tmp_path / "pwned"
        space_file = tmp_path / f"dir with spaces/file $(touch {pwned}).rs"
        space_file.parent.mkdir(parents=True)
        space_file.write_text("fn main() {}\n", encoding="utf-8")
        # Decoy files in caller_dir to catch accidental globbing or wrong cwd
        (caller_dir / "decoy.rs").write_text("decoy\n", encoding="utf-8")

        mock_bin = tmp_path / "mock-bin"
        empty_bin = tmp_path / "empty-bin"
        empty_bin.mkdir()
        editor_log = tmp_path / "editor.log"
        clip_out = tmp_path / "clipboard.txt"

        mock_code = mock_bin / "code"
        mock_insiders = mock_bin / "code-insiders"
        mock_codium = mock_bin / "codium"
        mock_vim = mock_bin / "my-vim"
        mock_fail = mock_bin / "fail-ed"
        mock_spaced = tmp_path / "dir with editor" / "my editor"
        mock_pbcopy = mock_bin / "pbcopy"
        mock_clip = mock_bin / "mock-clip"
        mock_clip_fail = mock_bin / "mock-clip-fail"

        make_editor_recorder(mock_code, editor_log)
        make_editor_recorder(mock_insiders, editor_log)
        make_editor_recorder(mock_codium, editor_log)
        make_editor_recorder(mock_vim, editor_log)
        make_editor_recorder(mock_fail, editor_log, exit_code=7)
        make_editor_recorder(mock_spaced, editor_log)
        make_clipboard_recorder(mock_pbcopy, clip_out)
        make_clipboard_recorder(mock_clip, clip_out)
        make_clipboard_recorder(mock_clip_fail, clip_out, exit_code=3)

        base_env = {
            "RCRS_APKG_DIR": str(store_dir),
            "RCRS_APKG_BIN": shell,
            "RCRS_APKG_ROOT": str(APKG_DIR),
            "RCRS_APKG_EDITOR": "",
            "RCRS_APKG_CLIPBOARD_CMD": "",
            "VISUAL": "",
            "EDITOR": "",
            "PATH": f"{empty_bin}:/usr/bin:/bin",
        }

        def run_ep(
            script: str,
            *,
            cwd: Path = caller_dir,
            extra_env: dict[str, str] | None = None,
        ) -> subprocess.CompletedProcess[str]:
            env = dict(base_env)
            if extra_env:
                env.update(extra_env)
            return run_rcrs(
                shell,
                f". {rc_quote(str(CORE_RC))}\n. {rc_quote(str(ENDPOINTS_RC))}\n{script}\n",
                cwd=cwd,
                env=env,
            )

        # 1. apkg:resolve-editor precedence and style detection
        for ed_path, expected_style in (
            (mock_code, "vscode"),
            (mock_insiders, "vscode"),
            (mock_codium, "vscode"),
            (mock_vim, "generic"),
            (mock_spaced, "generic"),
        ):
            proc = run_ep(
                "apkg:resolve-editor |> :to json",
                extra_env={
                    "RCRS_APKG_EDITOR": str(ed_path),
                    "VISUAL": "/should/not/win-visual",
                    "EDITOR": "/should/not/win-editor",
                },
            )
            assert_ok(proc, f"resolve-editor RCRS_APKG_EDITOR={ed_path.name}")
            resolved = json.loads(proc.stdout)
            assert_eq(resolved["bin"], str(ed_path), f"resolve-editor bin for {ed_path.name}")
            assert_eq(resolved["style"], expected_style, f"resolve-editor style for {ed_path.name}")

        # Multi-word RCRS_APKG_EDITOR keeps extra args separately without eval
        proc = run_ep(
            "apkg:resolve-editor |> :to json",
            extra_env={"RCRS_APKG_EDITOR": f"{mock_vim} --wait"},
        )
        assert_ok(proc, "resolve-editor multi-word")
        resolved = json.loads(proc.stdout)
        assert_eq(resolved["bin"], str(mock_vim), "multi-word bin")
        assert_eq(resolved["style"], "generic", "multi-word style")
        assert_eq(resolved.get("args"), ["--wait"], "multi-word args")

        # Whitespace-only RCRS_APKG_EDITOR falls through to code on PATH
        proc = run_ep(
            "apkg:resolve-editor |> :to json",
            extra_env={
                "RCRS_APKG_EDITOR": "   ",
                "PATH": f"{mock_bin}:/usr/bin:/bin",
                "VISUAL": str(mock_vim),
                "EDITOR": str(mock_fail),
            },
        )
        assert_ok(proc, "resolve-editor code on PATH")
        resolved = json.loads(proc.stdout)
        assert_eq(resolved["bin"], str(mock_code), "code on PATH wins over VISUAL/EDITOR")
        assert_eq(resolved["style"], "vscode", "code on PATH style")

        # Fallback after code on PATH
        if has_macos_vscode:
            proc = run_ep(
                "apkg:resolve-editor |> :to json",
                extra_env={"VISUAL": str(mock_vim), "EDITOR": str(mock_fail)},
            )
            assert_ok(proc, "resolve-editor macOS VS Code fallback")
            resolved = json.loads(proc.stdout)
            assert_eq(resolved["bin"], str(macos_vscode), "macOS VS Code app bundle path")
            assert_eq(resolved["style"], "vscode", "macOS VS Code style")
        else:
            proc = run_ep(
                "apkg:resolve-editor |> :to json",
                extra_env={"VISUAL": str(mock_vim), "EDITOR": str(mock_fail)},
            )
            assert_ok(proc, "resolve-editor VISUAL fallback")
            resolved = json.loads(proc.stdout)
            assert_eq(resolved["bin"], str(mock_vim), "VISUAL fallback bin")
            assert_eq(resolved["style"], "generic", "VISUAL fallback style")

            proc = run_ep(
                "apkg:resolve-editor |> :to json",
                extra_env={"EDITOR": str(mock_vim)},
            )
            assert_ok(proc, "resolve-editor EDITOR fallback")
            resolved = json.loads(proc.stdout)
            assert_eq(resolved["bin"], str(mock_vim), "EDITOR fallback bin")
            assert_eq(resolved["style"], "generic", "EDITOR fallback style")

        # 2. Review Focus #1 & #5: apkg:jump vscode style, adversarial paths, cross-dir cwd, pathless skip
        weird_rel = "-dash's file *.rs"
        jump_bundle = {
            "schema_version": 1,
            "title": "Jump Review",
            "summary": "Adversarial jump targets.",
            "kind": "review",
            "cwd": str(other_repo),
            "source": "codex",
            "items": [
                {"id": "1", "label": "Leading dash + glob", "path": weird_rel, "line": 42},
                {"id": "2", "label": "Spaces and $(...)", "path": str(space_file)},
                {"id": "3", "label": "Missing path"},
                {"id": "4", "label": "Null path", "path": None},
                {"id": "5", "label": "Empty path", "path": ""},
            ],
        }
        jump_json = tmp_path / "jump-bundle.json"
        jump_json.write_text(json.dumps(jump_bundle), encoding="utf-8")

        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:jump $b",
            cwd=caller_dir,
            extra_env={"RCRS_APKG_EDITOR": str(mock_code)},
        )
        assert_ok(proc, "apkg:jump vscode adversarial")
        calls = read_log(editor_log)
        assert_eq(len(calls), 1, "jump should invoke editor once")
        assert_eq(
            calls[0]["argv"],
            ["-g", f"{other_repo}/{weird_rel}:42", str(space_file)],
            "vscode jump argv exact literal resolved paths",
        )
        assert_true(not pwned.exists(), "command substitution in path must never execute")

        # --cwd override replaces bundle cwd for relative paths, keeps absolute paths intact
        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:jump --cwd {rc_quote(str(override_dir))} $b",
            cwd=caller_dir,
            extra_env={"RCRS_APKG_EDITOR": str(mock_code)},
        )
        assert_ok(proc, "apkg:jump --cwd override")
        calls = read_log(editor_log)
        assert_eq(
            calls[0]["argv"],
            ["-g", f"{override_dir}/{weird_rel}:42", str(space_file)],
            "--cwd override must beat bundle cwd",
        )

        # Relative --cwd and ./ leading-dash path canonicalize to absolute path starting with /
        rel_bundle = {
            "schema_version": 1,
            "title": "Rel Cwd",
            "summary": "Relative cwd test.",
            "kind": "files",
            "items": [{"id": "1", "label": "dash", "path": "./-dash.rs", "line": 7}],
        }
        rel_json = tmp_path / "rel-bundle.json"
        rel_json.write_text(json.dumps(rel_bundle), encoding="utf-8")
        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(rel_json))}}}\napkg:jump --cwd rel-sub $b",
            cwd=caller_dir,
            extra_env={"RCRS_APKG_EDITOR": str(mock_code)},
        )
        assert_ok(proc, "apkg:jump relative --cwd")
        calls = read_log(editor_log)
        assert_eq(
            calls[0]["argv"],
            ["-g", f"{rel_sub.resolve()}/-dash.rs:7"],
            "relative --cwd must yield absolute normalized path",
        )

        # Generic style: single with line, single without line, multiple items, multi-word editor
        single_line = {
            "schema_version": 1,
            "title": "Single Line",
            "summary": "Generic editor single line.",
            "kind": "files",
            "cwd": str(other_repo),
            "items": [{"id": "1", "label": "one", "path": "-lead.rc", "line": 12}],
        }
        single_noline = {
            "schema_version": 1,
            "title": "Single No Line",
            "summary": "Generic editor no line.",
            "kind": "files",
            "cwd": str(other_repo),
            "items": [{"id": "1", "label": "one", "path": "-lead.rc"}],
        }
        single_line_json = tmp_path / "single-line.json"
        single_noline_json = tmp_path / "single-noline.json"
        single_line_json.write_text(json.dumps(single_line), encoding="utf-8")
        single_noline_json.write_text(json.dumps(single_noline), encoding="utf-8")

        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(single_line_json))}}}\napkg:jump $b",
            extra_env={"RCRS_APKG_EDITOR": f"{mock_vim} --wait"},
        )
        assert_ok(proc, "apkg:jump generic single with line + args")
        assert_eq(
            read_log(editor_log)[0]["argv"],
            ["--wait", "+12", "--", f"{other_repo}/-lead.rc"],
            "generic single item with line argv",
        )

        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(single_noline_json))}}}\napkg:jump $b",
            extra_env={"RCRS_APKG_EDITOR": str(mock_vim)},
        )
        assert_ok(proc, "apkg:jump generic single without line")
        assert_eq(
            read_log(editor_log)[0]["argv"],
            ["--", f"{other_repo}/-lead.rc"],
            "generic single item without line argv",
        )

        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:jump $b",
            extra_env={"RCRS_APKG_EDITOR": str(mock_vim)},
        )
        assert_ok(proc, "apkg:jump generic multiple items")
        assert_eq(
            read_log(editor_log)[0]["argv"],
            ["--", f"{other_repo}/{weird_rel}", str(space_file)],
            "generic multiple items argv",
        )

        # Standalone apkg:jump defaults to apkg:last
        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"namespace apkg {{ last={{:read json {rc_quote(str(jump_json))}}} }}\napkg:jump",
            cwd=caller_dir,
            extra_env={"RCRS_APKG_EDITOR": str(mock_code)},
        )
        assert_ok(proc, "standalone apkg:jump using apkg:last")
        assert_eq(
            read_log(editor_log)[0]["argv"],
            ["-g", f"{other_repo}/{weird_rel}:42", str(space_file)],
            "standalone apkg:jump uses apkg:last",
        )

        # All-pathless bundle warns on stderr, returns nonzero, never launches editor
        pathless_bundle = {
            "schema_version": 1,
            "title": "No Paths",
            "summary": "Only conceptual items.",
            "kind": "options",
            "items": [
                {"id": "1", "label": "Option A"},
                {"id": "2", "label": "Option B", "path": None},
                {"id": "3", "label": "Option C", "path": ""},
            ],
        }
        pathless_json = tmp_path / "pathless.json"
        pathless_json.write_text(json.dumps(pathless_bundle), encoding="utf-8")
        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(pathless_json))}}}\napkg:jump $b",
            extra_env={"RCRS_APKG_EDITOR": str(mock_code)},
        )
        assert_fail(proc, "all-pathless bundle jump fails")
        assert_true(proc.stderr.strip() != "", "all-pathless jump must warn on stderr")
        assert_eq(read_log(editor_log), [], "all-pathless jump must not invoke editor")

        # Editor nonzero exit propagates
        proc = run_ep(
            f"b={{:read json {rc_quote(str(single_noline_json))}}}\napkg:jump $b",
            extra_env={"RCRS_APKG_EDITOR": str(mock_fail)},
        )
        assert_fail(proc, "failing editor propagates failure")
        assert_eq(proc.returncode, 7, "editor exit code propagated")

        # 3. apkg:handback tests
        # Standalone apkg:last + --note 'focus here' -> saves .handback.json and prints inline JSON
        proc = run_ep(
            f"namespace apkg {{ last={{:read json {rc_quote(str(jump_json))}}} }}\napkg:handback --note 'focus here'",
        )
        assert_ok(proc, "standalone apkg:handback --note")
        emitted_hb = json.loads(proc.stdout)
        assert_eq(emitted_hb["schema_version"], 1, "handback schema_version")
        assert_eq(emitted_hb["note"], "focus here", "handback note")
        assert_eq(
            emitted_hb["source_bundle"],
            {
                "title": "Jump Review",
                "kind": "review",
                "cwd": str(other_repo),
                "source": "codex",
            },
            "handback source_bundle",
        )
        assert_eq(emitted_hb["selected_items"], jump_bundle["items"], "handback selected_items")
        hb_files = sorted(store_dir.glob("*.handback.json"))
        assert_eq(len(hb_files), 1, "one .handback.json saved")
        saved_hb = json.loads(hb_files[0].read_text(encoding="utf-8"))
        assert_eq(saved_hb, emitted_hb, "saved handback matches emitted JSON")

        # apkg:list --all must never include .handback.json
        proc = run_ep("apkg:list --all |> :to json")
        assert_ok(proc, "apkg:list excludes handback files")
        assert_eq(json.loads(proc.stdout), [], "no .apkg.json bundles listed")

        # Exact 4096-byte boundary (<= 4096 inline, > 4096 path reference)
        def make_handback_bundle(detail_text: str) -> tuple[dict[str, object], int]:
            b = {
                "schema_version": 1,
                "title": "Size Test",
                "summary": "Check 4096 threshold.",
                "kind": "review",
                "cwd": str(other_repo),
                "source": "codex",
                "items": [{"id": "1", "label": "size", "detail": detail_text}],
            }
            hb_obj = {
                "schema_version": 1,
                "note": "",
                "source_bundle": {
                    "title": b["title"],
                    "kind": b["kind"],
                    "cwd": b["cwd"],
                    "source": b["source"],
                },
                "selected_items": b["items"],
            }
            size = len(json.dumps(hb_obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8"))
            return b, size

        _, base_size = make_handback_bundle("")
        exact_4096_b, sz_4096 = make_handback_bundle("x" * (4096 - base_size))
        assert_eq(sz_4096, 4096, "exact 4096-byte fixture")
        exact_4097_b, sz_4097 = make_handback_bundle("x" * (4097 - base_size))
        assert_eq(sz_4097, 4097, "exact 4097-byte fixture")
        utf8_big_b, sz_utf8 = make_handback_bundle("é" * 2100)
        assert_true(len("é" * 2100) < 4096 and sz_utf8 > 4096, "multibyte UTF-8 fixture exceeds 4096 bytes")

        b4096_json = tmp_path / "b4096.json"
        b4097_json = tmp_path / "b4097.json"
        butf8_json = tmp_path / "butf8.json"
        b4096_json.write_text(json.dumps(exact_4096_b), encoding="utf-8")
        b4097_json.write_text(json.dumps(exact_4097_b), encoding="utf-8")
        butf8_json.write_text(json.dumps(utf8_big_b, ensure_ascii=False), encoding="utf-8")

        before = set(store_dir.glob("*.handback.json"))
        proc = run_ep(f"b={{:read json {rc_quote(str(b4096_json))}}}\napkg:handback $b")
        assert_ok(proc, "handback exact 4096 bytes inline")
        assert_true(len(proc.stdout.rstrip("\n").encode("utf-8")) == 4096, "4096-byte inline output length")
        assert_eq(json.loads(proc.stdout)["selected_items"][0]["id"], "1", "4096-byte inline JSON valid")
        after = set(store_dir.glob("*.handback.json"))
        assert_eq(len(after - before), 1, "4096-byte handback saved file")

        before = after
        proc = run_ep(f"b={{:read json {rc_quote(str(b4097_json))}}}\napkg:handback $b")
        assert_ok(proc, "handback 4097 bytes emits path")
        after = set(store_dir.glob("*.handback.json"))
        new_files = list(after - before)
        assert_eq(len(new_files), 1, "4097-byte handback saved file")
        assert_true(str(new_files[0]) in proc.stdout, f"4097-byte output missing saved path: {proc.stdout!r}")
        assert_true("{" not in proc.stdout, f"4097-byte output should be path reference, not JSON: {proc.stdout[:120]!r}")

        before = after
        proc = run_ep(f"b={{:read json {rc_quote(str(butf8_json))}}}\napkg:handback $b")
        assert_ok(proc, "handback multibyte UTF-8 > 4096 bytes emits path")
        after = set(store_dir.glob("*.handback.json"))
        new_files = list(after - before)
        assert_eq(len(new_files), 1, "UTF-8 handback saved file")
        assert_true(str(new_files[0]) in proc.stdout, "UTF-8 output missing saved path")
        assert_true("{" not in proc.stdout, "UTF-8 output should be path reference")

        # --inline overrides > 4096 threshold
        before = after
        clip_out.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(b4097_json))}}}\napkg:handback --inline --copy $b",
            extra_env={"RCRS_APKG_CLIPBOARD_CMD": str(mock_clip)},
        )
        assert_ok(proc, "handback --inline --copy on >4096")
        after = set(store_dir.glob("*.handback.json"))
        assert_eq(len(after - before), 1, "--inline still saves file")
        assert_eq(json.loads(proc.stdout)["source_bundle"]["title"], "Size Test", "--inline emitted JSON")
        assert_eq(clip_out.read_text(encoding="utf-8"), proc.stdout, "--copy matched inline stdout")

        # --path overrides <= 4096 threshold + --copy
        before = after
        clip_out.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:handback --path --copy $b",
            extra_env={"RCRS_APKG_CLIPBOARD_CMD": str(mock_clip)},
        )
        assert_ok(proc, "handback --path --copy on <=4096")
        after = set(store_dir.glob("*.handback.json"))
        new_files = list(after - before)
        assert_eq(len(new_files), 1, "--path saved file")
        assert_true(str(new_files[0]) in proc.stdout, "--path output contains saved file path")
        assert_true("{" not in proc.stdout, "--path output is path reference")
        assert_eq(clip_out.read_text(encoding="utf-8"), proc.stdout, "--copy matched path stdout")

        # --copy falls back to pbcopy on PATH
        clip_out.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:handback --no-save --copy $b",
            extra_env={"PATH": f"{mock_bin}:/usr/bin:/bin"},
        )
        assert_ok(proc, "handback --no-save --copy pbcopy fallback")
        assert_eq(set(store_dir.glob("*.handback.json")), after, "--no-save created no file")
        assert_eq(clip_out.read_text(encoding="utf-8"), proc.stdout, "pbcopy fallback received stdout")

        # --no-save on >4096 (auto -> path) fails cleanly without printing or copying
        clip_out.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(b4097_json))}}}\napkg:handback --no-save --copy $b",
            extra_env={"RCRS_APKG_CLIPBOARD_CMD": str(mock_clip)},
        )
        assert_fail(proc, "handback --no-save on >4096 rejected")
        assert_eq(proc.stdout, "", "--no-save on >4096 emits nothing to stdout")
        assert_true(
            "--inline" in proc.stderr and "--no-save" in proc.stderr,
            f"expected actionable diagnostic, got: {proc.stderr!r}",
        )
        assert_true(not clip_out.exists(), "--no-save on >4096 must not write clipboard")
        assert_eq(set(store_dir.glob("*.handback.json")), after, "--no-save on >4096 saved no file")

        # --no-save --inline on >4096 writes no file and prints JSON
        proc = run_ep(
            f"b={{:read json {rc_quote(str(b4097_json))}}}\napkg:handback --no-save --inline $b",
        )
        assert_ok(proc, "handback --no-save --inline on >4096")
        assert_eq(set(store_dir.glob("*.handback.json")), after, "--no-save --inline created no file")
        assert_eq(len(proc.stdout.rstrip("\n").encode("utf-8")), 4097, "--no-save --inline emitted full JSON")

        # --path combined with --no-save fails cleanly
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:handback --path --no-save $b",
        )
        assert_fail(proc, "handback --path --no-save rejected")
        assert_eq(set(store_dir.glob("*.handback.json")), after, "--path --no-save saved no file")

        # --inline combined with --path fails cleanly
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:handback --inline --path $b",
        )
        assert_fail(proc, "handback --inline --path rejected")

        # Failing clipboard command propagates failure
        proc = run_ep(
            f"b={{:read json {rc_quote(str(jump_json))}}}\napkg:handback --no-save --copy $b",
            extra_env={"RCRS_APKG_CLIPBOARD_CMD": str(mock_clip_fail)},
        )
        assert_fail(proc, "handback failing clipboard command fails")

        # Standalone resolve-editor works without core.rc; unclosed quote fails closed
        proc = run_rcrs(
            shell,
            f". {rc_quote(str(ENDPOINTS_RC))}\napkg:resolve-editor |> :to json\n",
            cwd=caller_dir,
            env=dict(base_env, PATH=f"{mock_bin}:/usr/bin:/bin"),
        )
        assert_ok(proc, "standalone resolve-editor without core.rc")
        assert_eq(json.loads(proc.stdout)["style"], "vscode", "standalone resolve-editor style")

        proc = run_ep(
            "apkg:resolve-editor",
            extra_env={"RCRS_APKG_EDITOR": "'unclosed"},
        )
        assert_fail(proc, "resolve-editor rejects unclosed quote")

        # xclip fallback passes -selection clipboard when pbcopy/wl-copy absent
        xclip_log = tmp_path / "xclip.json"
        xclip_bin = tmp_path / "xclip-only-bin"
        xclip_bin.mkdir()
        for tool in (
            "awk", "env", "wc", "test", "id", "stat", "mkdir", "chmod",
            "date", "rm", "mv", "pwd", "printf", "echo", "cat", "find",
            "sort", "mktemp", "python3",
        ):
            p_tool = shutil.which(tool)
            if p_tool:
                (xclip_bin / tool).symlink_to(p_tool)
        mock_xclip = xclip_bin / "xclip"
        mock_xclip.write_text(
            f"""#!/usr/bin/env python3
import json, sys
with open({str(xclip_log)!r}, "w", encoding="utf-8") as fh:
    fh.write(json.dumps({{"argv": sys.argv[1:], "stdin": sys.stdin.read()}}))
""",
            encoding="utf-8",
        )
        mock_xclip.chmod(0o755)

        no_opts_bundle = {
            "schema_version": 1,
            "title": "No Opts",
            "summary": "Missing cwd and source.",
            "kind": "options",
            "items": [{"id": "1", "label": "opt"}],
        }
        no_opts_json = tmp_path / "no-opts.json"
        no_opts_json.write_text(json.dumps(no_opts_bundle), encoding="utf-8")
        proc = run_ep(
            f"b={{:read json {rc_quote(str(no_opts_json))}}}\napkg:handback --no-save --copy $b",
            extra_env={"PATH": str(xclip_bin)},
        )
        assert_ok(proc, "handback --copy xclip fallback")
        no_opts_hb = json.loads(proc.stdout)
        assert_eq(no_opts_hb["source_bundle"]["cwd"], None, "missing cwd becomes null")
        assert_eq(no_opts_hb["source_bundle"]["source"], None, "missing source becomes null")
        xc = json.loads(xclip_log.read_text(encoding="utf-8"))
        assert_eq(xc["argv"], ["-selection", "clipboard"], "xclip argv")
        assert_eq(xc["stdin"], proc.stdout, "xclip stdin matches stdout")

        # Filename with embedded tab and newline is preserved verbatim in jump
        nl_bundle = {
            "schema_version": 1,
            "title": "Tab Newline",
            "summary": "Embedded tab and newline.",
            "kind": "files",
            "cwd": str(other_repo),
            "items": [{"id": "1", "label": "nl", "path": "a\tb\nc.rs", "line": 3}],
        }
        nl_json = tmp_path / "nl.json"
        nl_json.write_text(json.dumps(nl_bundle), encoding="utf-8")
        editor_log.unlink(missing_ok=True)
        proc = run_ep(
            f"b={{:read json {rc_quote(str(nl_json))}}}\napkg:jump $b",
            extra_env={"RCRS_APKG_EDITOR": str(mock_code)},
        )
        assert_ok(proc, "apkg:jump embedded tab/newline")
        assert_eq(
            read_log(editor_log)[0]["argv"],
            ["-g", f"{other_repo}/a\tb\nc.rs:3"],
            "tab and newline preserved verbatim in jump argv",
        )

        # Real core.rc + browse.rc + endpoints.rc integration: apkg:open --jump
        mock_fzf = mock_bin / "fzf"
        mock_fzf.write_text(
            "#!/usr/bin/env python3\nimport sys\nsys.stdin.read()\nsys.stdout.write('\\n1\\n')\n",
            encoding="utf-8",
        )
        mock_fzf.chmod(0o755)
        editor_log.unlink(missing_ok=True)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(CORE_RC))}
. {rc_quote(str(BROWSE_RC))}
. {rc_quote(str(ENDPOINTS_RC))}
b={{:read json {rc_quote(str(jump_json))}}}
apkg:save 'open-jump' $b >[1]/dev/null
apkg:open --jump latest
""",
            cwd=other_repo,
            env=dict(base_env, RCRS_APKG_EDITOR=str(mock_code), PATH=f"{mock_bin}:/usr/bin:/bin"),
        )
        assert_ok(proc, "apkg:open --jump integration")
        assert_eq(
            read_log(editor_log)[0]["argv"],
            ["-g", f"{other_repo}/{weird_rel}:42"],
            "apkg:open --jump passes selected item verbatim",
        )


def test_ask(shell: str) -> None:
    assert_true(ASK_RC.is_file(), f"missing {ASK_RC}")
    chk = subprocess.run(
        [shell, "--check", str(ASK_RC)],
        text=True,
        capture_output=True,
        timeout=20,
    )
    assert_ok(chk, "rcrs --check ask.rc")

    with tempfile.TemporaryDirectory(prefix="apkg-ask-test-") as tmp:
        tmp_path = Path(tmp)
        store_dir = tmp_path / "store"
        ws_dir = tmp_path / "workspace"
        ws_dir.mkdir(parents=True)
        ws_real = ws_dir.resolve()
        bin_dir = tmp_path / "mock-bin"
        bin_dir.mkdir()
        sentinel = tmp_path / "pwned"

        base_env = {
            "RCRS_APKG_DIR": str(store_dir),
            "RCRS_APKG_BIN": shell,
            "RCRS_APKG_ROOT": str(APKG_DIR),
        }

        def run_ask(
            body: str,
            *,
            extra_env: dict[str, str] | None = None,
            cwd: Path | None = None,
        ) -> subprocess.CompletedProcess[str]:
            env = dict(base_env)
            if extra_env:
                env.update(extra_env)
            return run_rcrs(
                shell,
                f". {rc_quote(str(CORE_RC))}\n. {rc_quote(str(ASK_RC))}\n{body}\n",
                cwd=cwd or ws_dir,
                env=env,
            )

        def list_store_entries() -> tuple[set[str], set[str]]:
            if not store_dir.exists():
                return set(), set()
            bundles = {p.name for p in store_dir.glob("*.apkg.json")}
            temps = {p.name for p in store_dir.iterdir() if p.name.startswith(".ask-")}
            return bundles, temps

        def make_mock_cli(name: str, log_path: Path) -> Path:
            script = bin_dir / name
            script.write_text(
                f"""#!/usr/bin/env python3
import json, os, sys

log_path = {str(log_path)!r}
argv = sys.argv[1:]
stdin_text = sys.stdin.read()
record = {{"argv": argv, "stdin": stdin_text, "cwd": os.getcwd()}}
with open(log_path, "w", encoding="utf-8") as fh:
    fh.write(json.dumps(record))

stderr_text = os.environ.get("MOCK_STDERR", "")
if stderr_text:
    sys.stderr.write(stderr_text)

mode = os.environ.get("MOCK_MODE", "stdout")
payload = os.environ.get("MOCK_PAYLOAD", "")
stdout_banner = os.environ.get("MOCK_STDOUT_BANNER", "")
exit_code = int(os.environ.get("MOCK_EXIT", "0"))

if mode == "codex":
    out_file = None
    for i, a in enumerate(argv):
        if a == "-o" and i + 1 < len(argv):
            out_file = argv[i + 1]
    if out_file is not None and os.environ.get("MOCK_WRITE_OUT", "1") == "1":
        with open(out_file, "w", encoding="utf-8") as fh:
            fh.write(payload)
    if stdout_banner:
        sys.stdout.write(stdout_banner)
else:
    sys.stdout.write(payload)

sys.exit(exit_code)
""",
                encoding="utf-8",
            )
            script.chmod(0o755)
            return script

        codex_log = tmp_path / "codex.json"
        agy_log = tmp_path / "agy.json"
        claude_log = tmp_path / "claude.json"
        custom_log = tmp_path / "custom.json"
        mock_codex = make_mock_cli("codex", codex_log)
        mock_agy = make_mock_cli("agy", agy_log)
        mock_claude = make_mock_cli("claude", claude_log)
        mock_custom = make_mock_cli("custom", custom_log)

        cli_env = {
            "RCRS_APKG_CODEX_BIN": str(mock_codex),
            "RCRS_APKG_AGY_BIN": str(mock_agy),
            "RCRS_APKG_CLAUDE_BIN": str(mock_claude),
            "RCRS_APKG_CUSTOM_CMD": str(mock_custom),
        }

        strict_payload = {
            "schema_version": 1,
            "title": "Strict Ask Result",
            "summary": "Two concise findings.",
            "kind": "review",
            "cwd": None,
            "created_at": None,
            "source": None,
            "script": None,
            "items": [
                {
                    "id": "1",
                    "label": "Move target",
                    "group": "high",
                    "detail": None,
                    "path": "src/a.rc",
                    "line": 12,
                    "end_line": None,
                    "action": {
                        "op": "move",
                        "from": "old.rc",
                        "to": "new.rc",
                        "argv": None,
                    },
                    "tags": None,
                },
                {
                    "id": "2",
                    "label": "All-null action",
                    "group": None,
                    "detail": "Keep this detail.",
                    "path": None,
                    "line": None,
                    "end_line": None,
                    "action": {
                        "op": None,
                        "from": None,
                        "to": None,
                        "argv": None,
                    },
                    "tags": ["check"],
                },
                {
                    "id": "3",
                    "label": "Null action field",
                    "group": None,
                    "detail": None,
                    "path": None,
                    "line": None,
                    "end_line": None,
                    "action": None,
                    "tags": None,
                },
            ],
        }
        strict_json = json.dumps(strict_payload)

        # 0. Sourcing ask.rc without core.rc fails cleanly when calling apkg:ask
        proc = run_rcrs(
            shell,
            f". {rc_quote(str(ASK_RC))}\napkg:ask codex 'hi'\n",
            cwd=ws_dir,
            env=dict(base_env, **cli_env),
        )
        assert_fail(proc, "ask.rc requires core.rc")
        assert_true("core.rc" in proc.stderr, f"expected core.rc diagnostic, got: {proc.stderr!r}")

        # 1. codex strict default flags, noisy stderr + stdout banner, null stripping, source/cwd stamping, --slug
        codex_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask codex --model o3-mini --slug 'custom-slug' 'review changes' |> :get summary |> :to json",
            extra_env=dict(
                cli_env,
                MOCK_MODE="codex",
                MOCK_PAYLOAD=strict_json,
                MOCK_STDERR="WARNING: noisy stderr line\n",
                MOCK_STDOUT_BANNER="codex banner stdout noise\n",
            ),
        )
        assert_ok(proc, "codex strict default with noisy stderr")
        assert_eq(json.loads(proc.stdout), "Two concise findings.", "codex |> :get summary")
        assert_true("Strict Ask Result" in proc.stderr, "codex prints summary to stderr")
        assert_true("Two concise findings." in proc.stderr, "codex prints summary body to stderr")

        rec = json.loads(codex_log.read_text(encoding="utf-8"))
        argv = rec["argv"]
        assert_eq(argv[0], "exec", "codex subcommand")
        assert_eq(argv[-1], "-", "codex reads prompt from stdin with -")
        out_idx = argv.index("-o")
        expected_codex_prefix = [
            "exec",
            "--sandbox", "read-only",
            "--ephemeral",
            "--skip-git-repo-check",
            "--ignore-user-config",
            "--ignore-rules",
            "--disable", "apps",
            "--disable", "plugins",
            "--disable", "hooks",
            "--disable", "multi_agent_v2",
            "--web-search", "disabled",
            "-c", 'approval_policy="never"',
            "-c", "mcp_servers={}",
            "-m", "o3-mini",
            "--output-schema", str(STRICT_SCHEMA_PATH.resolve()),
            "-o", argv[out_idx + 1],
            "--color", "never",
            "-",
        ]
        assert_eq(argv, expected_codex_prefix, "codex exact strict argv")
        assert_eq(rec["stdin"], "review changes", "codex prompt stdin")

        bundles, temps = list_store_entries()
        assert_eq(len(bundles), 1, "one bundle saved")
        assert_eq(temps, set(), "no leftover .ask-* temp files after codex")
        saved_name = next(iter(bundles))
        assert_true(saved_name.endswith("-custom-slug.apkg.json"), f"slug applied: {saved_name}")
        saved = json.loads((store_dir / saved_name).read_text(encoding="utf-8"))
        assert_eq(saved["source"], "codex", "codex source stamped")
        assert_eq(Path(saved["cwd"]).resolve(), ws_real, "codex cwd stamped")
        assert_true("script" not in saved, "null root script stripped")
        assert_true("created_at" in saved and saved["created_at"], "save populated created_at")
        it0, it1, it2 = saved["items"]
        assert_true("detail" not in it0 and "end_line" not in it0 and "tags" not in it0, "null item fields stripped on item 1")
        assert_eq(it0["action"], {"op": "move", "from": "old.rc", "to": "new.rc"}, "null action.argv stripped")
        assert_true("action" not in it1, "all-null action dict omitted")
        assert_eq(it1["tags"], ["check"], "non-null tags preserved")
        assert_true("action" not in it2, "null action omitted")

        # 2. codex --inherit-config drops restrictions, keeps read-only/ephemeral/schema
        codex_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask --inherit-config -q codex 'review' |> :to json",
            extra_env=dict(cli_env, MOCK_MODE="codex", MOCK_PAYLOAD=strict_json),
        )
        assert_ok(proc, "codex --inherit-config -q")
        assert_eq(proc.stderr, "", "-q suppresses summary stderr")
        argv = json.loads(codex_log.read_text(encoding="utf-8"))["argv"]
        for forbidden in ("--ignore-user-config", "--ignore-rules", "--disable", "--web-search", "-c"):
            assert_true(forbidden not in argv, f"codex --inherit-config must drop {forbidden}: {argv}")
        for required in ("exec", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check", "--output-schema", "--color", "never", "-"):
            assert_true(required in argv, f"codex --inherit-config must keep {required}: {argv}")
        _, temps = list_store_entries()
        assert_eq(temps, set(), "no leftover temp files after codex inherit-config")

        # 3. codex --no-tools fails closed without invoking mock codex
        codex_log.unlink(missing_ok=True)
        bundles_before, _ = list_store_entries()
        proc = run_ask(
            "apkg:ask codex --no-tools 'review'",
            extra_env=dict(cli_env, MOCK_MODE="codex", MOCK_PAYLOAD=strict_json),
        )
        assert_fail(proc, "codex --no-tools fails closed")
        assert_true("--no-tools" in proc.stderr, f"codex --no-tools diagnostic: {proc.stderr!r}")
        assert_true(not codex_log.exists(), "codex must never be invoked with --no-tools")
        bundles_after, temps = list_store_entries()
        assert_eq(bundles_after, bundles_before, "codex --no-tools saves nothing")
        assert_eq(temps, set(), "codex --no-tools leaves no temp files")

        # 4. agy strict default flags + wrapped JSON envelopes + --inherit-config + --no-tools fail-closed
        agy_structured_env = json.dumps({
            "structured_output": {
                "schema_version": 1,
                "title": "Agy Structured",
                "summary": "From structured_output.",
                "kind": "explore",
                "cwd": "/explicit/cwd",
                "source": "custom-agent",
                "items": [{"id": "a1", "label": "One", "detail": None}],
            },
            "result": "prose text that should not win over structured_output",
        })
        agy_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask agy --model gemini-2.5 --quiet 'explore repo' |> :to json",
            extra_env=dict(
                cli_env,
                MOCK_MODE="stdout",
                MOCK_PAYLOAD=agy_structured_env,
                MOCK_STDERR="agy stderr notice\n",
            ),
        )
        assert_ok(proc, "agy strict default with structured_output envelope")
        out_b = json.loads(proc.stdout)
        assert_eq(out_b["title"], "Agy Structured", "structured_output unwrapped")
        assert_eq(out_b["cwd"], "/explicit/cwd", "explicit non-null cwd preserved")
        assert_eq(out_b["source"], "custom-agent", "explicit non-null source preserved")
        assert_true("detail" not in out_b["items"][0], "agy null item field stripped")
        assert_true("Agy Structured" not in proc.stderr, "--quiet suppresses summary stderr")
        agy_rec = json.loads(agy_log.read_text(encoding="utf-8"))
        assert_eq(
            agy_rec["argv"],
            [
                "--print",
                "--sandbox",
                "--mode", "plan",
                "--disable-slash-commands",
                "--output-format", "json",
                "--json-schema", str(SCHEMA_PATH.resolve()),
                "--model", "gemini-2.5",
            ],
            "agy exact strict argv",
        )
        assert_eq(agy_rec["stdin"], "explore repo", "agy prompt stdin")

        # agy --inherit-config keeps --sandbox and --mode plan, drops --disable-slash-commands
        agy_result_str_env = json.dumps({
            "structured_output": None,
            "result": json.dumps({
                "schema_version": 1,
                "title": "Agy Result String",
                "summary": "Parsed from JSON string result.",
                "kind": "options",
                "items": [],
            }),
        })
        agy_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask agy --inherit-config -q 'compare options' |> :to json",
            extra_env=dict(cli_env, MOCK_MODE="stdout", MOCK_PAYLOAD=agy_result_str_env),
        )
        assert_ok(proc, "agy --inherit-config with stringified result envelope")
        out_b = json.loads(proc.stdout)
        assert_eq(out_b["title"], "Agy Result String", "stringified result unwrapped")
        assert_eq(out_b["source"], "agy", "agy source stamped")
        agy_argv = json.loads(agy_log.read_text(encoding="utf-8"))["argv"]
        assert_true("--disable-slash-commands" not in agy_argv, "agy --inherit-config drops --disable-slash-commands")
        for req in ("--print", "--sandbox", "--mode", "plan", "--output-format", "json", "--json-schema"):
            assert_true(req in agy_argv, f"agy --inherit-config keeps {req}")

        # agy --no-tools fails closed without invoking agy
        agy_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask agy --no-tools 'explore'",
            extra_env=dict(cli_env, MOCK_MODE="stdout", MOCK_PAYLOAD=strict_json),
        )
        assert_fail(proc, "agy --no-tools fails closed")
        assert_true("--no-tools" in proc.stderr, f"agy --no-tools diagnostic: {proc.stderr!r}")
        assert_true(not agy_log.exists(), "agy must never be invoked with --no-tools")

        # 5. claude strict default, --no-tools (--tools ''), --inherit-config, response wrapper
        resp_env = json.dumps({
            "response": json.dumps({
                "schema_version": 1,
                "title": "Claude Response Env",
                "summary": "From response JSON string.",
                "kind": "files",
                "items": [{"id": "c1", "label": "File"}],
            })
        })
        claude_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask claude --model sonnet -q 'list files' |> :to json",
            extra_env=dict(cli_env, MOCK_MODE="stdout", MOCK_PAYLOAD=resp_env),
        )
        assert_ok(proc, "claude strict default with response envelope")
        assert_eq(json.loads(proc.stdout)["title"], "Claude Response Env", "response string unwrapped")
        assert_eq(json.loads(proc.stdout)["source"], "claude", "claude source stamped")
        c_argv = json.loads(claude_log.read_text(encoding="utf-8"))["argv"]
        assert_eq(
            c_argv,
            [
                "--bare",
                "--print",
                "--permission-mode", "plan",
                "--disallowedTools", "mcp__*,WebFetch,WebSearch",
                "--no-session-persistence",
                "--output-format", "json",
                "--json-schema", str(SCHEMA_PATH.resolve()),
                "--model", "sonnet",
            ],
            "claude exact strict argv",
        )

        # claude --no-tools adds --tools ''
        claude_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask claude --no-tools -q 'summarize only' |> :get title |> :to json",
            extra_env=dict(cli_env, MOCK_MODE="stdout", MOCK_PAYLOAD=strict_json),
        )
        assert_ok(proc, "claude --no-tools")
        assert_eq(json.loads(proc.stdout), "Strict Ask Result", "claude --no-tools yielded bundle")
        c_argv = json.loads(claude_log.read_text(encoding="utf-8"))["argv"]
        assert_true("--tools" in c_argv, f"claude --no-tools must include --tools: {c_argv}")
        assert_eq(c_argv[c_argv.index("--tools") + 1], "", "claude --tools value must be empty string")

        # claude --inherit-config drops --bare and --disallowedTools, keeps --permission-mode plan
        claude_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask claude --inherit-config -q 'check' |> :get source |> :to json",
            extra_env=dict(cli_env, MOCK_MODE="stdout", MOCK_PAYLOAD=strict_json),
        )
        assert_ok(proc, "claude --inherit-config")
        assert_eq(json.loads(proc.stdout), "claude", "claude source stamped")
        c_argv = json.loads(claude_log.read_text(encoding="utf-8"))["argv"]
        assert_true("--bare" not in c_argv, "claude --inherit-config drops --bare")
        assert_true("--disallowedTools" not in c_argv, "claude --inherit-config drops --disallowedTools")
        assert_eq(c_argv[c_argv.index("--permission-mode") + 1], "plan", "claude keeps --permission-mode plan")

        # 6. custom provider: safe quote-aware command parsing (no eval), --no-tools fail-closed, missing env
        custom_log.unlink(missing_ok=True)
        custom_cmd = f"'{mock_custom}' --tag 'two words' \"$(touch {sentinel})\""
        proc = run_ask(
            "apkg:ask custom -q -- '-leading dash prompt' |> :get source |> :to json",
            extra_env=dict(cli_env, RCRS_APKG_CUSTOM_CMD=custom_cmd, MOCK_MODE="stdout", MOCK_PAYLOAD=strict_json),
        )
        assert_ok(proc, "custom provider safe argv parsing + -- prompt")
        assert_eq(json.loads(proc.stdout), "custom", "custom source stamped")
        assert_true(not sentinel.exists(), "custom command must never eval command substitution")
        cust_rec = json.loads(custom_log.read_text(encoding="utf-8"))
        assert_eq(cust_rec["argv"], ["--tag", "two words", f"$(touch {sentinel})"], "custom parsed argv verbatim")
        assert_eq(cust_rec["stdin"], "-leading dash prompt", "leading-dash prompt passed cleanly after --")

        custom_log.unlink(missing_ok=True)
        proc = run_ask(
            "apkg:ask custom --no-tools 'hi'",
            extra_env=dict(cli_env, MOCK_MODE="stdout", MOCK_PAYLOAD=strict_json),
        )
        assert_fail(proc, "custom --no-tools fails closed")
        assert_true(not custom_log.exists(), "custom must never be invoked with --no-tools")

        proc = run_ask(
            "apkg:ask custom 'hi'",
            extra_env=dict(cli_env, RCRS_APKG_CUSTOM_CMD=""),
        )
        assert_fail(proc, "custom without RCRS_APKG_CUSTOM_CMD fails closed")

        proc = run_ask(
            "apkg:ask custom 'hi'",
            extra_env=dict(cli_env, RCRS_APKG_CUSTOM_CMD="'unclosed"),
        )
        assert_fail(proc, "custom with unclosed quote fails closed")

        proc = run_ask(
            "apkg:ask custom --model foo 'hi'",
            extra_env=dict(cli_env, MOCK_MODE="stdout", MOCK_PAYLOAD=strict_json),
        )
        assert_fail(proc, "custom rejects --model")

        # 7. Mid-pipeline Bundle -> Bundle + bare vector auto-wrap + apkg:last update
        incoming_bundle = {
            "schema_version": 1,
            "title": "Incoming Bundle",
            "summary": "Initial context.",
            "kind": "review",
            "cwd": str(ws_real),
            "items": [{"id": "in-1", "label": "UniqueIncomingToken123"}],
        }
        in_file = tmp_path / "incoming.json"
        in_file.write_text(json.dumps(incoming_bundle), encoding="utf-8")
        codex_log.unlink(missing_ok=True)
        proc = run_ask(
            f"""
apkg:load {rc_quote(str(in_file))} |> apkg:ask codex 'refine' |> :get summary |> :to json
:get title $'apkg:last' |> :to json
""",
            extra_env=dict(cli_env, MOCK_MODE="codex", MOCK_PAYLOAD=strict_json),
        )
        assert_ok(proc, "mid-pipeline apkg:load |> apkg:ask codex |> :get summary")
        lines = [json.loads(line) for line in proc.stdout.strip().splitlines()]
        assert_eq(lines[0], "Two concise findings.", "mid-pipeline yielded summary")
        assert_eq(lines[1], "Strict Ask Result", "apkg:last updated to new bundle")
        codex_stdin = json.loads(codex_log.read_text(encoding="utf-8"))["stdin"]
        assert_true("refine" in codex_stdin, "prompt included in mid-pipeline stdin")
        assert_true("UniqueIncomingToken123" in codex_stdin, "incoming bundle JSON included in stdin")
        assert_true("Incoming Bundle" in codex_stdin, "incoming bundle title included in stdin")

        # 8. --stdin includes stdin bytes in prompt context
        claude_log.unlink(missing_ok=True)
        stdin_sample = f"line one 'quoted'\n$(touch {sentinel})\n"
        # Pipe stdin directly via subprocess input for apkg:ask --stdin
        stdin_script = (
            f". {rc_quote(str(CORE_RC))}\n"
            f". {rc_quote(str(ASK_RC))}\n"
            "apkg:ask claude --stdin -q 'analyze stdin' |> :get summary |> :to json\n"
        )
        merged_stdin_env = os.environ.copy()
        merged_stdin_env.update(base_env)
        merged_stdin_env.update(cli_env)
        merged_stdin_env.update({"MOCK_MODE": "stdout", "MOCK_PAYLOAD": strict_json})
        proc = subprocess.run(
            [shell, "--clean", "-c", stdin_script],
            input=stdin_sample,
            text=True,
            capture_output=True,
            cwd=str(ws_dir),
            env=merged_stdin_env,
            timeout=20,
        )
        assert_ok(proc, "apkg:ask --stdin")
        assert_eq(json.loads(proc.stdout), "Two concise findings.", "--stdin yielded summary")
        assert_true(not sentinel.exists(), "--stdin must not execute metacharacters")
        c_stdin = json.loads(claude_log.read_text(encoding="utf-8"))["stdin"]
        assert_true("analyze stdin" in c_stdin, "--stdin kept prompt")
        assert_true("line one 'quoted'" in c_stdin, "--stdin kept literal quotes")
        assert_true(f"$(touch {sentinel})" in c_stdin, "--stdin kept literal metacharacters")

        # 9. Review Focus #3: failure cases leave prior apkg:last intact, save no .apkg.json, leak no .ask-* temp files
        prior_title = "Prior Good Bundle"
        prior_bundle = {
            "schema_version": 1,
            "title": prior_title,
            "summary": "Must survive failed ask.",
            "kind": "review",
            "cwd": str(ws_real),
            "items": [],
        }
        prior_file = tmp_path / "prior.json"
        prior_file.write_text(json.dumps(prior_bundle), encoding="utf-8")

        failure_cases = [
            ("invalid_json", "codex", {"MOCK_MODE": "codex", "MOCK_PAYLOAD": "{not json", "MOCK_EXIT": "0"}),
            ("invalid_wrapped_json", "claude", {"MOCK_MODE": "stdout", "MOCK_PAYLOAD": json.dumps({"result": "{bad"}), "MOCK_EXIT": "0"}),
            ("missing_summary", "codex", {"MOCK_MODE": "codex", "MOCK_PAYLOAD": json.dumps({"schema_version": 1, "title": "T", "kind": "review", "items": []}), "MOCK_EXIT": "0"}),
            ("missing_items", "agy", {"MOCK_MODE": "stdout", "MOCK_PAYLOAD": json.dumps({"schema_version": 1, "title": "T", "summary": "S", "kind": "review"}), "MOCK_EXIT": "0"}),
            ("null_required_title", "codex", {"MOCK_MODE": "codex", "MOCK_PAYLOAD": json.dumps({"schema_version": 1, "title": None, "summary": "S", "kind": "review", "items": []}), "MOCK_EXIT": "0"}),
            ("is_error_envelope", "claude", {"MOCK_MODE": "stdout", "MOCK_PAYLOAD": json.dumps({"is_error": True, "result": strict_json}), "MOCK_EXIT": "0"}),
            ("nonzero_exit_with_valid_json", "codex", {"MOCK_MODE": "codex", "MOCK_PAYLOAD": strict_json, "MOCK_EXIT": "2", "MOCK_STDERR": "boom\n"}),
            ("nonzero_exit_stdout_valid_json", "claude", {"MOCK_MODE": "stdout", "MOCK_PAYLOAD": strict_json, "MOCK_EXIT": "1", "MOCK_STDERR": "boom\n"}),
            ("empty_output", "agy", {"MOCK_MODE": "stdout", "MOCK_PAYLOAD": "", "MOCK_EXIT": "0"}),
            ("codex_missing_outfile", "codex", {"MOCK_MODE": "codex", "MOCK_WRITE_OUT": "0", "MOCK_EXIT": "0"}),
        ]

        for label, provider, case_env in failure_cases:
            bundles_before, _ = list_store_entries()
            proc = run_ask(
                f"""
apkg:load {rc_quote(str(prior_file))} >[1]/dev/null
apkg:ask {provider} 'should fail' >[2]/dev/null
rc=$status
if (~ $rc '') {{
    echo 'UNEXPECTED_SUCCESS'
    exit 99
}}
:get title $'apkg:last' |> :to json
""",
                extra_env=dict(cli_env, **case_env),
            )
            assert_ok(proc, f"failure guard harness for {label}")
            assert_eq(json.loads(proc.stdout), prior_title, f"{label}: apkg:last untouched")
            bundles_after, temps = list_store_entries()
            assert_eq(bundles_after, bundles_before, f"{label}: no new .apkg.json saved")
            assert_eq(temps, set(), f"{label}: no leftover .ask-* temp files")

        # 10. Malformed incoming bundle fails before invoking provider
        codex_log.unlink(missing_ok=True)
        bad_in = tmp_path / "bad-in.json"
        bad_in.write_text(json.dumps({"schema_version": 1, "title": "Bad"}), encoding="utf-8")
        proc = run_ask(
            f":read json {rc_quote(str(bad_in))} |> apkg:ask codex 'refine'",
            extra_env=dict(cli_env, MOCK_MODE="codex", MOCK_PAYLOAD=strict_json),
        )
        assert_fail(proc, "malformed incoming bundle rejected")
        assert_true(not codex_log.exists(), "provider not invoked on malformed incoming bundle")

        # 11. Invalid provider / option / missing flag value fail cleanly
        for bad_call in (
            "apkg:ask",
            "apkg:ask unknown 'hi'",
            "apkg:ask codex",
            "apkg:ask codex --bogus 'hi'",
            "apkg:ask codex --model",
            "apkg:ask codex --slug",
        ):
            proc = run_ask(bad_call, extra_env=dict(cli_env, MOCK_MODE="codex", MOCK_PAYLOAD=strict_json))
            assert_fail(proc, f"bad call rejected: {bad_call}")


def test_producers(shell: str) -> None:
    # 1. Syntax checks on producers.rc and apkg.rc
    assert_true(PRODUCERS_RC.is_file(), f"missing {PRODUCERS_RC}")
    assert_true(APKG_RC.is_file(), f"missing {APKG_RC}")
    for rc_file in (PRODUCERS_RC, APKG_RC):
        chk = subprocess.run(
            [shell, "--check", str(rc_file)],
            text=True,
            capture_output=True,
            timeout=20,
        )
        assert_ok(chk, f"rcrs --check {rc_file.name}")

    with tempfile.TemporaryDirectory(prefix="apkg-producers-test-") as tmp:
        tmp_path = Path(tmp)
        store_dir = tmp_path / "store"
        other_dir = tmp_path / "other-cwd"
        other_dir.mkdir(parents=True)
        bin_dir = tmp_path / "bin"
        bin_dir.mkdir(parents=True)

        # Mock fzf: always picks the first row's index field verbatim
        mock_fzf = bin_dir / "fzf"
        mock_fzf.write_text(
            """#!/bin/sh
out=""
while IFS= read -r line; do
    if [ -z "$out" ]; then
        out="${line%%	*}"
    fi
done
if [ -n "$out" ]; then
    printf '\\n%s\\n' "$out"
    exit 0
fi
exit 1
""",
            encoding="utf-8",
        )
        mock_fzf.chmod(0o755)

        # Mock editor: logs argv as JSON lines
        editor_log = tmp_path / "editor.json"
        mock_editor = bin_dir / "mock-editor"
        mock_editor.write_text(
            f"""#!/usr/bin/env python3
import json, sys
from pathlib import Path
Path({str(editor_log)!r}).write_text(json.dumps(sys.argv[1:]), encoding="utf-8")
""",
            encoding="utf-8",
        )
        mock_editor.chmod(0o755)

        # Mock codex CLI for `apkg ask` dispatch check
        strict_ask_payload = json.dumps(
            {
                "schema_version": 1,
                "title": "Dispatched Ask",
                "summary": "Returned via apkg ask.",
                "kind": "review",
                "cwd": None,
                "created_at": None,
                "source": "codex",
                "script": None,
                "items": [
                    {
                        "id": "1",
                        "label": "Ask item",
                        "group": None,
                        "detail": None,
                        "path": None,
                        "line": None,
                        "end_line": None,
                        "action": None,
                        "tags": None,
                    }
                ],
            }
        )
        mock_codex = bin_dir / "mock-codex"
        mock_codex.write_text(
            """#!/usr/bin/env python3
import os, sys
from pathlib import Path
args = sys.argv[1:]
for i, a in enumerate(args):
    if a in ("-o", "--output-last-message") and i + 1 < len(args):
        Path(args[i + 1]).write_text(os.environ["MOCK_PAYLOAD"], encoding="utf-8")
sys.exit(0)
""",
            encoding="utf-8",
        )
        mock_codex.chmod(0o755)

        base_env = {
            "RCRS_APKG_DIR": str(store_dir),
            "RCRS_APKG_BIN": shell,
            "RCRS_APKG_EDITOR": str(mock_editor),
            "RCRS_APKG_CODEX_BIN": str(mock_codex),
            "MOCK_PAYLOAD": strict_ask_payload,
            "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}",
        }

        # 2. Source apkg.rc from another dir via RCRS_APKG_ROOT
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
printf '%s\\n' $'apkg:root'
""",
            cwd=other_dir,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "source apkg.rc via RCRS_APKG_ROOT from other dir")
        assert_eq(
            Path(proc.stdout.strip()).resolve(),
            APKG_DIR.resolve(),
            "apkg:root canonicalized via RCRS_APKG_ROOT",
        )

        # 2b. Source apkg.rc via optional $1 argument from other dir
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))} {rc_quote(str(APKG_DIR))}
printf '%s\\n' $'apkg:root'
""",
            cwd=other_dir,
            env=base_env,
        )
        assert_ok(proc, "source apkg.rc via $1 from other dir")
        assert_eq(
            Path(proc.stdout.strip()).resolve(),
            APKG_DIR.resolve(),
            "apkg:root canonicalized via $1",
        )

        # 2c. Source apkg.rc from repo root, then cd elsewhere; apkg:root remains valid
        #     and re-sourcing preserves apkg:last
        sample_bundle = {
            "schema_version": 1,
            "title": "Persist Me",
            "summary": "Check apkg:last survives re-source.",
            "kind": "review",
            "cwd": str(other_dir),
            "items": [
                {"id": "1", "label": "Keep", "group": "keep", "path": "a.txt"},
                {"id": "2", "label": "Drop", "group": "drop", "path": "b.txt"},
            ],
        }
        sample_bundle_path = tmp_path / "persist.apkg.json"
        sample_bundle_path.write_text(json.dumps(sample_bundle), encoding="utf-8")

        proc = run_rcrs(
            shell,
            f"""
. ./examples/apkg/apkg.rc
cd {rc_quote(str(other_dir))}
apkg load {rc_quote(str(sample_bundle_path))} >[1]/dev/null
. {rc_quote(str(APKG_RC))}
lt={{:get title $'apkg:last'}}
:to json {{{{root: $'apkg:root', last_title: $lt}}}}
""",
            cwd=REPO_ROOT,
            env=base_env,
        )
        assert_ok(proc, "source from repo root, cd away, re-source preserves apkg:last")
        res = json.loads(proc.stdout)
        assert_eq(Path(res["root"]).resolve(), APKG_DIR.resolve(), "apkg:root after cd")
        assert_eq(res["last_title"], "Persist Me", "apkg:last preserved on re-source")

        # 2d. Missing root fails cleanly without `return outside function`
        proc = run_rcrs(
            shell,
            f". {rc_quote(str(APKG_RC))}\n",
            cwd=other_dir,
            env=base_env,
        )
        assert_fail(proc, "source apkg.rc without root from unrelated dir")
        assert_true(
            "RCRS_APKG_ROOT" in proc.stderr and "return outside" not in proc.stderr,
            f"expected clean RCRS_APKG_ROOT diagnostic, got: {proc.stderr!r}",
        )

        # 2e. Invalid explicit RCRS_APKG_ROOT fails loudly instead of silently falling back
        bad_root = tmp_path / "no-core-here"
        bad_root.mkdir()
        proc = run_rcrs(
            shell,
            f". {rc_quote(str(APKG_RC))}\n",
            cwd=REPO_ROOT,
            env=dict(base_env, RCRS_APKG_ROOT=str(bad_root)),
        )
        assert_fail(proc, "invalid explicit RCRS_APKG_ROOT rejected")
        assert_true(
            "RCRS_APKG_ROOT" in proc.stderr and "return outside" not in proc.stderr,
            f"expected invalid RCRS_APKG_ROOT diagnostic, got: {proc.stderr!r}",
        )

        # 2f. Missing module, init failure, and syntax error fail loudly without defining apkg
        for case_name, mutate, expect_needle in (
            ("missing_producers", lambda d: (d / "producers.rc").unlink(), "producers.rc"),
            (
                "init_fail_browse",
                lambda d: (d / "browse.rc").write_text("fn _fail_init { return 1 }\n_fail_init\n", encoding="utf-8"),
                "browse.rc",
            ),
            (
                "syntax_fail_browse",
                lambda d: (d / "browse.rc").write_text("if (true) { echo broken\n", encoding="utf-8"),
                "",
            ),
        ):
            copy_dir = tmp_path / f"broken-kit-{case_name}"
            shutil.copytree(APKG_DIR, copy_dir)
            mutate(copy_dir)
            proc = run_rcrs(
                shell,
                f"""
if (. {rc_quote(str(copy_dir / 'apkg.rc'))}) {{
    echo 'UNEXPECTED_SOURCE_OK'
    exit 98
}}
if (whatis apkg >/dev/null >[2]/dev/null) {{
    echo 'APKG_DEFINED'
    exit 97
}}
exit 1
""",
                cwd=other_dir,
                env=dict(base_env, RCRS_APKG_ROOT=str(copy_dir)),
            )
            assert_fail(proc, f"broken kit {case_name} must exit nonzero")
            assert_true(
                "UNEXPECTED_SOURCE_OK" not in proc.stdout,
                f"broken kit {case_name} unexpectedly succeeded: {proc.stdout!r}",
            )
            assert_true(
                "APKG_DEFINED" not in proc.stdout,
                f"broken kit {case_name} must not define fn apkg: {proc.stdout!r}",
            )
            if expect_needle:
                assert_true(
                    expect_needle in proc.stderr,
                    f"broken kit {case_name} missing {expect_needle!r} in stderr: {proc.stderr!r}",
                )

        # 3. `apkg` dispatch across load, filter, map, browse, jump, handback, ask
        #    and rejection of unknown/private subcommands
        (other_dir / "a.txt").write_text("hello\n", encoding="utf-8")
        editor_log.unlink(missing_ok=True)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
out={{apkg load {rc_quote(str(sample_bundle_path))} |> apkg filter lam{{ :get group '' $1 |> :eq? 'keep' }} |> apkg map lam{{ :assoc seen 'yes' $1 }} |> apkg browse}}
hb=``''{{$out |> apkg handback --note 'looks good' --inline}}
$out |> apkg jump
asked={{apkg ask codex -q 'check'}}
:to json {{{{out: $out, hb: $hb, asked: $asked}}}}
""",
            cwd=other_dir,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "apkg dispatch load/filter/map/browse/jump/handback/ask")
        disp = json.loads(proc.stdout)
        assert_eq(len(disp["out"]["items"]), 1, "filtered+browsed item count")
        assert_eq(disp["out"]["items"][0]["label"], "Keep", "kept item label")
        assert_eq(disp["out"]["items"][0]["seen"], "yes", "map added seen field")
        assert_true("looks good" in disp["hb"], "handback emitted note")
        assert_eq(disp["asked"]["title"], "Dispatched Ask", "apkg ask dispatched")
        ed_argv = json.loads(editor_log.read_text(encoding="utf-8"))
        assert_true(
            any(Path(arg).name == "a.txt" for arg in ed_argv),
            f"mock editor did not receive a.txt: {ed_argv!r}",
        )

        for bad_sub in ("apkg", "apkg bogus", "apkg _init_root"):
            proc = run_rcrs(
                shell,
                f"""
. {rc_quote(str(APKG_RC))}
{bad_sub}
""",
                cwd=other_dir,
                env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
            )
            assert_fail(proc, f"invalid apkg dispatch rejected: {bad_sub}")

        # 4. apkg-dir with adversarial filename, nested files, and .git skip
        scan_dir = tmp_path / "scan-root"
        (scan_dir / ".git" / "objects").mkdir(parents=True)
        (scan_dir / ".git" / "config").write_text("secret\n", encoding="utf-8")
        (scan_dir / "sub" / ".git").mkdir(parents=True)
        (scan_dir / "sub" / ".git" / "HEAD").write_text("ref: refs/heads/main\n", encoding="utf-8")
        (scan_dir / "sub" / "deep").mkdir(parents=True)
        weird_name = "-weird's file.txt"
        (scan_dir / weird_name).write_text("abcde", encoding="utf-8")
        (scan_dir / "Makefile").write_text("all:\n", encoding="utf-8")
        (scan_dir / "sub" / "nested.rc").write_text("echo hi\n", encoding="utf-8")
        (scan_dir / "sub" / "deep" / "too-deep.txt").write_text("skip at depth 2\n", encoding="utf-8")

        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-dir {rc_quote(str(scan_dir))} |> apkg:ensure-bundle |> :to json
""",
            cwd=other_dir,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "apkg-dir default depth 2")
        dir_bundle = json.loads(proc.stdout)
        assert_eq(dir_bundle["schema_version"], 1, "apkg-dir schema_version")
        assert_eq(dir_bundle["kind"], "files", "apkg-dir kind")
        assert_eq(Path(dir_bundle["cwd"]).resolve(), scan_dir.resolve(), "apkg-dir cwd")
        by_path = {it["path"]: it for it in dir_bundle["items"]}
        assert_true(weird_name in by_path, f"missing {weird_name!r} in {list(by_path)}")
        assert_eq(by_path[weird_name]["group"], "txt", "extension group for weird file")
        assert_true("5" in by_path[weird_name]["detail"], f"expected byte size in detail: {by_path[weird_name]}")
        assert_eq(by_path["Makefile"]["group"], "file", "no-extension root file group")
        assert_eq(by_path["sub"]["group"], "dir", "directory group")
        assert_eq(by_path["sub/nested.rc"]["group"], "sub", "nested file parent dir group")
        assert_true("sub/deep/too-deep.txt" not in by_path, "default depth 2 skips depth 3")
        assert_true(
            all(".git" not in p.split("/") for p in by_path),
            f".git must be skipped: {list(by_path)}",
        )

        # --depth 1 limits to top-level entries only
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-dir --depth 1 {rc_quote(str(scan_dir))} |> apkg:ensure-bundle |> :to json
""",
            cwd=other_dir,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "apkg-dir --depth 1")
        d1_paths = {it["path"] for it in json.loads(proc.stdout)["items"]}
        assert_true("sub/nested.rc" not in d1_paths, "--depth 1 skips nested file")
        assert_true(weird_name in d1_paths, "--depth 1 keeps top-level weird file")

        # Invalid --depth and missing dir fail cleanly
        for bad_dir_cmd in (
            f"apkg-dir --depth abc {rc_quote(str(scan_dir))}",
            f"apkg-dir --depth -1 {rc_quote(str(scan_dir))}",
            f"apkg-dir --depth",
            f"apkg-dir {rc_quote(str(tmp_path / 'does-not-exist'))}",
        ):
            proc = run_rcrs(
                shell,
                f"""
. {rc_quote(str(APKG_RC))}
{bad_dir_cmd}
""",
                cwd=other_dir,
                env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
            )
            assert_fail(proc, f"apkg-dir rejects: {bad_dir_cmd}")

        # 5. apkg-git status (including spaces, apostrophes, leading dash, rename pair) & log
        git_repo = tmp_path / "git-repo"
        git_repo.mkdir()
        (git_repo / "sub").mkdir()
        git_env = dict(
            os.environ,
            GIT_AUTHOR_NAME="Test Author",
            GIT_AUTHOR_EMAIL="test@example.com",
            GIT_COMMITTER_NAME="Test Author",
            GIT_COMMITTER_EMAIL="test@example.com",
        )
        assert_ok(subprocess.run(["git", "init", "-q"], cwd=git_repo, text=True, capture_output=True, env=git_env), "git init")
        tracked_space = "tracked file.txt"
        old_name = "old name.txt"
        new_name = "new's name.txt"
        (git_repo / tracked_space).write_text("v1\n", encoding="utf-8")
        (git_repo / old_name).write_text("moved\n", encoding="utf-8")
        assert_ok(subprocess.run(["git", "add", "--", tracked_space, old_name], cwd=git_repo, text=True, capture_output=True, env=git_env), "git add")
        assert_ok(subprocess.run(["git", "commit", "-q", "-m", "initial commit"], cwd=git_repo, text=True, capture_output=True, env=git_env), "git commit 1")
        (git_repo / "second.txt").write_text("2\n", encoding="utf-8")
        assert_ok(subprocess.run(["git", "add", "--", "second.txt"], cwd=git_repo, text=True, capture_output=True, env=git_env), "git add 2")
        assert_ok(subprocess.run(["git", "commit", "-q", "-m", "second's commit"], cwd=git_repo, text=True, capture_output=True, env=git_env), "git commit 2")

        # Create modified, renamed, and adversarial untracked files
        (git_repo / tracked_space).write_text("v2\n", encoding="utf-8")
        assert_ok(subprocess.run(["git", "mv", "--", old_name, new_name], cwd=git_repo, text=True, capture_output=True, env=git_env), "git mv")
        (git_repo / weird_name).write_text("untracked\n", encoding="utf-8")

        # Run apkg-git status from subdirectory: cwd must be repo root and paths intact
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-git status |> apkg:ensure-bundle |> :to json
""",
            cwd=git_repo / "sub",
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "apkg-git status")
        gs_bundle = json.loads(proc.stdout)
        assert_eq(gs_bundle["schema_version"], 1, "apkg-git status schema_version")
        assert_eq(gs_bundle["kind"], "explore", "apkg-git status kind")
        assert_eq(Path(gs_bundle["cwd"]).resolve(), git_repo.resolve(), "apkg-git status cwd is toplevel")
        gs_by_path = {it["path"]: it for it in gs_bundle["items"]}
        assert_true(tracked_space in gs_by_path, f"missing tracked space file: {list(gs_by_path)}")
        assert_true(weird_name in gs_by_path, f"missing weird untracked file: {list(gs_by_path)}")
        assert_true(new_name in gs_by_path, f"missing renamed dest file: {list(gs_by_path)}")
        assert_true(old_name not in gs_by_path, f"rename origin leaked as separate item: {list(gs_by_path)}")
        assert_eq(gs_by_path[weird_name]["group"], "untracked", "untracked group")
        assert_eq(gs_by_path[new_name]["group"], "renamed", "renamed group")
        assert_true(old_name in gs_by_path[new_name]["detail"], f"rename detail missing origin: {gs_by_path[new_name]}")

        # apkg-git log and -n 1 override
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
full={{apkg-git log |> apkg:ensure-bundle}}
one={{apkg-git log -n 1 |> apkg:ensure-bundle}}
:to json {{{{full: $full, one: $one}}}}
""",
            cwd=git_repo,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "apkg-git log")
        gl = json.loads(proc.stdout)
        assert_eq(gl["full"]["kind"], "explore", "apkg-git log kind")
        assert_eq(len(gl["full"]["items"]), 2, "apkg-git log count")
        assert_true("second's commit" in gl["full"]["items"][0]["label"], "log kept apostrophe in subject")
        assert_eq(len(gl["one"]["items"]), 1, "apkg-git log -n 1 override")

        # Invalid subcommand and non-git dir fail cleanly
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-git bogus
""",
            cwd=git_repo,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_fail(proc, "apkg-git bogus rejected")
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-git status
""",
            cwd=other_dir,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_fail(proc, "apkg-git status outside repo fails")

        # 6. apkg-symbols on file with functions and syntax diagnostic (including leading-dash filename)
        sym_file = tmp_path / "-sample's.rc"
        sym_file.write_text(
            "fn alpha {\n    echo one\n}\n\nfn beta {\n    echo two\n}\n\nif (true) { echo broken\n",
            encoding="utf-8",
        )
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-symbols {rc_quote(str(sym_file))} |> apkg:ensure-bundle |> :to json
""",
            cwd=other_dir,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "apkg-symbols with functions and diagnostic")
        sym_bundle = json.loads(proc.stdout)
        assert_eq(sym_bundle["schema_version"], 1, "apkg-symbols schema_version")
        assert_eq(sym_bundle["kind"], "explore", "apkg-symbols kind")
        sym_items = [it for it in sym_bundle["items"] if it["group"] == "function"]
        diag_items = [it for it in sym_bundle["items"] if it["group"] == "diagnostic"]
        assert_true(len(sym_items) >= 2, f"expected >=2 functions, got {sym_bundle['items']}")
        assert_true(len(diag_items) >= 1, f"expected >=1 diagnostic, got {sym_bundle['items']}")
        alpha = next(it for it in sym_items if it["label"].startswith("alpha "))
        beta = next(it for it in sym_items if it["label"].startswith("beta "))
        assert_eq(alpha["path"], str(sym_file), "alpha path preserved")
        assert_eq(alpha["line"], 1, "alpha line 1")
        assert_eq(beta["line"], 5, "beta line 5")
        assert_true(
            isinstance(diag_items[0]["line"], int) and diag_items[0]["line"] >= 9,
            f"expected diagnostic line >= 9, got {diag_items[0]}",
        )

        # Missing file rejected by apkg-symbols
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-symbols {rc_quote(str(tmp_path / 'missing.rc'))}
""",
            cwd=other_dir,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_fail(proc, "apkg-symbols rejects missing file")

        # 7. End-to-end composed pipeline: apkg-git status |> apkg filter ... |> apkg browse |> apkg jump
        editor_log.unlink(missing_ok=True)
        proc = run_rcrs(
            shell,
            f"""
. {rc_quote(str(APKG_RC))}
apkg-git status |> apkg filter lam{{ :get group '' $1 |> :eq? 'untracked' }} |> apkg browse |> apkg jump
""",
            cwd=git_repo,
            env=dict(base_env, RCRS_APKG_ROOT=str(APKG_DIR)),
        )
        assert_ok(proc, "end-to-end apkg-git status |> apkg filter |> apkg browse |> apkg jump")
        ed_argv = json.loads(editor_log.read_text(encoding="utf-8"))
        expected_weird = str((git_repo / weird_name).resolve())
        assert_true(
            any(Path(arg).resolve() == Path(expected_weird) for arg in ed_argv if arg != "--"),
            f"editor did not receive exact weird file path {expected_weird!r}: {ed_argv!r}",
        )

        # 8. README documents desugared :update items equivalents
        assert_true(README_MD.is_file(), f"missing {README_MD}")
        readme_text = README_MD.read_text(encoding="utf-8")
        assert_true(":update items" in readme_text, "README.md must show :update items equivalents")
        for kw in (":filter", ":map", ":sort-by", "RCRS_APKG_ROOT", "RCRS_APKG_DIR"):
            assert_true(kw in readme_text, f"README.md missing {kw!r}")


def _parse_frontmatter(text: str, path: Path) -> dict[str, str]:
    assert_true(text.startswith("---\n"), f"{path} must start with YAML frontmatter '---'")
    end = text.find("\n---\n", 4)
    assert_true(end != -1, f"{path} missing closing YAML frontmatter '---'")
    raw = text[4:end]
    meta: dict[str, str] = {}
    for line in raw.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if ":" not in line:
            raise AssertionError(f"{path} invalid frontmatter line: {line!r}")
        key, val = line.split(":", 1)
        meta[key.strip()] = val.strip().strip("'\"")
    return meta


def test_skill(shell: str) -> None:
    # 1. SKILL.md frontmatter and required sections
    assert_true(SKILL_MD.is_file(), f"missing {SKILL_MD}")
    skill_text = SKILL_MD.read_text(encoding="utf-8")
    meta = _parse_frontmatter(skill_text, SKILL_MD)
    assert_eq(meta.get("name"), "apkg", "SKILL.md frontmatter name")
    assert_true(bool(meta.get("description")), "SKILL.md frontmatter description must be non-empty")

    skill_lower = skill_text.lower()
    for needle in (
        "prose",
        ".apkg.json",
        "$rcrs_apkg_dir",
        "/tmp/rcrs-apkg-",
        "0700",
        "rcrs --check",
        "apkg open",
        "handback",
        "selected_items",
        "note",
        "passive",
        "action",
        "preview-actions",
        "references/bundle-contract.md",
    ):
        assert_true(needle in skill_lower, f"SKILL.md missing {needle!r}")

    # 2. references/bundle-contract.md schema, handback, desugared :update items, and embedded JSON validation
    assert_true(BUNDLE_CONTRACT_MD.is_file(), f"missing {BUNDLE_CONTRACT_MD}")
    contract_text = BUNDLE_CONTRACT_MD.read_text(encoding="utf-8")
    for needle in (
        ":update items",
        ":filter",
        ":map",
        ":sort-by",
        "apkg filter",
        "apkg map",
        "apkg sort-by",
        "$RCRS_APKG_DIR",
        "/tmp/rcrs-apkg-",
        "0700",
        "source_bundle",
        "selected_items",
        "4096",
        "bundle.schema.json",
        "bundle.strict.schema.json",
    ):
        assert_true(needle in contract_text, f"bundle-contract.md missing {needle!r}")

    json_blocks = re.findall(r"```json\s*\n(.*?)\n```", contract_text, flags=re.DOTALL)
    assert_true(len(json_blocks) >= 1, "bundle-contract.md must contain at least one fenced json block")

    bundle_examples: list[dict[str, object]] = []
    handback_examples: list[dict[str, object]] = []
    for idx, block in enumerate(json_blocks, start=1):
        parsed = json.loads(block)
        assert_true(isinstance(parsed, dict), f"bundle-contract.md json block {idx} must be an object")
        if "items" in parsed:
            bundle_examples.append(parsed)
        elif "selected_items" in parsed:
            handback_examples.append(parsed)

    assert_true(len(bundle_examples) >= 1, "bundle-contract.md must include an example v1 bundle JSON block")
    assert_true(len(handback_examples) >= 1, "bundle-contract.md must include an example v1 handback JSON block")

    for idx, hb in enumerate(handback_examples, start=1):
        assert_eq(hb.get("schema_version"), 1, f"handback example {idx} schema_version")
        assert_true(isinstance(hb.get("note"), str), f"handback example {idx} note must be string")
        src = hb.get("source_bundle")
        assert_true(isinstance(src, dict), f"handback example {idx} source_bundle must be object")
        assert_true(
            {"title", "kind", "cwd", "source"}.issubset(set(src.keys())),
            f"handback example {idx} source_bundle missing keys",
        )
        assert_true(
            isinstance(hb.get("selected_items"), list),
            f"handback example {idx} selected_items must be array",
        )

    with tempfile.TemporaryDirectory(prefix="apkg-skill-test-") as tmp:
        tmp_path = Path(tmp)
        env = {
            "RCRS_APKG_DIR": str(tmp_path / "store"),
            "RCRS_APKG_BIN": shell,
            "RCRS_APKG_ROOT": str(APKG_DIR),
        }
        for idx, bundle in enumerate(bundle_examples, start=1):
            bpath = tmp_path / f"example-{idx}.apkg.json"
            bpath.write_text(json.dumps(bundle), encoding="utf-8")
            proc = run_rcrs(
                shell,
                f"""
. {rc_quote(str(CORE_RC))}
:read json {rc_quote(str(bpath))} |> apkg:ensure-bundle |> :to json
""",
                cwd=tmp_path,
                env=env,
            )
            assert_ok(proc, f"bundle-contract.md example {idx} through apkg:ensure-bundle")
            assert_eq(
                json.loads(proc.stdout),
                bundle,
                f"bundle-contract.md example {idx} round-trip",
            )

    # 3. Plugin manifests valid JSON and reference apkg
    for manifest_path in (PLUGIN_JSON, CLAUDE_PLUGIN_JSON):
        assert_true(manifest_path.is_file(), f"missing {manifest_path}")
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        assert_true(isinstance(manifest, dict), f"{manifest_path} must be a JSON object")
        assert_eq(manifest.get("name"), "rcrs", f"{manifest_path} name")
        combined = (
            str(manifest.get("description", ""))
            + " "
            + " ".join(str(k) for k in manifest.get("keywords", []))
        ).lower()
        assert_true("apkg" in combined, f"{manifest_path} should mention apkg")

    claude_manifest = json.loads(CLAUDE_PLUGIN_JSON.read_text(encoding="utf-8"))
    assert_true(
        "rcrs" in claude_manifest.get("lspServers", {}),
        ".claude-plugin/plugin.json must keep lspServers.rcrs",
    )

    # 4. Plugin README documents apkg and all 3 agent harnesses
    assert_true(PLUGIN_README_MD.is_file(), f"missing {PLUGIN_README_MD}")
    plugin_readme = PLUGIN_README_MD.read_text(encoding="utf-8")
    for needle in (
        "writing-rcrs",
        "skills/apkg/SKILL.md",
        "skills/apkg/references/bundle-contract.md",
        "codex plugin add rcrs@rcrs-local",
        "claude plugin install rcrs@rcrs-local",
        "agy plugin install ./plugins/rcrs",
        ".agents/plugins.json",
    ):
        assert_true(needle in plugin_readme, f"plugins/rcrs/README.md missing {needle!r}")

    # 5. Trial protocol README has all 3 scenarios, dual-column log, and initial implementation notes
    assert_true(TRIAL_README_MD.is_file(), f"missing {TRIAL_README_MD}")
    trial_text = TRIAL_README_MD.read_text(encoding="utf-8")
    trial_lower = trial_text.lower()
    for needle in (
        "companion design review",
        "outer control room",
        "file management",
        "collaboration signal",
        "language",
        "friction",
        "agy --print",
        "claude --help",
        "codex",
        "--inherit-config",
        "lam{",
        "`env`",
        "fzf --expect",
        ":to-boolean",
    ):
        assert_true(needle in trial_lower, f"experiments/apkg-trial/README.md missing {needle!r}")


TESTS = {
    "core": test_core,
    "preview": test_preview,
    "browse": test_browse,
    "endpoints": test_endpoints,
    "ask": test_ask,
    "producers": test_producers,
    "skill": test_skill,
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--shell",
        default=shutil.which("rcrs"),
        help="Path to rcrs executable (defaults to rcrs on PATH)",
    )
    parser.add_argument(
        "--only",
        choices=(*ALL_TARGETS, "all"),
        default="all",
        help="Run only one test suite",
    )
    args = parser.parse_args()

    if not args.shell:
        print("error: rcrs not found on PATH; pass --shell", file=sys.stderr)
        return 2

    targets = ALL_TARGETS if args.only == "all" else (args.only,)
    failed = False
    for target in targets:
        fn = TESTS.get(target)
        if fn is None:
            print(f"SKIP {target} (not implemented yet)")
            continue
        try:
            fn(args.shell)
        except Exception as exc:
            print(f"FAIL {target}: {exc}", file=sys.stderr)
            failed = True
        else:
            print(f"PASS {target}")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
