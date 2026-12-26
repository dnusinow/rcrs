#!/usr/bin/env python3
"""Offline verification harness for the pure-rcrs apkg collaboration kit."""

from __future__ import annotations

import argparse
import json
import os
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
SCHEMA_PATH = APKG_DIR / "bundle.schema.json"
STRICT_SCHEMA_PATH = APKG_DIR / "bundle.strict.schema.json"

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


TESTS = {
    "core": test_core,
    "preview": test_preview,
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
