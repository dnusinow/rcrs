#!/usr/bin/env python3
"""Offline verification harness for Phase 1 `namespace ai` (`examples/ai/`)."""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
AI_ROOT = REPO_ROOT / "examples" / "ai"


def make_exe(path: pathlib.Path, content: str) -> pathlib.Path:
    path.write_text(content, encoding="utf-8")
    path.chmod(0o755)
    return path


def run_rcrs(
    shell_bin: pathlib.Path,
    script: str,
    *,
    cwd: pathlib.Path,
    env: dict[str, str],
    stdin_text: str | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(shell_bin), "--clean", "-c", script],
        cwd=str(cwd),
        env=env,
        input=stdin_text,
        capture_output=True,
        text=True,
    )


def base_env(
    shell_bin: pathlib.Path,
    tmp: pathlib.Path,
    extra_path: list[pathlib.Path] | None = None,
) -> dict[str, str]:
    path_parts = [str(p) for p in (extra_path or [])] + [
        "/usr/bin",
        "/bin",
    ]
    return {
        "PATH": ":".join(path_parts),
        "HOME": str(tmp / "home"),
        "XDG_CONFIG_HOME": str(tmp / "xdg"),
        "RCRS_AI_ROOT": str(AI_ROOT),
        "RCRS_AI_DIR": str(tmp / "store"),
        "RCRS_AI_BIN": str(shell_bin),
        "LC_ALL": "C",
    }


def suite_core(shell_bin: pathlib.Path) -> None:
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        env = base_env(shell_bin, tmp)

        # 1. Store validation, save/list/load, filter/map/sort-by, merge, auto-wrap, preview-actions, inspect-script
        script_file = work / "helper.rc"
        script_file.write_text("fn greet { echo hello }\n", encoding="utf-8")
        res = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            ten={:to-integer 10}
            here=`{pwd -P}
            b={{
                schema_version: $one,
                title: 'Audit Findings',
                summary: 'Two findings to inspect.',
                kind: 'review',
                cwd: $here,
                source: 'codex',
                script: 'helper.rc',
                session: {{provider: 'codex', id: 'sess-123'}},
                provenance: {{source_revision: $one, shown: $one, total: $ten}},
                items: {{
                    {{id: '1', label: 'High item', group: 'high', path: 'helper.rc', line: $one, action: {{op: 'move', from: 'a', to: 'b'}}}},
                    {{id: '2', label: 'Low item', group: 'low', value: {{status: 'error', count: $one}}}}
                }}
            }}
            _saved_b={ai:save 'audit-1' $b |> ai:summary}
            loaded={ai:load 'audit-1'}
            listed={ai:list}
            f1={ai:filter lam{ :get group '' $1 |> ':eq?' 'high' } $loaded}
            f2={:update items lam{ :filter lam{ :get group '' $1 |> ':eq?' 'high' } $1 } $loaded}
            m={ai:merge $loaded $loaded}
            wrapped={ai:ensure-bundle {{{{path: 'foo.rc'}}}}}
            ifs='' { acts=`{ai:preview-actions $loaded} }
            ifs='' { insp=`{ai:inspect-script $loaded} }
            loaded_items={:get items $loaded}
            loaded_count={:count $loaded_items}
            list_count={:count $listed}
            filter_eq={':eq?' $f1 $f2}
            m_items={:get items $m}
            merged_count={:count $m_items}
            merged_ids={:map lam{ :get id $1 } $m_items}
            wrapped_kind={:get kind $wrapped}
            out={{
                loaded_count: $loaded_count,
                list_count: $list_count,
                filter_eq: $filter_eq,
                merged_count: $merged_count,
                merged_ids: $merged_ids,
                wrapped_kind: $wrapped_kind,
                acts: $acts,
                insp: $insp
            }}
            :to json $out
            """,
            cwd=work,
            env=env,
        )
        assert res.returncode == 0, f"core failed: {res.stderr}"
        data = json.loads(res.stdout)
        assert data["loaded_count"] == 2
        assert data["list_count"] == 1
        assert data["filter_eq"] is True
        assert data["merged_count"] == 4
        assert len(set(data["merged_ids"])) == 4
        assert data["wrapped_kind"] == "explore"
        assert "move a -> b" in data["acts"]
        assert "rcrs --check: ok" in data["insp"]

        # 2. Symlink store refusal
        sym = tmp / "symstore"
        sym.symlink_to(tmp / "store")
        bad_env = dict(env, RCRS_AI_DIR=str(sym))
        res_sym = run_rcrs(
            shell_bin,
            ". $RCRS_AI_ROOT^'/ai.rc' && ai:store-dir",
            cwd=work,
            env=bad_env,
        )
        assert res_sym.returncode != 0 and "symlink" in res_sym.stderr

        # 3. Safe ai:preview-draft (zero evaluation of sentinel redirect or substitution, control chars escaped)
        sentinel = work / "MUST_NOT_EXIST"
        draft_file = work / "proposed.rc"
        draft_file.write_text(
            f":read json jobs.json |> :filter lam{{ :get status $1 |> ':eq?' failed }} |> :to json > {sentinel}\n"
            f"echo 'a |> b' `{{touch {sentinel}}}\n",
            encoding="utf-8",
        )
        res_pd = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            one={{:to-integer 1}}
            ifs='' {{ draft=`{{cat {draft_file}}} }}
            turn={{{{
                schema_version: $one,
                comment: 'Drafted pipeline',
                draft_edit: {{{{
                    base_revision: $one,
                    source: $draft,
                    summary: 'Safe preview'
                }}}}
            }}}}
            ai:preview-draft --base ':read json jobs.json' $turn
            """,
            cwd=work,
            env=env,
        )
        assert res_pd.returncode == 0, f"preview-draft failed: {res_pd.stderr}"
        assert not sentinel.exists(), "preview-draft MUST NOT evaluate substitutions or redirects!"
        assert "Proposed command (read-only preview; not executed)" in res_pd.stdout
        assert "Diff:" in res_pd.stdout

        # 4. Control character escaping & invalid syntax fallback in preview-draft
        res_ctrl = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            esc=`{printf '\033[31mhi'}
            ai:preview-draft 'echo '^$esc^' ('
            """,
            cwd=work,
            env=env,
        )
        assert res_ctrl.returncode == 0, f"preview-draft invalid syntax fallback failed: {res_ctrl.stderr}"
        assert "\\e[31mhi" in res_ctrl.stdout, f"control char not escaped: {res_ctrl.stdout}"


def suite_config(shell_bin: pathlib.Path) -> None:
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        make_exe(mock_bin / "agy", "#!/bin/sh\necho '{}'\n")
        env = base_env(shell_bin, tmp, extra_path=[mock_bin])

        # Profiles, precedence, live switching, --reset, --save, auto-detect, import ai
        res = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            auto_cfg={ai:config}
            ai:define fast {{provider: agy, model: flash, transport: headless, policy: no-tools}}
            ai:define review {{provider: codex, model: 'gpt-5', transport: acp, policy: read-only}}
            ai:use review
            c1={ai:config}
            ai:use fast
            ai:model alt-model
            c2={ai:config}
            ifs=$nl { s2=`{ai:status --short} }
            ai:use --reset
            c3={ai:config}
            ai:use fast --save
            import ai status
            ifs=$nl { s4=`{status --short} }
            auto_prov={:get provider $auto_cfg}
            auto_src={:get {{provenance, provider}} $auto_cfg}
            c1_prof={:get profile $c1}
            c1_prov={:get provider $c1}
            c2_prof={:get profile $c2}
            c2_model={:get model $c2}
            c2_model_src={:get {{provenance, model}} $c2}
            c3_prof={:get profile $c3}
            c3_prov={:get provider $c3}
            :to json {{
                auto_prov: $auto_prov,
                auto_src: $auto_src,
                c1_prof: $c1_prof,
                c1_prov: $c1_prov,
                c2_prof: $c2_prof,
                c2_model: $c2_model,
                c2_model_src: $c2_model_src,
                s2: $s2,
                c3_prof: $c3_prof,
                c3_prov: $c3_prov,
                s4: $s4
            }}
            """,
            cwd=tmp,
            env=env,
        )
        assert res.returncode == 0, f"config suite failed: {res.stderr}"
        data = json.loads(res.stdout)
        assert data["auto_prov"] == "agy", data
        assert data["auto_src"] == "auto-detected", data
        assert data["c1_prof"] == "review", data
        assert data["c1_prov"] == "codex", data
        assert data["c2_prof"] == "fast", data
        assert data["c2_model"] == "alt-model", data
        assert data["c2_model_src"] == "session", data
        assert data["s2"] == "fast (agy:alt-model)", data
        assert data["c3_prof"] == "review", data
        assert data["c3_prov"] == "codex", data
        assert data["s4"] == "fast (agy:flash)", data

        # Fresh shell picks up --save state
        res_fresh = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define fast {{provider: agy, model: flash}}
            ai:config |> :to json
            """,
            cwd=tmp,
            env=env,
        )
        assert res_fresh.returncode == 0, res_fresh.stderr
        fresh = json.loads(res_fresh.stdout)
        assert fresh["profile"] == "fast"
        assert fresh["provenance"]["profile"] == "saved"

        # Interactive ai:use with built-in picker fallback
        pick_in = tmp / "pick_in.txt"
        pick_in.write_text("1\n", encoding="utf-8")
        env_pick = dict(env, RCRS_AI_PICKER="builtin", RCRS_AI_PICKER_INPUT=str(pick_in))
        res_use = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define fast {{provider: agy, model: flash}}
            ai:use
            ai:config |> :to json
            """,
            cwd=tmp,
            env=env_pick,
        )
        assert res_use.returncode == 0, res_use.stderr
        assert json.loads(res_use.stdout)["provider"] == "agy"


def suite_browse_and_preview(shell_bin: pathlib.Path) -> None:
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        work = tmp / "work"
        work.mkdir()
        weird = work / "-odd's file *.txt"
        weird.write_text("line 1\nline 2\nline 3\n", encoding="utf-8")

        # Mock fzf that selects item 2 (preserving empty first line for Enter)
        make_exe(
            mock_bin / "fzf",
            "#!/bin/sh\nprintf '\\n2\\n'\n",
        )
        env = base_env(shell_bin, tmp, extra_path=[mock_bin])

        res = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            two={:to-integer 2}
            here=`{pwd -P}
            b={{
                schema_version: $one,
                title: 'Files',
                summary: 'Test browse',
                kind: 'files',
                cwd: $here,
                items: {{
                    {{id: 'a', label: 'first', path: 'first.txt'}},
                    {{id: 'b', label: 'weird', path: '-odd''s file *.txt', line: $two, extra: {{nested: 'ok'}}}}
                }}
            }}
            out={ai:browse $b}
            :to json $out
            """,
            cwd=work,
            env=env,
        )
        assert res.returncode == 0, f"browse with mock fzf failed: {res.stderr}"
        out = json.loads(res.stdout)
        assert len(out["items"]) == 1
        assert out["items"][0]["path"] == "-odd's file *.txt"
        assert out["items"][0]["extra"]["nested"] == "ok"

        # Built-in fallback when RCRS_AI_PICKER=builtin
        pick_in = tmp / "builtin_pick.txt"
        pick_in.write_text("1, 2\n", encoding="utf-8")
        env_bi = dict(env, RCRS_AI_PICKER="builtin", RCRS_AI_PICKER_INPUT=str(pick_in))
        res_bi = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            b={{
                schema_version: $one,
                title: 'Files',
                summary: 'Test builtin',
                kind: 'files',
                items: {{
                    {{id: 'a', label: 'first', group: 'g1'}},
                    {{id: 'b', label: 'second', group: 'g2'}}
                }}
            }}
            ai:browse $b |> :to json
            """,
            cwd=work,
            env=env_bi,
        )
        assert res_bi.returncode == 0, f"builtin browse fallback failed: {res_bi.stderr}"
        assert len(json.loads(res_bi.stdout)["items"]) == 2

        # Automatic built-in fallback when fzf is absent from PATH and RCRS_AI_PICKER is unset
        env_no_fzf = base_env(shell_bin, tmp)
        env_no_fzf["RCRS_AI_PICKER_INPUT"] = str(pick_in)
        res_auto_bi = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            b={{
                schema_version: $one,
                title: 'Files',
                summary: 'Auto fallback test',
                kind: 'files',
                items: {{
                    {{id: 'a', label: 'first', group: 'g1'}},
                    {{id: 'b', label: 'second', group: 'g2'}}
                }}
            }}
            ai:browse $b |> :to json
            """,
            cwd=work,
            env=env_no_fzf,
        )
        assert res_auto_bi.returncode == 0, f"auto builtin fallback failed: {res_auto_bi.stderr}"
        assert len(json.loads(res_auto_bi.stdout)["items"]) == 2

        # preview.rc renders decision, value, and excerpt safely
        snap = tmp / "snap.json"
        snap.write_text(
            json.dumps(
                {
                    "cwd": str(work),
                    "items": [
                        {
                            "id": "d1",
                            "label": "Drop fallback",
                            "path": "-odd's file *.txt",
                            "line": 2,
                            "value": {"status": "error"},
                            "decision": {
                                "prompt": "Drop legacy v1?",
                                "consequence_yes": "Removes v1",
                                "risk": "high",
                            },
                        }
                    ],
                }
            ),
            encoding="utf-8",
        )
        res_prev = subprocess.run(
            [str(shell_bin), "--clean", str(AI_ROOT / "preview.rc"), str(snap), "1"],
            cwd=str(work),
            env=env,
            capture_output=True,
            text=True,
        )
        assert res_prev.returncode == 0, res_prev.stderr
        assert "decision: Drop legacy v1?" in res_prev.stdout
        assert "yes:  Removes v1" in res_prev.stdout
        assert 'value: {"status":"error"}' in res_prev.stdout
        assert ">    2 | line 2" in res_prev.stdout


def suite_decide_and_inbox(shell_bin: pathlib.Path) -> None:
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        work = tmp / "work"
        work.mkdir()
        target_file = work / "config.rs"
        target_file.write_text("fn main() {}\n", encoding="utf-8")

        ed_log = tmp / "editor.log"
        make_exe(
            mock_bin / "code",
            f"#!/bin/sh\nprintf '%s\\n' \"$@\" >> {ed_log}\n",
        )

        # Mock external Yes/No orchestrator (`mock-yn`)
        yn_out = tmp / "yn_resolved.json"
        make_exe(
            mock_bin / "mock-yn",
            f"""#!/usr/bin/env python3
import json, sys
if sys.argv[1] == "list":
    print(json.dumps({{
        "schema_version": 1,
        "title": "Factory Decisions",
        "summary": "4 pending cards",
        "kind": "decisions",
        "cwd": {str(work)!r},
        "source": "mock-yn",
        "items": [
            {{"id": "c1", "label": "Card 1", "decision": {{"prompt": "Approve 1?", "risk": "low", "agent": "codex"}}}},
            {{"id": "c2", "label": "Card 2", "decision": {{"prompt": "Approve 2?", "risk": "medium", "agent": "claude"}}}},
            {{"id": "c3", "label": "Card 3", "decision": {{"prompt": "Approve 3?", "risk": "low", "agent": "codex"}}}},
            {{"id": "c4", "label": "Card 4", "path": "config.rs", "line": 1, "detail": "Deep detail", "decision": {{"prompt": "Approve 4?", "risk": "high", "agent": "claude"}}}}
        ]
    }}))
elif sys.argv[1] == "resolve":
    open({str(yn_out)!r}, "w").write(sys.stdin.read())
""",
        )

        # Scripted choices:
        # Card 1: y
        # Card 2: c -> "needs tests" -> n
        # Card 3: d
        # Card 4: ? -> o (jump!) -> y
        choices = tmp / "choices.txt"
        choices.write_text("y\nc\nneeds tests\nn\nd\n?\no\ny\n", encoding="utf-8")

        env = base_env(shell_bin, tmp, extra_path=[mock_bin])
        env["RCRS_AI_DECIDE_INPUT"] = str(choices)

        # 1. Direct agnostic pipe: mock-yn list | :read json - |> ai:decide |> :to json | mock-yn resolve
        res = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            mock-yn list --json | :read json - |> ai:decide |> :to json | mock-yn resolve
            """,
            cwd=work,
            env=env,
        )
        assert res.returncode == 0, f"decide pipe failed: {res.stderr}"
        resolved = json.loads(yn_out.read_text(encoding="utf-8"))
        assert [i["id"] for i in resolved["selected_items"]] == ["c1", "c4"]
        decs = {d["id"]: d for d in resolved["decisions"]}
        assert decs["c1"]["verdict"] == "yes"
        assert decs["c2"]["verdict"] == "no" and decs["c2"]["note"] == "needs tests"
        assert decs["c3"]["verdict"] == "defer"
        assert decs["c4"]["verdict"] == "yes"
        assert ed_log.exists() and f"{work}/config.rs:1" in ed_log.read_text()

        # 2. Local $RCRS_AI_DIR inbox state tracking & per-bundle fan-out
        store = tmp / "store"
        store.mkdir(mode=0o700, exist_ok=True)
        (store / "20270101-120000-agent-a.decisions.json").write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "title": "Agent A",
                    "summary": "2 decisions",
                    "kind": "decisions",
                    "cwd": str(work),
                    "source": "codex",
                    "items": [
                        {"id": "a1", "label": "A1", "decision": {"prompt": "Do A1?"}},
                        {"id": "a2", "label": "A2", "decision": {"prompt": "Do A2?"}},
                    ],
                }
            ),
            encoding="utf-8",
        )
        (store / "20270101-120001-agent-b.decisions.json").write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "title": "Agent B",
                    "summary": "1 decision",
                    "kind": "decisions",
                    "cwd": str(work),
                    "source": "claude",
                    "items": [
                        {"id": "b1", "label": "B1", "decision": {"prompt": "Do B1?"}},
                    ],
                }
            ),
            encoding="utf-8",
        )
        inbox_choices = tmp / "inbox_choices.txt"
        inbox_choices.write_text("y\nd\nn\n", encoding="utf-8")
        res_in = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            before=`{{ai:inbox --count}}
            _v_in={{ai:inbox --input {inbox_choices}}}
            after=`{{ai:inbox --count}}
            with_def=`{{ai:inbox --deferred --count}}
            printf '%s %s %s\\n' $before $after $with_def
            """,
            cwd=work,
            env=env,
        )
        assert res_in.returncode == 0, f"inbox failed: {res_in.stderr}"
        assert res_in.stdout.strip() == "3 0 1", f"unexpected counts: {res_in.stdout}"
        verdict_files = list(store.glob("*.verdicts.json"))
        assert len(verdict_files) == 2, f"expected 2 fan-out verdict files, got {verdict_files}"

        # 3. Verify `ai:decide` uses `fzf` by default when on PATH and respects `$RCRS_AI_PICKER` override
        fzf_calls = tmp / "fzf_decide.log"
        make_exe(
            mock_bin / "fzf",
            f"#!/bin/sh\necho FZF_USED >> {fzf_calls}\nprintf '\\ny\\n'\n",
        )
        custom_calls = tmp / "custom_decide.log"
        custom_picker = make_exe(
            mock_bin / "my-picker",
            f"#!/bin/sh\necho CUSTOM_USED >> {custom_calls}\nprintf 'ctrl-d\\n\\n'\n",
        )
        env_fzf = base_env(shell_bin, tmp, extra_path=[mock_bin])
        res_fzf = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            b={{
                schema_version: $one,
                title: 'External fzf decide',
                summary: '1 card',
                kind: 'decisions',
                items: {{ {{id: 'k1', label: 'K1', decision: {{prompt: 'Approve K1?'}}}} }}
            }}
            ai:decide $b |> :to json
            """,
            cwd=work,
            env=env_fzf,
        )
        assert res_fzf.returncode == 0, f"decide with fzf failed: {res_fzf.stderr}"
        assert fzf_calls.exists() and "FZF_USED" in fzf_calls.read_text()
        assert json.loads(res_fzf.stdout)["decisions"][0]["verdict"] == "yes"

        env_custom = dict(env_fzf, RCRS_AI_PICKER=str(custom_picker))
        res_custom = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            b={{
                schema_version: $one,
                title: 'Custom picker decide',
                summary: '1 card',
                kind: 'decisions',
                items: {{ {{id: 'k2', label: 'K2', decision: {{prompt: 'Defer K2?'}}}} }}
            }}
            ai:decide $b |> :to json
            """,
            cwd=work,
            env=env_custom,
        )
        assert res_custom.returncode == 0, f"decide with custom picker failed: {res_custom.stderr}"
        assert custom_calls.exists() and "CUSTOM_USED" in custom_calls.read_text()
        assert json.loads(res_custom.stdout)["decisions"][0]["verdict"] == "defer"


def suite_endpoints(shell_bin: pathlib.Path) -> None:
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        work = tmp / "work"
        work.mkdir()

        clip_log = tmp / "clip.txt"
        make_exe(mock_bin / "pbcopy", f"#!/bin/sh\ncat > {clip_log}\n")
        env = base_env(shell_bin, tmp, extra_path=[mock_bin])

        # 1. path_b64 fail-closed in ai:jump
        res_b64 = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            b={{
                schema_version: $one,
                title: 'Raw path',
                summary: 'Non-UTF8 path',
                kind: 'files',
                items: {{ {{id: '1', label: 'bad', path_b64: '/+8='}} }}
            }}
            ai:jump $b
            """,
            cwd=work,
            env=env,
        )
        assert res_b64.returncode != 0 and "path_b64" in res_b64.stderr

        # 2. ai:handback preserves session & provenance & copies
        res_hb = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            one={:to-integer 1}
            five={:to-integer 5}
            b={{
                schema_version: $one,
                title: 'Review',
                summary: 'Summary',
                kind: 'review',
                cwd: '/tmp/repo',
                source: 'claude',
                session: {{provider: 'claude', id: 's-99'}},
                provenance: {{shown: $one, total: $five}},
                items: {{ {{id: '1', label: 'Finding 1'}} }}
            }}
            ai:handback --note 'Fix this' --copy $b
            """,
            cwd=work,
            env=env,
        )
        assert res_hb.returncode == 0, res_hb.stderr
        hb = json.loads(res_hb.stdout)
        assert hb["note"] == "Fix this"
        assert hb["session"] == {"provider": "claude", "id": "s-99"}
        assert hb["provenance"]["total"] == 5
        assert json.loads(clip_log.read_text())["note"] == "Fix this"


def suite_ask(shell_bin: pathlib.Path) -> None:
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        work = tmp / "work"
        work.mkdir()

        codex_log = tmp / "codex_argv.json"
        claude_log = tmp / "claude_argv.json"

        # Mock codex writing strict bundle or turn to -o <file> and thread.started event to stdout (--json)
        make_exe(
            mock_bin / "codex",
            f"""#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
open({str(codex_log)!r}, "w").write(json.dumps(args))
out_file = args[args.index("-o") + 1]
schema = args[args.index("--output-schema") + 1]
print(json.dumps({{"type": "thread.started", "thread_id": "codex-thread-42"}}))
if "turn" in schema:
    doc = {{
        "schema_version": 1,
        "comment": "Proposed pipeline",
        "draft_edit": {{"base_revision": 1, "source": ":read json jobs.json", "summary": "Read jobs"}},
        "bundle": None
    }}
else:
    doc = {{
        "schema_version": 1,
        "title": "Codex Findings",
        "summary": "Found one item.",
        "kind": "explore",
        "cwd": None,
        "created_at": None,
        "source": None,
        "script": None,
        "items": [{{
            "id": "1",
            "label": "Row 1",
            "group": "high",
            "detail": None,
            "path": None,
            "path_b64": None,
            "line": None,
            "end_line": None,
            "action": None,
            "tags": None,
            "value_json": json.dumps({{"status": "error", "n": 3}}),
            "decision": None
        }}]
    }}
open(out_file, "w").write(json.dumps(doc))
""",
        )

        # Mock claude recording argv and returning session_id
        make_exe(
            mock_bin / "claude",
            f"""#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
open({str(claude_log)!r}, "w").write(json.dumps(args))
print(json.dumps({{
    "session_id": "claude-sess-7",
    "structured_output": {{
        "schema_version": 1,
        "title": "Claude Findings",
        "summary": "Verified.",
        "kind": "review",
        "items": [{{"id": "c1", "label": "Checked"}}]
    }}
}}))
""",
        )

        env = base_env(shell_bin, tmp, extra_path=[mock_bin])

        # 1. Turn 1 on codex -> strict value_json decoding + session capture -> Turn 2 resume -> cross-provider switch to claude (MUST NOT leak codex session!)
        res = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define review {{provider: codex, model: 'gpt-5', policy: read-only}}
            ai:define fast {{provider: claude, model: sonnet, policy: no-tools}}
            ai:use review
            b1={ai:ask -q 'Inspect rows'}
            b2={ai:ask -q --resume 'Why did row 1 fail?' $b1}
            # One-shot --profile fast (claude) with --resume passing codex bundle MUST NOT leak codex session!
            b3={ai:ask -q --profile fast --resume 'Double check' $b2}
            cur_cfg={ai:config}
            still_prof={:get profile $cur_cfg}
            t1={ai:ask -q --turn --draft ':read json' --base-revision 1 'Write pipeline'}
            b1_items={:get items $b1}
            b1_first={:first $b1_items}
            b1_val={:get value $b1_first}
            b1_sess={:get session $b1}
            b3_sess={:get session $b3}
            t1_comment={:get comment $t1}
            t1_src={:get {{draft_edit, source}} $t1}
            :to json {{
                b1_val: $b1_val,
                b1_sess: $b1_sess,
                b3_sess: $b3_sess,
                still_prof: $still_prof,
                t1_comment: $t1_comment,
                t1_src: $t1_src
            }}
            """,
            cwd=work,
            env=env,
        )
        assert res.returncode == 0, f"ask suite failed: {res.stderr}"
        out = json.loads(res.stdout)
        assert out["b1_val"] == {"status": "error", "n": 3}, "value_json must decode to native dict"
        assert out["b1_sess"] == {"provider": "codex", "id": "codex-thread-42"}
        assert out["b3_sess"] == {"provider": "claude", "id": "claude-sess-7"}
        assert out["still_prof"] == "review", "one-shot --profile must not mutate active profile"
        assert out["t1_src"] == ":read json jobs.json"

        claude_argv = json.loads(claude_log.read_text())
        assert "--resume" not in claude_argv, f"codex session leaked into claude argv: {claude_argv}"
        assert "--tools" in claude_argv and "" in claude_argv, "claude no-tools flag missing"

        # Verify codex Turn 2 actually passed `exec resume codex-thread-42`
        res_r = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:use codex
            _b={ai:ask -q --session 'codex-thread-42' 'Follow up'}
            """,
            cwd=work,
            env=env,
        )
        assert res_r.returncode == 0, res_r.stderr
        codex_argv = json.loads(codex_log.read_text())
        assert codex_argv[:2] == ["exec", "resume"], f"bad resume argv: {codex_argv}"
        assert codex_argv[-2:] == ["codex-thread-42", "-"], f"bad resume tail: {codex_argv}"
        assert "--sandbox" not in codex_argv and "--color" not in codex_argv, f"forbidden resume flags: {codex_argv}"

        # 2. Fail-closed --no-tools on codex
        res_nt = run_rcrs(
            shell_bin,
            ". $RCRS_AI_ROOT^'/ai.rc' && ai:ask --provider codex --no-tools 'hi'",
            cwd=work,
            env=env,
        )
        assert res_nt.returncode != 0 and "no-tools" in res_nt.stderr

        # 3. In-process callable responder (`--responder FN`)
        res_fn = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            fn local_resp {
                q={:get question $1}
                one={:to-integer 1}
                yield {{
                    schema_version: $one,
                    comment: 'Local answer for: '^$q,
                    draft_edit: {{source: 'echo ok'}},
                    session: {{provider: 'custom', id: 'local-1'}}
                }}
            }
            ref_fn={:ref local_resp}
            t={ai:ask -q --turn --responder $ref_fn 'explain'}
            :to json $t
            """,
            cwd=work,
            env=env,
        )
        assert res_fn.returncode == 0, f"callable responder failed: {res_fn.stderr}"
        t_doc = json.loads(res_fn.stdout)
        assert t_doc["comment"] == "Local answer for: explain"
        assert t_doc["session"] == {"provider": "custom", "id": "local-1"}


def suite_producers(shell_bin: pathlib.Path) -> None:
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        repo = tmp / "repo"
        repo.mkdir()
        env = base_env(shell_bin, tmp)

        # Initialize disposable git repo with awkward filename
        subprocess.run(["git", "init", "-q"], cwd=str(repo), env=env, check=True)
        subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=str(repo), env=env, check=True)
        subprocess.run(["git", "config", "user.name", "Test User"], cwd=str(repo), env=env, check=True)
        (repo / "sample.rc").write_text("fn hello { echo hi }\n", encoding="utf-8")
        subprocess.run(["git", "add", "sample.rc"], cwd=str(repo), env=env, check=True)
        subprocess.run(["git", "commit", "-q", "-m", "initial commit"], cwd=str(repo), env=env, check=True)
        (repo / "-weird's file *.txt").write_text("data\n", encoding="utf-8")

        res = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            d={ai:dir --depth 2 .}
            gs={ai:git status}
            gl={ai:git log -n 5}
            sy={ai:symbols sample.rc}
            d_items={:get items $d}
            gs_items={:get items $gs}
            gl_items={:get items $gl}
            sy_items={:get items $sy}
            dir_paths={:map lam{ :get path $1 } $d_items}
            git_status={:map lam{ :get path $1 } $gs_items}
            git_log_count={:count $gl_items}
            sym_labels={:map lam{ :get label $1 } $sy_items}
            :to json {{
                dir_paths: $dir_paths,
                git_status: $git_status,
                git_log_count: $git_log_count,
                sym_labels: $sym_labels
            }}
            """,
            cwd=repo,
            env=env,
        )
        assert res.returncode == 0, f"producers failed: {res.stderr}"
        out = json.loads(res.stdout)
        assert "-weird's file *.txt" in out["dir_paths"]
        assert "-weird's file *.txt" in out["git_status"]
        assert out["git_log_count"] == 1
        assert any("hello" in s for s in out["sym_labels"])


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--shell", default=str(REPO_ROOT / "target/debug/rcrs"))
    args = parser.parse_args()
    shell_bin = pathlib.Path(args.shell).resolve()
    if not shell_bin.exists():
        print(f"ERROR: rcrs binary not found at {shell_bin}", file=sys.stderr)
        return 2

    suites = [
        ("core", suite_core),
        ("config", suite_config),
        ("browse_and_preview", suite_browse_and_preview),
        ("decide_and_inbox", suite_decide_and_inbox),
        ("endpoints", suite_endpoints),
        ("ask", suite_ask),
        ("producers", suite_producers),
    ]
    failed = 0
    for name, fn in suites:
        try:
            fn(shell_bin)
            print(f"PASS {name}")
        except Exception as exc:
            failed += 1
            print(f"FAIL {name}: {exc}", file=sys.stderr)
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
