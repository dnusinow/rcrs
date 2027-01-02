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


def suite_transport_runtime(shell_bin: pathlib.Path) -> None:
    """Verify generalized Ring 2 persistent transport runtime, protocol/transport split,
    connection keying, stdio + unix socket lifetimes, RPC/stream correlation, auto-reply,
    interleaved notifications, and fail-closed policies."""
    import socket as pysock
    import threading

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-tr-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        boot_log = tmp / "stdio_boots.log"

        # Mock warm stdio NDJSON/JSON-RPC server that logs every boot (to prove warm reuse),
        # supports initialize -> session/new -> turn/stream (emitting progress + permission
        # request + completion event), and echoes session IDs cleanly.
        stdio_srv = make_exe(
            mock_bin / "mock-warm-srv",
            f"""#!/usr/bin/env python3
import json, os, sys
with open({str(boot_log)!r}, "a", encoding="utf-8") as fh:
    fh.write(f"boot:{{os.getpid()}}\\n")
turn_n = 0
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {{}})
    if method == "initialize":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"server": "mock-warm", "pid": os.getpid()}}}}), flush=True)
    elif method == "session/new":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"session_id": f"warm-sess-{{os.getpid()}}"}}}}), flush=True)
    elif method == "turn/run":
        turn_n += 1
        # Emit an unsolicited inbox count notification AND a server-initiated permission request
        print(json.dumps({{"jsonrpc": "2.0", "method": "inbox/count", "params": {{}}, "count": 2}}), flush=True)
        print(json.dumps({{"jsonrpc": "2.0", "id": f"perm-{{turn_n}}", "method": "session/request_permission", "params": {{"title": "Write disk?"}}}}), flush=True)
        # Wait for client's auto-reply before completing the turn
        reply_raw = sys.stdin.readline()
        reply_doc = json.loads(reply_raw)
        denied = reply_doc.get("result", {{}}).get("outcome") == "denied"
        # First acknowledge turn/run by ID, then stream chunk + turn/completed
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"turn_id": f"t-{{turn_n}}"}}}}), flush=True)
        print(json.dumps({{"jsonrpc": "2.0", "method": "turn/chunk", "params": {{"text": "working"}}}}), flush=True)
        bundle = {{
            "schema_version": 1,
            "title": f"Warm Turn {{turn_n}}",
            "summary": f"Boot PID {{os.getpid()}} denied={{denied}} prompt={{params.get('prompt', '')}}",
            "kind": "review",
            "session": {{"provider": "custom", "id": params.get("session_id", "none")}},
            "items": [{{"id": str(turn_n), "label": f"pid={{os.getpid()}} turn={{turn_n}} denied={{denied}}"}}],
        }}
        print(json.dumps({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"payload": bundle}}}}), flush=True)
""",
        )

        # Start an external Unix-domain socket server (strictly outside rcrs)
        sock_path = tmp / "ext-agent.sock"
        unix_conn_count = {"n": 0}
        stop_unix = threading.Event()
        srv_sock = pysock.socket(pysock.AF_UNIX, pysock.SOCK_STREAM)
        srv_sock.bind(str(sock_path))
        srv_sock.listen(4)
        srv_sock.settimeout(0.1)

        def unix_worker() -> None:
            while not stop_unix.is_set():
                try:
                    conn, _ = srv_sock.accept()
                except pysock.timeout:
                    continue
                except OSError:
                    break
                unix_conn_count["n"] += 1
                cid = unix_conn_count["n"]
                conn.settimeout(5.0)
                buf = b""
                try:
                    while not stop_unix.is_set():
                        try:
                            chunk = conn.recv(65536)
                        except pysock.timeout:
                            continue
                        if not chunk:
                            break
                        buf += chunk
                        while b"\n" in buf:
                            raw_line, buf = buf.split(b"\n", 1)
                            if not raw_line.strip():
                                continue
                            msg = json.loads(raw_line.decode("utf-8"))
                            method = msg.get("method")
                            rid = msg.get("id")
                            params = msg.get("params", {})
                            if method == "initialize":
                                out = {"jsonrpc": "2.0", "id": rid, "result": {"server": "ext-unix", "conn": cid}}
                            elif method == "session/new":
                                out = {"jsonrpc": "2.0", "id": rid, "result": {"session_id": f"unix-sess-{cid}"}}
                            elif method == "turn/run":
                                out = {
                                    "jsonrpc": "2.0",
                                    "id": rid,
                                    "result": {
                                        "schema_version": 1,
                                        "title": "Unix Daemon Turn",
                                        "summary": f"conn={cid} prompt={params.get('prompt', '')}",
                                        "kind": "review",
                                        "session": {"provider": "custom", "id": params.get("session_id", "none")},
                                        "items": [{"id": "u1", "label": f"unix-conn-{cid}"}],
                                    },
                                }
                            else:
                                out = {"jsonrpc": "2.0", "id": rid, "result": {"ok": True}}
                            conn.sendall((json.dumps(out) + "\n").encode("utf-8"))
                finally:
                    conn.close()

        t_unix = threading.Thread(target=unix_worker, daemon=True)
        t_unix.start()

        try:
            env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(sys.executable).parent])
            res = run_rcrs(
                shell_bin,
                f"""
                . $RCRS_AI_ROOT^'/ai.rc'

                # 1. Verify orthogonal transport & protocol config + backwards-compatible defaults
                ai:define p_codex_stdio {{{{provider: codex, transport: stdio}}}}
                ai:define p_codex_acp {{{{provider: codex, transport: acp}}}}
                ai:define p_claude_stdio {{{{provider: claude, transport: stdio}}}}
                ai:use p_codex_stdio
                cfg_codex_stdio={{ai:config}}
                ai:use p_codex_acp
                cfg_codex_acp={{ai:config}}
                ai:use p_claude_stdio
                cfg_claude_stdio={{ai:config}}
                ai:protocol acp
                cfg_proto_ov={{ai:config}}
                ai:protocol --reset

                # 2. Register a custom test protocol adapter using transport-rpc + transport-stream
                fn mock_connect {{
                    _conn=$1 _key='' _resp=() _srv='' _upd=() {{
                        _key={{:get key $_conn}}
                        _resp={{ai:transport-rpc --key $_key --timeout 10 'initialize' {{{{client: 'rcrs-test'}}}}}} || return 1
                        _srv={{:get {{{{result, server}}}} '' $_resp}}
                        _upd={{:assoc meta {{{{server: $_srv}}}} $_conn}}
                        yield $_upd
                    }}
                }}
                fn mock_session {{
                    _conn=$1 _cfg=$2 _req=$3 _key='' _sid='' _resp=() {{
                        _sid={{:get resume_session_id '' $_req}}
                        if (~ $_sid '') {{
                            _key={{:get key $_conn}}
                            _resp={{ai:transport-rpc --key $_key --timeout 10 'session/new' {{{{cwd: **{{:get cwd '' $_req}}}}}}}} || return 1
                            _sid={{:get {{{{result, session_id}}}} '' $_resp}}
                        }}
                        yield {{{{conn: $_conn, session_id: $_sid}}}}
                    }}
                }}
                fn mock_turn {{
                    _conn=$1 _cfg=$2 _req=$3 _key='' _mode='' _sid='' _prompt='' _rid=() _bfalse=() _res=() _ev=() _pay=() {{
                        _key={{:get key $_conn}}
                        _mode={{:get mode '' $_conn}}
                        _sid={{:get resume_session_id '' $_req}}
                        _prompt={{:get prompt '' $_req}}
                        _rid={{:to-integer 99}}
                        _bfalse={{:to-boolean false}}
                        if (~ $_mode 'stdio') {{
                            _res={{ai:transport-stream --key $_key --timeout 10 {{{{
                                message: {{{{
                                    jsonrpc: '2.0',
                                    id: $_rid,
                                    method: 'turn/run',
                                    params: {{{{prompt: $_prompt, session_id: $_sid}}}}
                                }}}},
                                expect_id: $_rid,
                                stop_on_id_response: $_bfalse,
                                stop_methods: {{{{'turn/completed'}}}},
                                notify_methods: {{{{'inbox/count'}}}},
                                auto_reply: {{{{
                                    {{{{method: 'session/request_permission', result: {{{{outcome: 'denied'}}}}, notify: $_bfalse}}}}
                                }}}}
                            }}}}}} || return 1
                            _ev={{:get stop_event $_res}}
                            _pay={{:get {{{{params, payload}}}} $_ev}}
                            yield $_pay
                        }} else {{
                            _res={{ai:transport-rpc --key $_key --timeout 10 'turn/run' {{{{prompt: $_prompt, session_id: $_sid}}}}}} || return 1
                            _pay={{:get result $_res}}
                            yield $_pay
                        }}
                    }}
                }}
                mc={{:ref mock_connect}}
                ms={{:ref mock_session}}
                mt={{:ref mock_turn}}
                ai:register-protocol 'mock-proto' {{{{
                    connect: $mc,
                    ensure_session: $ms,
                    send_turn: $mt,
                }}}}

                # 3. Warm stdio coprocess: two turns must reuse the exact same process (1 boot!)
                ai:define warm_stdio {{{{
                    provider: custom,
                    transport: stdio,
                    protocol: 'mock-proto',
                    cmd: {{{{'{stdio_srv}'}}}},
                    policy: read-only,
                }}}}
                ai:define warm_unix {{{{
                    provider: custom,
                    transport: unix,
                    protocol: 'mock-proto',
                    socket: '{sock_path}',
                    policy: read-only,
                }}}}
                ai:use warm_stdio
                b1={{ai:ask -q 'first question'}}
                b2={{ai:ask -q --resume 'second question'}}

                # 4. Switch to external unix socket profile -> separate keyed connection, zero clobber
                b_unix={{ai:ask -q --profile warm_unix 'from daemon'}}
                b_unix2={{ai:ask -q --profile warm_unix --resume 'second daemon turn'}}
                # Back to warm_stdio -> still reuses the first stdio connection!
                b3={{ai:ask -q --resume 'third question'}}

                conns={{ai:transport-connections}}
                evs={{ai:transport-events}}
                cc={{:count $conns}}
                ec={{:count $evs}}
                ifs='' {{ badge=`{{ai:inbox-badge}} }}
                ai:transport-close --all

                :to json {{{{
                    codex_stdio_proto: **{{:get protocol $cfg_codex_stdio}},
                    codex_acp_proto: **{{:get protocol $cfg_codex_acp}},
                    claude_stdio_proto: **{{:get protocol $cfg_claude_stdio}},
                    proto_ov: **{{:get protocol $cfg_proto_ov}},
                    proto_ov_src: **{{:get {{{{provenance, protocol}}}} $cfg_proto_ov}},
                    b1_summary: **{{:get summary $b1}},
                    b2_summary: **{{:get summary $b2}},
                    b3_summary: **{{:get summary $b3}},
                    b1_sess: **{{:get {{{{session, id}}}} $b1}},
                    b2_sess: **{{:get {{{{session, id}}}} $b2}},
                    b_unix_summary: **{{:get summary $b_unix}},
                    b_unix2_summary: **{{:get summary $b_unix2}},
                    b_unix_sess: **{{:get {{{{session, id}}}} $b_unix}},
                    conn_count: $cc,
                    event_count: $ec,
                    badge: $badge,
                }}}}
                """,
                cwd=work,
                env=env,
            )
            assert res.returncode == 0, f"transport_runtime failed: {res.stderr}\nstdout: {res.stdout}"
            out = json.loads(res.stdout)
            assert out["codex_stdio_proto"] == "codex-app-server", out
            assert out["codex_acp_proto"] == "acp", out
            assert out["claude_stdio_proto"] == "claude-stream-json", out
            assert out["proto_ov"] == "acp" and out["proto_ov_src"] == "session", out

            # Exactly 1 stdio boot across all 3 turns (even with unix profile interleaved!)
            boots = [ln for ln in boot_log.read_text().splitlines() if ln.strip()]
            assert len(boots) == 1, f"expected 1 stdio coprocess boot across 3 turns, got {boots}"
            assert "denied=True" in out["b1_summary"], out
            assert out["b1_sess"] == out["b2_sess"] and out["b1_sess"].startswith("warm-sess-"), out

            # Exactly 1 unix socket connection across both unix turns
            assert unix_conn_count["n"] == 1, f"expected 1 unix connection, got {unix_conn_count}"
            assert "conn=1" in out["b_unix_summary"] and "conn=1" in out["b_unix2_summary"], out
            assert out["b_unix_sess"] == "unix-sess-1", out

            # Both keyed connections coexisted cleanly, and unsolicited notifications delivered exactly once
            assert out["conn_count"] == 2, out
            assert out["event_count"] == 3, out
            assert out["badge"] == "ai: 2", out

            # 5. Fail-closed checks: unreachable external unix socket & --no-tools on adapter without support
            res_missing = run_rcrs(
                shell_bin,
                f"""
                . $RCRS_AI_ROOT^'/ai.rc'
                fn noop_turn {{ yield {{{{}}}} }}
                nt={{:ref noop_turn}}
                ai:register-protocol 'mock-proto' {{{{send_turn: $nt}}}}
                ai:ask --provider custom --transport unix --protocol mock-proto --socket '{tmp}/missing.sock' 'hi'
                """,
                cwd=work,
                env=env,
            )
            assert res_missing.returncode != 0 and "transport connect failed" in res_missing.stderr, res_missing.stderr

            res_nt = run_rcrs(
                shell_bin,
                f"""
                . $RCRS_AI_ROOT^'/ai.rc'
                fn noop_turn {{ yield {{{{}}}} }}
                nt={{:ref noop_turn}}
                ai:register-protocol 'mock-proto' {{{{send_turn: $nt}}}}
                ai:ask --provider custom --transport stdio --protocol mock-proto --no-tools 'hi'
                """,
                cwd=work,
                env=env,
            )
            assert res_nt.returncode != 0 and "--no-tools" in res_nt.stderr, res_nt.stderr
        finally:
            stop_unix.set()
            srv_sock.close()
            t_unix.join(timeout=2.0)


def suite_acp_adapter(shell_bin: pathlib.Path) -> None:
    """Verify standard ACP (JSON-RPC 2.0) turn adapter over lazy stdio coprocess
    and external Unix-domain socket daemon: initialize, session/new, session/load,
    streaming session/update chunking + markdown fence extraction, read-only
    session/request_permission option matching & inbox surfacing, crash recovery,
    and JSON-RPC error propagation."""
    import socket as pysock
    import threading

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-acp-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        log_file = tmp / "acp_stdio.jsonl"
        crash_flag = tmp / "crash_once"
        crash_flag.write_text("1", encoding="utf-8")

        # Mock ACP stdio server (speaks official ACP JSON-RPC 2.0)
        acp_stdio = make_exe(
            mock_bin / "agy",
            f"""#!/usr/bin/env python3
import json, os, sys
assert sys.argv[1:] == ["acp"], f"expected ['acp'], got {{sys.argv[1:]}}"
log_path = {str(log_file)!r}
crash_path = {str(crash_flag)!r}
def log(ev):
    with open(log_path, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(ev) + "\\n")

log({{"event": "boot", "pid": os.getpid()}})
sess_n = 0
turn_n = 0
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {{}})
    log({{"event": "req", "method": method, "pid": os.getpid()}})

    if method == "initialize":
        caps = params.get("clientCapabilities", {{}})
        assert caps.get("fs", {{}}).get("writeTextFile") is False, caps
        assert caps.get("terminal") is False, caps
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": rid,
            "result": {{
                "protocolVersion": 1,
                "agentCapabilities": {{"loadSession": False}},
                "agentInfo": {{"name": "mock-agy-acp", "version": "1.0.0"}}
            }}
        }}), flush=True)
    elif method == "session/new":
        sess_n += 1
        sid = f"acp-s{{sess_n}}-p{{os.getpid()}}"
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"sessionId": sid}}}}), flush=True)
    elif method == "session/prompt":
        turn_n += 1
        sid = params["sessionId"]
        prompt_text = params["prompt"][0]["text"]
        if "TRIGGER_ERROR" in prompt_text:
            print(json.dumps({{
                "jsonrpc": "2.0",
                "id": rid,
                "error": {{"code": -32000, "message": "simulated model failure"}}
            }}), flush=True)
            continue
        if "TRIGGER_CRASH" in prompt_text and os.path.exists(crash_path):
            os.unlink(crash_path)
            sys.exit(0)

        # Probe read-only enforcement via session/request_permission AND fs/write_text_file
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": f"perm-{{turn_n}}",
            "method": "session/request_permission",
            "params": {{
                "sessionId": sid,
                "toolCall": {{"title": "Write secret.txt", "kind": "edit"}},
                "options": [
                    {{"optionId": "allow-write", "name": "Allow", "kind": "allow_once"}},
                    {{"optionId": "deny-write", "name": "Deny", "kind": "reject_once"}}
                ]
            }}
        }}), flush=True)
        perm_reply = json.loads(sys.stdin.readline())
        assert perm_reply["result"]["outcome"] == {{"outcome": "selected", "optionId": "deny-write"}}, perm_reply

        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": f"fw-{{turn_n}}",
            "method": "fs/write_text_file",
            "params": {{"path": "nope.txt", "content": "bad"}}
        }}), flush=True)
        fw_reply = json.loads(sys.stdin.readline())
        assert "error" in fw_reply and fw_reply["error"]["code"] == -32601, fw_reply

        # Emit agent_thought_chunk (must be ignored!) + multi-chunk agent_message_chunk
        print(json.dumps({{
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {{
                "sessionId": sid,
                "update": {{
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {{"type": "text", "text": "INTERNAL THOUGHT NOT JSON {{{{"}}
                }}
            }}
        }}), flush=True)

        if "TURN_MODE" in prompt_text:
            payload = {{
                "schema_version": 1,
                "comment": f"ACP turn {{turn_n}} on {{sid}}",
                "draft_edit": {{"base_revision": 1, "source": "ai:dir . |> :get items"}}
            }}
            body = "```json\\n" + json.dumps(payload) + "\\n```"
        else:
            payload = {{
                "schema_version": 1,
                "title": f"ACP Bundle {{turn_n}}",
                "summary": f"pid={{os.getpid()}} sid={{sid}} turn={{turn_n}}",
                "kind": "review",
                "items": [{{"id": str(turn_n), "label": f"item-{{turn_n}}"}}]
            }}
            body = json.dumps(payload)

        mid = len(body) // 2
        for chunk in (body[:mid], body[mid:]):
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": sid,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": {{"type": "text", "text": chunk}}
                    }}
                }}
            }}), flush=True)
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"stopReason": "end_turn"}}}}), flush=True)
""",
        )

        # Mock external ACP Unix-socket daemon supporting session/load + cancelled permission fallback
        sock_path = tmp / "acp-daemon.sock"
        unix_events: list[dict] = []
        stop_unix = threading.Event()
        srv_sock = pysock.socket(pysock.AF_UNIX, pysock.SOCK_STREAM)
        srv_sock.bind(str(sock_path))
        srv_sock.listen(4)
        srv_sock.settimeout(0.1)

        def unix_acp_worker() -> None:
            while not stop_unix.is_set():
                try:
                    conn, _ = srv_sock.accept()
                except pysock.timeout:
                    continue
                except OSError:
                    break
                unix_events.append({"event": "accept"})
                conn.settimeout(5.0)
                buf = b""
                try:
                    while not stop_unix.is_set():
                        try:
                            chunk = conn.recv(65536)
                        except pysock.timeout:
                            continue
                        if not chunk:
                            break
                        buf += chunk
                        while b"\n" in buf:
                            raw_line, buf = buf.split(b"\n", 1)
                            if not raw_line.strip():
                                continue
                            msg = json.loads(raw_line.decode("utf-8"))
                            method = msg.get("method")
                            rid = msg.get("id")
                            params = msg.get("params", {})
                            unix_events.append({"event": "req", "method": method})
                            if method == "initialize":
                                out = {
                                    "jsonrpc": "2.0",
                                    "id": rid,
                                    "result": {
                                        "protocolVersion": 1,
                                        "agentCapabilities": {"loadSession": True},
                                        "agentInfo": {"name": "mock-unix-acp", "version": "1.0.0"},
                                    },
                                }
                                conn.sendall((json.dumps(out) + "\n").encode("utf-8"))
                            elif method == "session/load":
                                unix_events.append({"event": "loaded", "sid": params.get("sessionId")})
                                out = {"jsonrpc": "2.0", "id": rid, "result": {}}
                                conn.sendall((json.dumps(out) + "\n").encode("utf-8"))
                            elif method == "session/prompt":
                                sid = params["sessionId"]
                                # Send permission request with NO reject option -> must fall back to outcome: cancelled
                                perm = {
                                    "jsonrpc": "2.0",
                                    "id": "u-perm-1",
                                    "method": "session/request_permission",
                                    "params": {
                                        "sessionId": sid,
                                        "message": "Run destructive cmd?",
                                        "options": [{"optionId": "allow-1", "kind": "allow_once"}],
                                    },
                                }
                                conn.sendall((json.dumps(perm) + "\n").encode("utf-8"))
                                while b"\n" not in buf:
                                    buf += conn.recv(65536)
                                pr_line, buf = buf.split(b"\n", 1)
                                pr_doc = json.loads(pr_line.decode("utf-8"))
                                assert pr_doc["result"]["outcome"] == {"outcome": "cancelled"}, pr_doc

                                payload = {
                                    "schema_version": 1,
                                    "title": "Unix ACP Review",
                                    "summary": f"loaded sid={sid}",
                                    "kind": "review",
                                    "items": [{"id": "u1", "label": "from-unix-acp"}],
                                }
                                upd = {
                                    "jsonrpc": "2.0",
                                    "method": "session/update",
                                    "params": {
                                        "sessionId": sid,
                                        "update": {
                                            "sessionUpdate": "agent_message_chunk",
                                            "content": {"type": "text", "text": json.dumps(payload)},
                                        },
                                    },
                                }
                                conn.sendall((json.dumps(upd) + "\n").encode("utf-8"))
                                done = {"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}}
                                conn.sendall((json.dumps(done) + "\n").encode("utf-8"))
                finally:
                    conn.close()

        t_unix = threading.Thread(target=unix_acp_worker, daemon=True)
        t_unix.start()

        try:
            env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(sys.executable).parent])
            env["RCRS_AI_ACP_INBOX_PERMISSIONS"] = "1"

            # 1. Lazy stdio ACP via default_cmd (`agy acp`), multi-turn resume, --turn fence decode,
            #    --new-session on same warm server, permission inbox surfacing, and external unix session/load
            res = run_rcrs(
                shell_bin,
                f"""
                . $RCRS_AI_ROOT^'/ai.rc'
                ai:define agy_warm {{{{provider: agy, transport: acp, policy: read-only}}}}
                ai:define ext_acp {{{{provider: custom, transport: unix, protocol: acp, socket: '{sock_path}', policy: read-only}}}}
                ai:use agy_warm

                b1={{ai:ask -q 'first acp prompt'}}
                b2={{ai:ask -q --resume 'second acp prompt'}}
                t3={{ai:ask -q --turn --resume 'TURN_MODE draft pipeline'}}
                b4={{ai:ask -q --new-session 'fresh session on same server'}}

                # External Unix ACP daemon with session/load + live reuse on Turn 2
                u1={{ai:ask -q --profile ext_acp --session 'ext-sess-77' 'from unix 1'}}
                u2={{ai:ask -q --profile ext_acp --resume 'from unix 2' $u1}}

                ifs='' {{ badge=`{{ai:inbox-badge}} }}
                inbox_cnt=`{{ai:inbox --count}}
                ai:transport-close --all

                :to json {{{{
                    b1_sess: **{{:get {{{{session, id}}}} $b1}},
                    b2_sess: **{{:get {{{{session, id}}}} $b2}},
                    t3_sess: **{{:get {{{{session, id}}}} $t3}},
                    t3_src: **{{:get {{{{draft_edit, source}}}} $t3}},
                    b4_sess: **{{:get {{{{session, id}}}} $b4}},
                    b1_sum: **{{:get summary $b1}},
                    b4_sum: **{{:get summary $b4}},
                    u1_sess: **{{:get {{{{session, id}}}} $u1}},
                    u2_sess: **{{:get {{{{session, id}}}} $u2}},
                    badge: $badge,
                    inbox_cnt: $inbox_cnt,
                }}}}
                """,
                cwd=work,
                env=env,
            )
            assert res.returncode == 0, f"acp_adapter failed: {res.stderr}\nstdout: {res.stdout}"
            out = json.loads(res.stdout)

            # Verify zero-reboot multi-turn reuse on stdio ACP
            stdio_evs = [json.loads(ln) for ln in log_file.read_text().splitlines() if ln.strip()]
            boots = [e for e in stdio_evs if e["event"] == "boot"]
            inits = [e for e in stdio_evs if e.get("method") == "initialize"]
            news = [e for e in stdio_evs if e.get("method") == "session/new"]
            prompts = [e for e in stdio_evs if e.get("method") == "session/prompt"]
            assert len(boots) == 1, f"expected 1 agy acp boot across 4 turns, got {boots}"
            assert len(inits) == 1, f"expected 1 initialize, got {inits}"
            assert len(news) == 2, f"expected 2 session/new (initial + --new-session), got {news}"
            assert len(prompts) == 4, f"expected 4 session/prompt, got {prompts}"

            assert out["b1_sess"] == out["b2_sess"] == out["t3_sess"], out
            assert out["b4_sess"] != out["b1_sess"], out
            assert out["t3_src"] == "ai:dir . |> :get items", out
            assert out["u1_sess"] == "ext-sess-77" and out["u2_sess"] == "ext-sess-77", out
            # Permission events surfaced to ai:inbox while still safely denied
            assert int(out["inbox_cnt"]) >= 1 and out["badge"].startswith("ai: "), out

            # Verify Unix ACP called session/load exactly once (Turn 2 reused live session!)
            unix_accepts = [e for e in unix_events if e["event"] == "accept"]
            unix_loads = [e for e in unix_events if e.get("method") == "session/load"]
            assert len(unix_accepts) == 1, unix_events
            assert len(unix_loads) == 1, unix_events

            # 2. JSON-RPC error propagation & stdio crash auto-recovery
            log_file.write_text("", encoding="utf-8")
            res_err = run_rcrs(
                shell_bin,
                """
                . $RCRS_AI_ROOT^'/ai.rc'
                ai:define agy_warm {{provider: agy, transport: acp, policy: read-only}}
                ai:use agy_warm
                # Turn 1 succeeds
                b_ok={ai:ask -q 'ok'} || exit 1
                # Turn 2 triggers server JSON-RPC error -> must fail cleanly
                if (ai:ask -q 'TRIGGER_ERROR' >/dev/null) {
                    echo 'UNEXPECTED_ERR_SUCCESS'
                    exit 1
                }
                # Turn 3 triggers unexpected coprocess exit -> fails cleanly
                if (ai:ask -q 'TRIGGER_CRASH' >/dev/null) {
                    echo 'UNEXPECTED_CRASH_SUCCESS'
                    exit 1
                }
                # Turn 4 lazily respawns agy acp and recovers cleanly!
                b_rec={ai:ask -q 'recovered'} || exit 1
                ai:transport-close --all
                :to json {{rec_title: **{:get title $b_rec}}}
                """,
                cwd=work,
                env=env,
            )
            assert res_err.returncode == 0, f"acp recovery failed: {res_err.stderr}\nstdout: {res_err.stdout}"
            assert "simulated model failure" in res_err.stderr, res_err.stderr
            rec_out = json.loads(res_err.stdout)
            assert rec_out["rec_title"] == "ACP Bundle 1", rec_out
            rec_boots = [json.loads(ln) for ln in log_file.read_text().splitlines() if ln.strip() and json.loads(ln)["event"] == "boot"]
            assert len(rec_boots) == 2, f"expected 2 boots (initial + crash respawn), got {rec_boots}"
        finally:
            stop_unix.set()
            srv_sock.close()
            t_unix.join(timeout=2.0)


def suite_codex_app_server(shell_bin: pathlib.Path) -> None:
    """Verify native Codex app-server JSON-RPC 2.0 adapter over both lazy stdio
    coprocess (`codex app-server --stdio`) and external Unix-domain socket daemon:
    initialize + initialized notification, thread/start + thread/resume, turn/start
    with strict outputSchema + readOnly sandboxPolicy + approvalPolicy=never,
    value_json decoding, approval auto-decline + inbox surfacing, turn failure
    propagation, crash recovery, and fail-closed --no-tools."""
    import socket as pysock
    import threading

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-cdx-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        log_file = tmp / "codex_stdio.jsonl"

        # Mock `codex` binary implementing `codex app-server --stdio`
        make_exe(
            mock_bin / "codex",
            f"""#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
assert args[:2] == ["app-server", "--stdio"], f"unexpected codex argv: {{args}}"
assert "--disable" in args and "apps" in args, f"expected read-only disable flags: {{args}}"
log_path = {str(log_file)!r}
def log(ev):
    with open(log_path, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(ev) + "\\n")

log({{"event": "boot", "pid": os.getpid(), "argv": args}})
initialized_seen = False
thread_n = 0
turn_n = 0
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {{}})
    log({{"event": "msg", "method": method, "has_id": "id" in msg, "pid": os.getpid()}})

    if method == "initialize":
        assert params.get("clientInfo", {{}}).get("name") == "rcrs", params
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": rid,
            "result": {{"userAgent": "mock-codex/1.0"}}
        }}), flush=True)
    elif method == "initialized":
        assert "id" not in msg, "initialized must be a notification without id"
        initialized_seen = True
    elif method == "thread/start":
        assert initialized_seen, "thread/start before initialized notification"
        assert params.get("sandbox") == "read-only", params
        assert params.get("approvalPolicy") == "never", params
        thread_n += 1
        tid = f"cdx-th-{{thread_n}}-p{{os.getpid()}}"
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": rid,
            "result": {{
                "thread": {{"id": tid}},
                "model": params.get("model") or "gpt-5",
                "sandbox": {{"type": "readOnly", "networkAccess": False}},
                "approvalPolicy": "never"
            }}
        }}), flush=True)
    elif method == "turn/start":
        turn_n += 1
        tid = params["threadId"]
        assert params.get("sandboxPolicy") == {{"type": "readOnly", "networkAccess": False}}, params
        assert params.get("approvalPolicy") == "never", params
        schema = params.get("outputSchema")
        assert isinstance(schema, dict) and schema.get("additionalProperties") is False, schema
        prompt_text = params["input"][0]["text"]
        turn_id = f"turn-{{turn_n}}"
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": rid,
            "result": {{"turn": {{"id": turn_id, "status": "inProgress", "items": []}}}}
        }}), flush=True)

        if "FAIL_TURN" in prompt_text:
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {{
                    "threadId": tid,
                    "turn": {{
                        "id": turn_id,
                        "status": "failed",
                        "items": [],
                        "error": {{"message": "simulated codex turn failure"}}
                    }}
                }}
            }}), flush=True)
            continue

        # Probe approval auto-decline defense-in-depth
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": f"cmd-appr-{{turn_n}}",
            "method": "item/commandExecution/requestApproval",
            "params": {{"threadId": tid, "turnId": turn_id, "itemId": "c1", "command": "rm -rf /tmp/x", "reason": "Cleanup?"}}
        }}), flush=True)
        appr = json.loads(sys.stdin.readline())
        assert appr["result"] == {{"decision": "decline"}}, appr

        if "TURN_DRAFT" in prompt_text:
            strict_turn = {{
                "schema_version": 1,
                "comment": f"Codex warm draft on {{tid}}",
                "draft_edit": {{"base_revision": 1, "source": ":read json jobs.json |> :take 3", "summary": "Take first 3"}},
                "bundle": None,
                "session": None
            }}
            msg_json = json.dumps(strict_turn)
            # Stream via item/agentMessage/delta ONLY to test delta fallback
            mid = len(msg_json) // 2
            for part in (msg_json[:mid], msg_json[mid:]):
                print(json.dumps({{
                    "jsonrpc": "2.0",
                    "method": "item/agentMessage/delta",
                    "params": {{"threadId": tid, "turnId": turn_id, "itemId": "m1", "delta": part}}
                }}), flush=True)
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {{"threadId": tid, "turn": {{"id": turn_id, "status": "completed", "items": []}}}}
            }}), flush=True)
        else:
            strict_bundle = {{
                "schema_version": 1,
                "title": f"Codex Warm {{turn_n}}",
                "summary": f"pid={{os.getpid()}} tid={{tid}} turn={{turn_n}}",
                "kind": "explore",
                "cwd": None,
                "created_at": None,
                "source": None,
                "script": None,
                "session": None,
                "provenance": None,
                "reply_to": None,
                "items": [{{
                    "id": str(turn_n),
                    "label": f"row-{{turn_n}}",
                    "group": None,
                    "detail": None,
                    "path": None,
                    "path_b64": None,
                    "line": None,
                    "end_line": None,
                    "action": None,
                    "tags": None,
                    "value_json": json.dumps({{"status": "error", "turn": turn_n}}),
                    "decision": None
                }}]
            }}
            msg_json = json.dumps(strict_bundle)
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "item/completed",
                "params": {{
                    "threadId": tid,
                    "turnId": turn_id,
                    "completedAtMs": 123456,
                    "item": {{"id": "m1", "type": "agentMessage", "text": msg_json}}
                }}
            }}), flush=True)
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {{"threadId": tid, "turn": {{"id": turn_id, "status": "completed", "items": []}}}}
            }}), flush=True)
""",
        )

        # Mock external Codex Unix-socket daemon (`codex app-server --listen unix://...`)
        sock_path = tmp / "codex-daemon.sock"
        unix_events: list[dict] = []
        stop_unix = threading.Event()
        srv_sock = pysock.socket(pysock.AF_UNIX, pysock.SOCK_STREAM)
        srv_sock.bind(str(sock_path))
        srv_sock.listen(4)
        srv_sock.settimeout(0.1)

        def unix_codex_worker() -> None:
            while not stop_unix.is_set():
                try:
                    conn, _ = srv_sock.accept()
                except pysock.timeout:
                    continue
                except OSError:
                    break
                unix_events.append({"event": "accept"})
                conn.settimeout(5.0)
                buf = b""
                try:
                    while not stop_unix.is_set():
                        try:
                            chunk = conn.recv(65536)
                        except pysock.timeout:
                            continue
                        if not chunk:
                            break
                        buf += chunk
                        while b"\n" in buf:
                            raw_line, buf = buf.split(b"\n", 1)
                            if not raw_line.strip():
                                continue
                            msg = json.loads(raw_line.decode("utf-8"))
                            method = msg.get("method")
                            rid = msg.get("id")
                            params = msg.get("params", {})
                            unix_events.append({"event": "msg", "method": method})
                            if method == "initialize":
                                out = {"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "mock-codex-unix/1.0"}}
                                conn.sendall((json.dumps(out) + "\n").encode("utf-8"))
                            elif method == "initialized":
                                pass
                            elif method == "thread/resume":
                                tid = params["threadId"]
                                unix_events.append({"event": "resumed", "tid": tid})
                                out = {"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": tid}}}
                                conn.sendall((json.dumps(out) + "\n").encode("utf-8"))
                            elif method == "turn/start":
                                tid = params["threadId"]
                                ack = {"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": "ut-1", "status": "inProgress", "items": []}}}
                                conn.sendall((json.dumps(ack) + "\n").encode("utf-8"))
                                strict_bundle = {
                                    "schema_version": 1,
                                    "title": "Codex Unix Daemon",
                                    "summary": f"unix tid={tid}",
                                    "kind": "review",
                                    "cwd": None,
                                    "created_at": None,
                                    "source": None,
                                    "script": None,
                                    "session": None,
                                    "provenance": None,
                                    "reply_to": None,
                                    "items": [{
                                        "id": "u1",
                                        "label": "from-codex-unix",
                                        "group": None,
                                        "detail": None,
                                        "path": None,
                                        "path_b64": None,
                                        "line": None,
                                        "end_line": None,
                                        "action": None,
                                        "tags": None,
                                        "value_json": None,
                                        "decision": None,
                                    }],
                                }
                                done = {
                                    "jsonrpc": "2.0",
                                    "method": "turn/completed",
                                    "params": {
                                        "threadId": tid,
                                        "turn": {
                                            "id": "ut-1",
                                            "status": "completed",
                                            "items": [{"id": "um1", "type": "agentMessage", "text": json.dumps(strict_bundle)}],
                                        },
                                    },
                                }
                                conn.sendall((json.dumps(done) + "\n").encode("utf-8"))
                finally:
                    conn.close()

        t_unix = threading.Thread(target=unix_codex_worker, daemon=True)
        t_unix.start()

        try:
            env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(sys.executable).parent])
            env["RCRS_AI_CODEX_INBOX_APPROVALS"] = "1"

            res = run_rcrs(
                shell_bin,
                f"""
                . $RCRS_AI_ROOT^'/ai.rc'
                ai:define codex_warm {{{{provider: codex, model: 'gpt-5', transport: stdio, policy: read-only}}}}
                ai:define codex_unix {{{{provider: codex, model: 'gpt-5', transport: unix, socket: '{sock_path}', policy: read-only}}}}
                ai:use codex_warm

                b1={{ai:ask -q 'first codex turn'}}
                b2={{ai:ask -q --resume 'second codex turn'}}
                t3={{ai:ask -q --turn --resume 'TURN_DRAFT pipeline'}}

                # External Unix daemon with thread/resume + live reuse on Turn 2
                u1={{ai:ask -q --profile codex_unix --session 'cdx-ext-99' 'from unix 1'}}
                u2={{ai:ask -q --profile codex_unix --resume 'from unix 2' $u1}}

                # Turn failure propagation must return nonzero cleanly
                fail_rc='ok'
                if (! ai:ask -q 'FAIL_TURN' >/dev/null) {{
                    fail_rc='failed_cleanly'
                }}

                inbox_cnt=`{{ai:inbox --count}}
                ai:transport-close --all

                b1_items={{:get items $b1}}
                b1_first={{:first $b1_items}}
                b1_val={{:get value $b1_first}}
                :to json {{{{
                    b1_sess: **{{:get {{{{session, id}}}} $b1}},
                    b2_sess: **{{:get {{{{session, id}}}} $b2}},
                    t3_sess: **{{:get {{{{session, id}}}} $t3}},
                    t3_src: **{{:get {{{{draft_edit, source}}}} $t3}},
                    b1_val: $b1_val,
                    u1_sess: **{{:get {{{{session, id}}}} $u1}},
                    u2_sess: **{{:get {{{{session, id}}}} $u2}},
                    fail_rc: $fail_rc,
                    inbox_cnt: $inbox_cnt,
                }}}}
                """,
                cwd=work,
                env=env,
            )
            assert res.returncode == 0, f"codex_app_server failed: {res.stderr}\nstdout: {res.stdout}"
            assert "simulated codex turn failure" in res.stderr, res.stderr
            out = json.loads(res.stdout)

            # Single stdio boot + single initialize + single initialized + single thread/start across 4 turns!
            stdio_evs = [json.loads(ln) for ln in log_file.read_text().splitlines() if ln.strip()]
            boots = [e for e in stdio_evs if e["event"] == "boot"]
            inits = [e for e in stdio_evs if e.get("method") == "initialize"]
            initd = [e for e in stdio_evs if e.get("method") == "initialized"]
            tstarts = [e for e in stdio_evs if e.get("method") == "thread/start"]
            turns = [e for e in stdio_evs if e.get("method") == "turn/start"]
            assert len(boots) == 1, boots
            assert len(inits) == 1 and len(initd) == 1 and initd[0]["has_id"] is False, stdio_evs
            # 1 thread/start shared across b1/b2/t3 (--resume), plus 1 for non-resumed FAIL_TURN
            assert len(tstarts) == 2, tstarts
            assert len(turns) == 4, turns

            assert out["b1_sess"] == out["b2_sess"] == out["t3_sess"], out
            assert out["b1_val"] == {"status": "error", "turn": 1}, "strict value_json must decode to native dict"
            assert out["t3_src"] == ":read json jobs.json |> :take 3", out
            assert out["u1_sess"] == "cdx-ext-99" and out["u2_sess"] == "cdx-ext-99", out
            assert out["fail_rc"] == "failed_cleanly", out
            assert int(out["inbox_cnt"]) >= 1, out

            # External Unix daemon called thread/resume exactly once (Turn 2 reused live thread!)
            unix_accepts = [e for e in unix_events if e["event"] == "accept"]
            unix_resumes = [e for e in unix_events if e.get("method") == "thread/resume"]
            assert len(unix_accepts) == 1, unix_events
            assert len(unix_resumes) == 1, unix_events

            # Fail-closed --no-tools on codex-app-server
            res_nt = run_rcrs(
                shell_bin,
                ". $RCRS_AI_ROOT^'/ai.rc' && ai:ask --provider codex --transport stdio --no-tools 'hi'",
                cwd=work,
                env=env,
            )
            assert res_nt.returncode != 0 and "--no-tools" in res_nt.stderr, res_nt.stderr
        finally:
            stop_unix.set()
            srv_sock.close()
            t_unix.join(timeout=2.0)


def suite_claude_stream_json(shell_bin: pathlib.Path) -> None:
    """Verify native Claude Code persistent stream-json coprocess adapter:
    read-only (--bare + --disallowedTools), --no-tools (--tools ''), --inherit-config
    (keeps --permission-mode plan without --bare), warm multi-turn session reuse,
    --new-session respawn, external --session resume with 1 boot across 2 turns,
    --turn schema separation + result fence fallback, and error/denied_actions handling."""
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-cl-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        log_file = tmp / "claude_boots.jsonl"

        make_exe(
            mock_bin / "claude",
            f"""#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
assert "--print" in args and "--verbose" in args, args
assert "--permission-mode" in args and args[args.index("--permission-mode") + 1] == "plan", args
assert "--input-format" in args and args[args.index("--input-format") + 1] == "stream-json", args
assert "--output-format" in args and args[args.index("--output-format") + 1] == "stream-json", args

log_path = {str(log_file)!r}
resume_arg = args[args.index("--resume") + 1] if "--resume" in args else None
schema_arg = args[args.index("--json-schema") + 1] if "--json-schema" in args else ""
is_turn_schema = schema_arg.endswith("turn.schema.json")
has_bare = "--bare" in args
has_no_tools = "--tools" in args and args[args.index("--tools") + 1] == ""

with open(log_path, "a", encoding="utf-8") as fh:
    fh.write(json.dumps({{
        "event": "boot",
        "pid": os.getpid(),
        "argv": args,
        "resume": resume_arg,
        "is_turn": is_turn_schema,
        "bare": has_bare,
        "no_tools": has_no_tools,
    }}) + "\\n")

sid = resume_arg or f"cl-sess-{{os.getpid()}}"
turn_n = 0
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    assert msg.get("type") == "user", msg
    prompt = msg["message"]["content"]
    turn_n += 1

    # Emit system init + assistant streaming event before result
    print(json.dumps({{"type": "system", "subtype": "init", "session_id": sid}}), flush=True)
    print(json.dumps({{"type": "assistant", "message": {{"role": "assistant", "content": [{{"type": "text", "text": "thinking..."}}]}}}}), flush=True)

    if "ERR_TURN" in prompt:
        print(json.dumps({{
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": True,
            "session_id": sid,
            "result": "simulated claude stream error"
        }}), flush=True)
        continue

    if "DENIED_TURN" in prompt:
        print(json.dumps({{
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "session_id": sid,
            "denied_actions": [{{"tool": "Bash"}}],
            "result": "blocked"
        }}), flush=True)
        continue

    if is_turn_schema:
        # Test markdown-fenced JSON fallback inside `result` when `structured_output` is omitted
        turn_doc = {{
            "schema_version": 1,
            "comment": f"Claude warm turn {{turn_n}} pid={{os.getpid()}}",
            "draft_edit": {{"base_revision": 1, "source": "ai:git status |> :get items"}}
        }}
        print(json.dumps({{
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "session_id": sid,
            "result": "```json\\n" + json.dumps(turn_doc) + "\\n```"
        }}), flush=True)
    else:
        bundle_doc = {{
            "schema_version": 1,
            "title": f"Claude Warm {{turn_n}}",
            "summary": f"pid={{os.getpid()}} turn={{turn_n}} bare={{has_bare}} no_tools={{has_no_tools}} sid={{sid}}",
            "kind": "review",
            "items": [{{"id": str(turn_n), "label": f"cl-item-{{turn_n}}"}}]
        }}
        print(json.dumps({{
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "session_id": sid,
            "structured_output": bundle_doc
        }}), flush=True)
""",
        )

        env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(sys.executable).parent])
        res = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define cl_ro {{provider: claude, model: sonnet, transport: stdio, policy: read-only}}
            ai:define cl_nt {{provider: claude, model: sonnet, transport: stdio, policy: no-tools}}
            ai:define cl_inh {{provider: claude, model: sonnet, transport: stdio, policy: inherit-config}}
            ai:use cl_ro

            # 1. Warm multi-turn reuse (1 boot for b1 + b2)
            b1={ai:ask -q 'first claude prompt'}
            b2={ai:ask -q --resume 'second claude prompt'}

            # 2. --new-session respawns fresh coprocess, then b4 reuses THAT warm process!
            b3={ai:ask -q --new-session 'fresh topic'}
            b4={ai:ask -q --resume 'follow up on fresh'}

            # 3. Native --no-tools and --inherit-config on separate keyed connections
            b_nt={ai:ask -q --profile cl_nt 'no tools check'}
            b_inh={ai:ask -q --profile cl_inh 'inherit config check'}

            # 4. --turn uses turn.schema.json on its own keyed connection + result fence parse
            t1={ai:ask -q --turn 'draft a pipeline'}

            # 5. External --session resume launches ONCE with --resume ext-cl-77 and reuses on Turn 2!
            e1={ai:ask -q --session 'ext-cl-77' 'external 1'}
            e2={ai:ask -q --resume 'external 2' $e1}

            # 6. Error and denied_actions propagation
            err_ok='no'
            if (! ai:ask -q --resume 'ERR_TURN' $e2 >/dev/null) {
                err_ok='yes'
            }
            den_ok='no'
            if (! ai:ask -q --resume 'DENIED_TURN' $e2 >/dev/null) {
                den_ok='yes'
            }

            ai:transport-close --all

            :to json {{
                b1_sess: **{:get {{session, id}} $b1},
                b2_sess: **{:get {{session, id}} $b2},
                b3_sess: **{:get {{session, id}} $b3},
                b4_sess: **{:get {{session, id}} $b4},
                b1_sum: **{:get summary $b1},
                b2_sum: **{:get summary $b2},
                b_nt_sum: **{:get summary $b_nt},
                b_inh_sum: **{:get summary $b_inh},
                t1_src: **{:get {{draft_edit, source}} $t1},
                e1_sess: **{:get {{session, id}} $e1},
                e2_sess: **{:get {{session, id}} $e2},
                e1_sum: **{:get summary $e1},
                e2_sum: **{:get summary $e2},
                err_ok: $err_ok,
                den_ok: $den_ok,
            }}
            """,
            cwd=work,
            env=env,
        )
        assert res.returncode == 0, f"claude_stream_json failed: {res.stderr}\nstdout: {res.stdout}"
        assert "simulated claude stream error" in res.stderr, res.stderr
        assert "denied_actions" in res.stderr, res.stderr
        out = json.loads(res.stdout)

        assert out["b1_sess"] == out["b2_sess"], out
        assert "turn=1" in out["b1_sum"] and "turn=2" in out["b2_sum"], out
        assert out["b3_sess"] != out["b1_sess"] and out["b3_sess"] == out["b4_sess"], out
        assert "bare=True no_tools=True" in out["b_nt_sum"], out
        assert "bare=False no_tools=False" in out["b_inh_sum"], out
        assert out["t1_src"] == "ai:git status |> :get items", out
        assert out["e1_sess"] == "ext-cl-77" and out["e2_sess"] == "ext-cl-77", out
        assert "turn=1" in out["e1_sum"] and "turn=2" in out["e2_sum"], out
        assert out["err_ok"] == "yes" and out["den_ok"] == "yes", out

        boots = [json.loads(ln) for ln in log_file.read_text().splitlines() if ln.strip()]
        # Exactly 6 boots:
        # 1) ro initial (reused by b1+b2)
        # 2) ro --new-session (reused by b3+b4)
        # 3) no-tools (b_nt)
        # 4) inherit-config (b_inh)
        # 5) turn schema (t1)
        # 6) external --resume ext-cl-77 (reused by e1+e2+err+den!)
        assert len(boots) == 6, f"expected 6 boots across 11 turns, got {len(boots)}: {boots}"
        ext_boots = [b for b in boots if b["resume"] == "ext-cl-77"]
        assert len(ext_boots) == 1, ext_boots


def suite_transport_lifecycle(shell_bin: pathlib.Path) -> None:
    """Verify warm-transport UX, ai:transport status|restart|close, live state in
    ai:status & ai:config, transparent idle-crash recovery, actionable missing-socket
    diagnostics, and zero orphaned coprocesses/temp dirs on shell exit via sigexit."""
    import time as pytime

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-life-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        pid_log = tmp / "srv_pids.log"

        make_exe(
            mock_bin / "agy",
            f"""#!/usr/bin/env python3
import json, os, sys
with open({str(pid_log)!r}, "a", encoding="utf-8") as fh:
    fh.write(f"{{os.getpid()}}\\n")
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"protocolVersion": 1, "agentCapabilities": {{"loadSession": False}}}}}}), flush=True)
    elif m == "session/new":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"sessionId": f"s-{{os.getpid()}}"}}}}), flush=True)
    elif m == "session/prompt":
        sid = msg["params"]["sessionId"]
        payload = {{
            "schema_version": 1,
            "title": f"Life {{os.getpid()}}",
            "summary": f"pid={{os.getpid()}}",
            "kind": "review",
            "items": [{{"id": "1", "label": f"pid={{os.getpid()}}"}}],
        }}
        print(json.dumps({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": sid, "update": {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": json.dumps(payload)}}}}}}}}), flush=True)
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"stopReason": "end_turn"}}}}), flush=True)
""",
        )

        env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(sys.executable).parent])

        # 1. status/config live states, restart, close, idle crash auto-respawn, and unix hint
        res = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_warm {{{{provider: agy, transport: acp, policy: read-only}}}}
            ai:use agy_warm

            c_idle={{ai:config}}
            ifs='' {{ st_idle=`{{ai:status}} }}
            ifs='' {{ ts_idle=`{{ai:transport status}} }}

            b1={{ai:ask -q 'turn 1'}} || exit 1
            c_conn={{ai:config}}
            ifs='' {{ st_conn=`{{ai:status}} }}
            ifs='' {{ ts_conn=`{{ai:transport status}} }}

            # Restart resets the warm connection -> next turn spawns fresh PID
            ai:transport restart >[2]/dev/null
            c_after_rst={{ai:config}}
            b2={{ai:ask -q 'turn 2'}} || exit 1

            # Kill coprocess while idle between turns -> Turn 3 auto-respawns transparently!
            last_pid=`{{tail -n 1 '{pid_log}'}}
            kill $last_pid >[2]/dev/null
            python3 -c 'import time; time.sleep(0.15)'
            b3={{ai:ask -q 'turn 3 after idle crash'}} || exit 1

            # ai:transport close tears down cleanly
            ai:transport close --all
            c_closed={{ai:config}}

            # External unix socket unreachable gives actionable external-daemon hint (never silently falls back)
            unix_rc='ok'
            if (! ai:ask --provider custom --transport unix --protocol acp --socket '{tmp}/nope.sock' 'hi' >/dev/null) {{
                unix_rc='failed_cleanly'
            }}

            :to json {{{{
                idle_state: **{{:get {{{{connection, state}}}} $c_idle}},
                conn_state: **{{:get {{{{connection, state}}}} $c_conn}},
                rst_state: **{{:get {{{{connection, state}}}} $c_after_rst}},
                closed_state: **{{:get {{{{connection, state}}}} $c_closed}},
                st_idle: $st_idle,
                st_conn: $st_conn,
                ts_idle: $ts_idle,
                ts_conn: $ts_conn,
                b1_sum: **{{:get summary $b1}},
                b2_sum: **{{:get summary $b2}},
                b3_sum: **{{:get summary $b3}},
                unix_rc: $unix_rc,
            }}}}
            """,
            cwd=work,
            env=env,
        )
        assert res.returncode == 0, f"transport_lifecycle failed: {res.stderr}\nstdout: {res.stdout}"
        out = json.loads(res.stdout)
        assert out["idle_state"] == "idle", out
        assert out["conn_state"] == "connected", out
        assert out["rst_state"] == "idle", out
        assert out["closed_state"] == "idle", out
        assert "state=idle" in out["st_idle"] and "state=connected" in out["st_conn"], out
        assert "state=idle" in out["ts_idle"] and "state=connected" in out["ts_conn"], out
        assert out["b1_sum"] != out["b2_sum"], f"restart must respawn new PID: {out}"
        assert out["b2_sum"] != out["b3_sum"], f"idle crash must respawn new PID: {out}"
        assert out["unix_rc"] == "failed_cleanly", out
        assert "managed outside rcrs" in res.stderr, res.stderr

        # 2. Shell exit WITHOUT calling ai:transport-close must leave ZERO orphan processes or transport-* dirs
        pid_log.write_text("", encoding="utf-8")
        res_exit = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_warm {{provider: agy, transport: acp, policy: read-only}}
            ai:use agy_warm
            _b={ai:ask -q 'leave warm on exit'} || exit 1
            exit 0
            """,
            cwd=work,
            env=env,
        )
        assert res_exit.returncode == 0, res_exit.stderr
        pids = [int(ln.strip()) for ln in pid_log.read_text().splitlines() if ln.strip()]
        assert len(pids) == 1, pids
        # Allow brief teardown grace window then verify process is dead and no transport-* dirs linger
        dead = False
        for _ in range(30):
            try:
                os.kill(pids[0], 0)
                pytime.sleep(0.05)
            except ProcessLookupError:
                dead = True
                break
        assert dead, f"coprocess PID {pids[0]} leaked as orphan after shell exit!"
        store_dir = tmp / "store"
        leftover = [p.name for p in store_dir.glob("transport-*")]
        assert not leftover, f"temp transport dirs leaked after shell exit: {leftover}"


def suite_trace(shell_bin: pathlib.Path) -> None:
    """Verify --trace and RCRS_AI_TRACE=1 phase-timing instrumentation across
    headless, Codex app-server, ACP, Claude stream-json, and callable responders
    while keeping stdout / |> structured output untouched."""
    import re

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-trc-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()

        # 1. Mock headless custom command
        make_exe(
            mock_bin / "mock-headless",
            """#!/usr/bin/env python3
import json, sys, time
_ = sys.stdin.read()
time.sleep(0.02)
print(json.dumps({
    "schema_version": 1,
    "title": "Headless Trace",
    "summary": "headless ok",
    "kind": "review",
    "items": [{"id": "h1", "label": "headless-item"}],
}))
""",
        )

        # 2. Mock Codex app-server --stdio (with turn_ack, streamed tool call, 4 deltas)
        make_exe(
            mock_bin / "codex",
            """#!/usr/bin/env python3
import json, os, sys, time
assert sys.argv[1:3] == ["app-server", "--stdio"], sys.argv
turn_n = 0
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {})
    if m == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "mock-codex/1.0"}}), flush=True)
    elif m == "initialized":
        pass
    elif m == "thread/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": f"cdx-trc-{os.getpid()}"}}}), flush=True)
    elif m == "turn/start":
        turn_n += 1
        tid = params["threadId"]
        turn_id = f"trc-t{turn_n}"
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": turn_id, "status": "inProgress", "items": []}}}), flush=True)
        if turn_n == 1:
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "item/started",
                "params": {"threadId": tid, "turnId": turn_id, "item": {"id": "cmd-1", "type": "commandExecution", "command": "git status"}}
            }), flush=True)
            time.sleep(0.02)
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "item/completed",
                "params": {"threadId": tid, "turnId": turn_id, "item": {"id": "cmd-1", "type": "commandExecution", "command": "git status", "status": "completed"}}
            }), flush=True)
        bundle = {
            "schema_version": 1,
            "title": f"Codex Trace {turn_n}",
            "summary": f"codex turn {turn_n}",
            "kind": "review",
            "cwd": None, "created_at": None, "source": None, "script": None,
            "session": None, "provenance": None, "reply_to": None,
            "items": [{
                "id": f"c{turn_n}", "label": f"codex-item-{turn_n}",
                "group": None, "detail": None, "path": None, "path_b64": None,
                "line": None, "end_line": None, "action": None, "tags": None,
                "value_json": None, "decision": None,
            }],
        }
        body = json.dumps(bundle)
        parts = [body[i::4] for i in range(4)]
        # Split into 4 contiguous slices so concatenation reconstructs body
        step = max(1, len(body) // 4)
        chunks = [body[0:step], body[step:2*step], body[2*step:3*step], body[3*step:]]
        for ch in chunks:
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {"threadId": tid, "turnId": turn_id, "itemId": "m1", "delta": ch}
            }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "turn/completed",
            "params": {"threadId": tid, "turn": {"id": turn_id, "status": "completed", "items": []}}
        }), flush=True)
""",
        )

        # 3. Mock ACP stdio server (with tool_call + tool_call_update + 3 chunks)
        make_exe(
            mock_bin / "agy",
            """#!/usr/bin/env python3
import json, os, sys, time
assert sys.argv[1:] == ["acp"], sys.argv
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {})
    if m == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": False}}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": f"acp-trc-{os.getpid()}"}}), flush=True)
    elif m == "session/prompt":
        sid = params["sessionId"]
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": sid, "update": {"sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "Read Cargo.toml", "status": "in_progress"}}
        }), flush=True)
        time.sleep(0.02)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": sid, "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "status": "completed"}}
        }), flush=True)
        bundle = {
            "schema_version": 1,
            "title": "ACP Trace",
            "summary": "acp ok",
            "kind": "review",
            "items": [{"id": "a1", "label": "acp-item"}],
        }
        body = json.dumps(bundle)
        step = max(1, len(body) // 3)
        for ch in (body[:step], body[step:2*step], body[2*step:]):
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": ch}}}
            }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}}), flush=True)
""",
        )

        # 4. Mock Claude stream-json coprocess (with tool_use + tool_result + 2 stream_event deltas)
        make_exe(
            mock_bin / "claude",
            """#!/usr/bin/env python3
import json, os, sys, time
sid = f"cl-trc-{os.getpid()}"
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    assert msg.get("type") == "user", msg
    print(json.dumps({"type": "system", "subtype": "init", "session_id": sid}), flush=True)
    print(json.dumps({
        "type": "assistant",
        "message": {"role": "assistant", "content": [{"type": "tool_use", "id": "tu-1", "name": "Read", "input": {"file_path": "src/main.rs"}}]}
    }), flush=True)
    time.sleep(0.02)
    print(json.dumps({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tu-1", "content": "fn main() {}"}]}
    }), flush=True)
    print(json.dumps({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "part1"}}}), flush=True)
    print(json.dumps({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "part2"}}}), flush=True)
    bundle = {
        "schema_version": 1,
        "title": "Claude Trace",
        "summary": "claude ok",
        "kind": "review",
        "items": [{"id": "cl1", "label": "claude-item"}],
    }
    print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "session_id": sid, "structured_output": bundle}), flush=True)
""",
        )

        env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(sys.executable).parent])

        # A. Headless: --trace, RCRS_AI_TRACE=1, and off (RCRS_AI_TRACE=0 / unset)
        res_h_flag = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define h_prof {{{{provider: custom, transport: headless, cmd: '{mock_bin}/mock-headless'}}}}
            b={{ai:ask -q --trace --profile h_prof 'headless flag test'}}
            items={{:get items $b}}
            cnt={{:count $items}}
            :to json {{{{title: **{{:get title $b}}, count: $cnt}}}}
            """,
            cwd=work,
            env=env,
        )
        assert res_h_flag.returncode == 0, f"headless --trace failed: {res_h_flag.stderr}"
        assert json.loads(res_h_flag.stdout) == {"title": "Headless Trace", "count": 1}
        assert "ai:trace [custom/headless]" in res_h_flag.stderr, res_h_flag.stderr
        assert re.search(r"total=\d+ms", res_h_flag.stderr), res_h_flag.stderr
        assert re.search(r"exec=\d+ms", res_h_flag.stderr), res_h_flag.stderr
        assert re.search(r"finalize=\d+ms", res_h_flag.stderr), res_h_flag.stderr
        assert re.search(r"save=\d+ms", res_h_flag.stderr), res_h_flag.stderr

        env_tr = dict(env, RCRS_AI_TRACE="1")
        res_h_env = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define h_prof {{{{provider: custom, transport: headless, cmd: '{mock_bin}/mock-headless'}}}}
            b={{ai:ask -q --profile h_prof 'headless env test'}}
            :to json {{{{title: **{{:get title $b}}}}}}
            """,
            cwd=work,
            env=env_tr,
        )
        assert res_h_env.returncode == 0, f"headless RCRS_AI_TRACE=1 failed: {res_h_env.stderr}"
        assert json.loads(res_h_env.stdout) == {"title": "Headless Trace"}
        assert "ai:trace [custom/headless]" in res_h_env.stderr, res_h_env.stderr

        res_h_off = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define h_prof {{{{provider: custom, transport: headless, cmd: '{mock_bin}/mock-headless'}}}}
            b={{ai:ask -q --profile h_prof 'headless quiet test'}}
            :to json {{{{title: **{{:get title $b}}}}}}
            """,
            cwd=work,
            env=dict(env, RCRS_AI_TRACE="0"),
        )
        assert res_h_off.returncode == 0, res_h_off.stderr
        assert "ai:trace" not in res_h_off.stderr, f"unexpected trace when disabled: {res_h_off.stderr}"

        # B. Codex app-server: cold Turn 1 (--trace) + warm reused Turn 2 (RCRS_AI_TRACE=1)
        res_cdx = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define cdx_w {{provider: codex, transport: stdio, policy: read-only}}
            ai:use cdx_w
            b1={ai:ask -q --trace 'turn 1'}
            echo '---SPLIT---' >[1=2]
            RCRS_AI_TRACE=1 b2={ai:ask -q --resume 'turn 2'}
            ai:transport-close --all
            :to json {{
                t1: **{:get title $b1},
                t2: **{:get title $b2},
            }}
            """,
            cwd=work,
            env=env,
        )
        assert res_cdx.returncode == 0, f"codex trace failed: {res_cdx.stderr}\nstdout: {res_cdx.stdout}"
        assert json.loads(res_cdx.stdout) == {"t1": "Codex Trace 1", "t2": "Codex Trace 2"}
        tr1, tr2 = res_cdx.stderr.split("---SPLIT---", 1)
        assert "ai:trace [codex/stdio codex-app-server]" in tr1, tr1
        assert re.search(r"ensure_conn=\d+ms \(spawn\)", tr1), tr1
        assert re.search(r"connect=\d+ms", tr1) and "(cached)" not in tr1, tr1
        assert re.search(r"ensure_session=\d+ms", tr1), tr1
        assert re.search(r"turn_ack=\d+ms", tr1), tr1
        assert re.search(r"first_event=\d+ms", tr1), tr1
        assert re.search(r"turn_complete=\d+ms", tr1), tr1
        assert "deltas=4" in tr1, tr1
        assert "tool[1]" in tr1 and "git status" in tr1 and re.search(r"@\d+ms\s+dur=\d+ms", tr1), tr1
        assert re.search(r"finalize=\d+ms\s+save=\d+ms", tr1), tr1

        assert "ai:trace [codex/stdio codex-app-server]" in tr2, tr2
        assert re.search(r"ensure_conn=\d+ms \(reused\)", tr2), tr2
        assert "connect=0ms (cached)" in tr2, tr2
        assert "deltas=4" in tr2, tr2

        # C. ACP stdio: tool_call + tool_call_update + 3 chunks
        res_acp = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define acp_w {{provider: agy, transport: acp, policy: read-only}}
            b={ai:ask -q --trace --profile acp_w 'acp trace turn'}
            ai:transport-close --all
            :to json {{title: **{:get title $b}}}
            """,
            cwd=work,
            env=env,
        )
        assert res_acp.returncode == 0, f"acp trace failed: {res_acp.stderr}\nstdout: {res_acp.stdout}"
        assert json.loads(res_acp.stdout) == {"title": "ACP Trace"}
        assert "ai:trace [agy/stdio acp]" in res_acp.stderr, res_acp.stderr
        assert re.search(r"ensure_conn=\d+ms \(spawn\)", res_acp.stderr), res_acp.stderr
        assert re.search(r"connect=\d+ms", res_acp.stderr), res_acp.stderr
        assert re.search(r"ensure_session=\d+ms", res_acp.stderr), res_acp.stderr
        assert "turn_ack=n/a" in res_acp.stderr, res_acp.stderr
        assert re.search(r"first_event=\d+ms", res_acp.stderr), res_acp.stderr
        assert re.search(r"turn_complete=\d+ms", res_acp.stderr), res_acp.stderr
        assert "deltas=3" in res_acp.stderr, res_acp.stderr
        assert "tool[1]" in res_acp.stderr and "Read Cargo.toml" in res_acp.stderr, res_acp.stderr
        assert re.search(r"finalize=\d+ms\s+save=\d+ms", res_acp.stderr), res_acp.stderr

        # D. Claude stream-json: tool_use + tool_result + 2 stream_event deltas
        res_cl = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define cl_w {{provider: claude, transport: stdio, policy: read-only}}
            b={ai:ask -q --trace --profile cl_w 'claude trace turn'}
            ai:transport-close --all
            :to json {{title: **{:get title $b}}}
            """,
            cwd=work,
            env=env,
        )
        assert res_cl.returncode == 0, f"claude trace failed: {res_cl.stderr}\nstdout: {res_cl.stdout}"
        assert json.loads(res_cl.stdout) == {"title": "Claude Trace"}
        assert "ai:trace [claude/stdio claude-stream-json]" in res_cl.stderr, res_cl.stderr
        assert re.search(r"ensure_conn=\d+ms \(spawn\)", res_cl.stderr), res_cl.stderr
        assert re.search(r"connect=\d+ms", res_cl.stderr), res_cl.stderr
        assert re.search(r"ensure_session=\d+ms", res_cl.stderr), res_cl.stderr
        assert "turn_ack=n/a" in res_cl.stderr, res_cl.stderr
        assert re.search(r"first_event=\d+ms", res_cl.stderr), res_cl.stderr
        assert re.search(r"turn_complete=\d+ms", res_cl.stderr), res_cl.stderr
        assert "deltas=2" in res_cl.stderr, res_cl.stderr
        assert "tool[1]" in res_cl.stderr and "Read(src/main.rs)" in res_cl.stderr, res_cl.stderr
        assert re.search(r"finalize=\d+ms\s+save=\d+ms", res_cl.stderr), res_cl.stderr

        # E. Callable responder + |> pipeline purity (bundle and --turn)
        res_fn = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            fn fake_resp {
                one={:to-integer 1}
                yield {{schema_version: $one, title: 'Fn Trace', summary: 'ok', kind: 'review', items: {{{{id: '1', label: 'x'}}}}}}
            }
            r={:ref fake_resp}
            ai:ask -q --trace --provider custom --responder $r 'callable test' |> :get title |> :to json
            """,
            cwd=work,
            env=env,
        )
        assert res_fn.returncode == 0, f"callable trace failed: {res_fn.stderr}"
        assert json.loads(res_fn.stdout) == "Fn Trace"
        assert "ai:trace [custom/responder]" in res_fn.stderr, res_fn.stderr
        assert re.search(r"responder=\d+ms\s+finalize=\d+ms\s+save=\d+ms", res_fn.stderr), res_fn.stderr

        res_turn = run_rcrs(
            shell_bin,
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            fn fake_turn {
                one={:to-integer 1}
                yield {{schema_version: $one, comment: 'Turn ok', draft_edit: {{base_revision: $one, source: 'echo hi'}}}}
            }
            r={:ref fake_turn}
            ai:ask -q --turn --trace --provider custom --responder $r 'turn test' |> :get comment |> :to json
            """,
            cwd=work,
            env=env,
        )
        assert res_turn.returncode == 0, f"turn trace failed: {res_turn.stderr}"
        assert json.loads(res_turn.stdout) == "Turn ok"
        assert "ai:trace [custom/responder]" in res_turn.stderr, res_turn.stderr
        assert re.search(r"responder=\d+ms\s+finalize=\d+ms\s+save=\d+ms", res_turn.stderr), res_turn.stderr


def suite_warm_turn_optimization(shell_bin: pathlib.Path) -> None:
    """Verify Ring 2 warm-turn optimizations (rcrs-4el.2):
    (1) Bridge delta aggregation for Codex item/agentMessage/delta and ACP
        agent_message_chunk into aggregated_text + delta_count without bloating
        events, with opt-out via aggregate_deltas=false and non-delta event
        preservation;
    (2) Ping-less warm hot path (zero pre-turn transport-ping python3 spawns),
        while preserving explicit status checks, transparent idle-crash recovery
        (including bridge SIGKILL), and fail-closed mid-turn crash handling."""
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-opt-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()
        py_log = tmp / "py_calls.log"
        real_py = sys.executable

        # Lightweight python3 wrapper to count exact bridge client spawns on warm turns.
        make_exe(
            mock_bin / "python3",
            f"""#!/bin/sh
case "$*" in
  *bridge.py*client*) printf 'client\\n' >> '{py_log}' ;;
esac
exec '{real_py}' "$@"
""",
        )

        # 1. Mock Codex server emitting 400 item/agentMessage/delta frames + non-delta item/started.
        codex_pids = tmp / "codex_pids.log"
        make_exe(
            mock_bin / "codex",
            f"""#!/usr/bin/env python3
import json, os, sys
with open({str(codex_pids)!r}, "a", encoding="utf-8") as fh:
    fh.write(f"{{os.getpid()}}\\n")
turn_n = 0
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {{}})
    if m == "initialize":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"userAgent": "mock-codex"}}}}), flush=True)
    elif m == "initialized":
        pass
    elif m == "thread/start":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"thread": {{"id": f"th-{{os.getpid()}}"}}}}}}), flush=True)
    elif m == "turn/start":
        turn_n += 1
        tid = params["threadId"]
        turn_id = f"turn-{{turn_n}}"
        prompt_text = params["input"][0]["text"]
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"turn": {{"id": turn_id, "status": "inProgress", "items": []}}}}}}), flush=True)
        if "MID_CRASH" in prompt_text:
            sys.exit(0)
        # Non-delta event must stay in events
        print(json.dumps({{
            "jsonrpc": "2.0",
            "method": "item/started",
            "params": {{"threadId": tid, "turnId": turn_id, "item": {{"id": "c1", "type": "commandExecution", "command": "git status"}}}}
        }}), flush=True)
        bundle = {{
            "schema_version": 1,
            "title": f"Codex 400d {{turn_n}}",
            "summary": f"pid={{os.getpid()}} turn={{turn_n}} " + ("a" * 350),
            "kind": "review",
            "cwd": None, "created_at": None, "source": None, "script": None,
            "session": None, "provenance": None, "reply_to": None,
            "items": [{{
                "id": "1", "label": f"pid={{os.getpid()}}", "group": None, "detail": None,
                "path": None, "path_b64": None, "line": None, "end_line": None,
                "action": None, "tags": None, "value_json": None, "decision": None
            }}],
        }}
        txt = json.dumps(bundle)
        # Split into exactly 400 delta frames
        parts = [txt[i] for i in range(399)] + [txt[399:]]
        assert len(parts) == 400
        for part in parts:
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {{"threadId": tid, "turnId": turn_id, "itemId": "m1", "delta": part}}
            }}), flush=True)
        if "WITH_COMPLETED" in prompt_text:
            completed_bundle = dict(bundle)
            completed_bundle["title"] = "Completed Wins"
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "item/completed",
                "params": {{"threadId": tid, "turnId": turn_id, "item": {{"id": "m1", "type": "agentMessage", "text": json.dumps(completed_bundle)}}}}
            }}), flush=True)
        print(json.dumps({{
            "jsonrpc": "2.0",
            "method": "turn/completed",
            "params": {{"threadId": tid, "turn": {{"id": turn_id, "status": "completed", "items": []}}}}
        }}), flush=True)
""",
        )

        # 2. Mock ACP server emitting 400 agent_message_chunk + 5 agent_thought_chunk + 1 tool_call.
        acp_pids = tmp / "acp_pids.log"
        make_exe(
            mock_bin / "agy",
            f"""#!/usr/bin/env python3
import json, os, sys
with open({str(acp_pids)!r}, "a", encoding="utf-8") as fh:
    fh.write(f"{{os.getpid()}}\\n")
turn_n = 0
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {{}})
    if m == "initialize":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"protocolVersion": 1, "agentCapabilities": {{"loadSession": False}}}}}}), flush=True)
    elif m == "session/new":
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"sessionId": f"acp-{{os.getpid()}}"}}}}), flush=True)
    elif m == "session/prompt":
        turn_n += 1
        sid = params["sessionId"]
        prompt_text = params["prompt"][0]["text"]
        if "MID_CRASH" in prompt_text:
            sys.exit(0)
        # Emit 5 thought chunks (must not pollute aggregated_text, delta_count, or events)
        for ti in range(5):
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": sid,
                    "update": {{
                        "sessionUpdate": "agent_thought_chunk",
                        "content": {{"type": "text", "text": f"THOUGHT-{{ti}} {{{{"}}
                    }}
                }}
            }}), flush=True)
        # Emit 1 tool_call event (must remain in events!)
        print(json.dumps({{
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {{
                "sessionId": sid,
                "update": {{
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-1",
                    "title": "Read README.md",
                    "status": "completed"
                }}
            }}
        }}), flush=True)
        bundle = {{
            "schema_version": 1,
            "title": f"ACP 400d {{turn_n}}",
            "summary": f"pid={{os.getpid()}} turn={{turn_n}} " + ("b" * 350),
            "kind": "review",
            "items": [{{"id": "1", "label": f"pid={{os.getpid()}}"}}],
        }}
        txt = json.dumps(bundle)
        parts = [txt[i] for i in range(399)] + [txt[399:]]
        assert len(parts) == 400
        for idx, part in enumerate(parts):
            # Mix dict and list content shapes to verify full ACP spec coverage
            content = [{{"type": "text", "text": part}}] if (idx % 2 == 1) else {{"type": "text", "text": part}}
            print(json.dumps({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": sid,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": content
                    }}
                }}
            }}), flush=True)
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"stopReason": "end_turn"}}}}), flush=True)
""",
        )

        env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(real_py).parent])

        # A. Direct bridge delta aggregation checks (Codex + opt-out + ACP)
        res_agg = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            bfalse={{:to-boolean false}}
            btrue={{:to-boolean true}}

            # Codex direct stream: default aggregation vs aggregate_deltas=false
            ai:transport-connect --key cdx_direct --protocol codex-app-server --cmd '{mock_bin}/codex'
            _={{ai:transport-rpc --key cdx_direct 'initialize' {{{{clientInfo: {{{{name: 'rcrs'}}}}}}}}}}
            ai:transport-notify --key cdx_direct 'initialized'
            th={{ai:transport-rpc --key cdx_direct 'thread/start' {{{{cwd: '{work}'}}}}}}
            tid={{:get {{{{result, thread, id}}}} $th}}

            rid1={{:to-integer 101}}
            r_agg={{ai:transport-stream --key cdx_direct {{{{
                message: {{{{jsonrpc: '2.0', id: $rid1, method: 'turn/start', params: {{{{threadId: $tid, input: {{{{ {{{{type: 'text', text: 'agg'}}}} }}}} }}}} }}}},
                expect_id: $rid1,
                stop_on_id_response: $bfalse,
                stop_methods: {{{{'turn/completed'}}}},
            }}}}}}
            cdx_agg_dc={{:get delta_count 'missing' $r_agg}}
            cdx_agg_txt={{:get aggregated_text '' $r_agg}}
            cdx_agg_evs={{:get events {{{{}}}} $r_agg}}
            cdx_agg_evc={{:count $cdx_agg_evs}}

            rid2={{:to-integer 102}}
            r_raw={{ai:transport-stream --key cdx_direct {{{{
                message: {{{{jsonrpc: '2.0', id: $rid2, method: 'turn/start', params: {{{{threadId: $tid, input: {{{{ {{{{type: 'text', text: 'raw'}}}} }}}} }}}} }}}},
                expect_id: $rid2,
                stop_on_id_response: $bfalse,
                stop_methods: {{{{'turn/completed'}}}},
                aggregate_deltas: $bfalse,
            }}}}}}
            cdx_raw_dc={{:get delta_count 'missing' $r_raw}}
            cdx_raw_txt={{:get aggregated_text '' $r_raw}}
            cdx_raw_evs={{:get events {{{{}}}} $r_raw}}
            cdx_raw_evc={{:count $cdx_raw_evs}}

            # ACP direct stream: 400 agent_message_chunk + 5 thought chunks + 1 tool_call
            ai:transport-connect --key acp_direct --protocol acp --cmd '{mock_bin}/agy' 'acp'
            _={{ai:transport-rpc --key acp_direct 'initialize' {{{{protocolVersion: 1}}}}}}
            sn={{ai:transport-rpc --key acp_direct 'session/new' {{{{cwd: '{work}', mcpServers: {{{{}}}}}}}}}}
            sid={{:get {{{{result, sessionId}}}} $sn}}

            rid3={{:to-integer 103}}
            r_acp={{ai:transport-stream --key acp_direct {{{{
                message: {{{{jsonrpc: '2.0', id: $rid3, method: 'session/prompt', params: {{{{sessionId: $sid, prompt: {{{{ {{{{type: 'text', text: 'acp agg'}}}} }}}} }}}} }}}},
                expect_id: $rid3,
                stop_on_id_response: $btrue,
            }}}}}}
            acp_agg_dc={{:get delta_count 'missing' $r_acp}}
            acp_agg_txt={{:get aggregated_text '' $r_acp}}
            acp_agg_evs={{:get events {{{{}}}} $r_acp}}
            acp_agg_evc={{:count $acp_agg_evs}}

            ai:transport-close --all
            :to json {{{{
                cdx_agg_dc: $cdx_agg_dc,
                cdx_agg_txt: $cdx_agg_txt,
                cdx_agg_evc: $cdx_agg_evc,
                cdx_raw_dc: $cdx_raw_dc,
                cdx_raw_txt: $cdx_raw_txt,
                cdx_raw_evc: $cdx_raw_evc,
                acp_agg_dc: $acp_agg_dc,
                acp_agg_txt: $acp_agg_txt,
                acp_agg_evc: $acp_agg_evc,
            }}}}
            """,
            cwd=work,
            env=env,
        )
        assert res_agg.returncode == 0, f"delta aggregation check failed: {res_agg.stderr}\nstdout: {res_agg.stdout}"
        agg = json.loads(res_agg.stdout)
        assert agg["cdx_agg_dc"] == 400, agg
        assert agg["cdx_agg_evc"] == 1, f"expected only 1 non-delta event in codex events, got {agg['cdx_agg_evc']}"
        assert json.loads(agg["cdx_agg_txt"])["title"] == "Codex 400d 1", agg
        assert agg["cdx_raw_dc"] == 0 and agg["cdx_raw_txt"] == "", agg
        assert agg["cdx_raw_evc"] == 401, f"expected 401 raw events with aggregate_deltas=false, got {agg['cdx_raw_evc']}"
        assert agg["acp_agg_dc"] == 400, agg
        assert agg["acp_agg_evc"] == 1, f"expected only 1 non-delta tool_call event in acp events, got {agg['acp_agg_evc']}"
        assert "THOUGHT-" not in agg["acp_agg_txt"], agg["acp_agg_txt"]
        assert json.loads(agg["acp_agg_txt"])["title"] == "ACP 400d 1", agg

        # B. Ping-less warm hot path + 400-delta end-to-end ai:ask + idle-crash & bridge-SIGKILL recovery + mid-turn crash
        py_log.write_text("", encoding="utf-8")
        res_hot = run_rcrs(
            shell_bin,
            f"""
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define cdx_w {{{{provider: codex, transport: stdio, policy: read-only}}}}
            ai:define acp_w {{{{provider: agy, transport: acp, policy: read-only}}}}
            ai:use cdx_w

            # Cold Codex turn
            c1={{ai:ask -q 'cold codex'}} || exit 1
            # Reset python3 client log before warm turn 2
            printf '' > '{py_log}'
            c2={{ai:ask -q --resume 'warm codex'}} || exit 1
            cdx_warm_clients=`{{wc -l < '{py_log}' | tr -d ' '}}
            c3={{ai:ask -q --resume 'WITH_COMPLETED'}} || exit 1

            # Cold + warm ACP turn
            a1={{ai:ask -q --profile acp_w 'cold acp'}} || exit 1
            printf '' > '{py_log}'
            a2={{ai:ask -q --profile acp_w --resume 'warm acp' $a1}} || exit 1
            acp_warm_clients=`{{wc -l < '{py_log}' | tr -d ' '}}

            # Explicit status check still pings and reports connected
            cfg_live={{ai:config}}

            # Idle crash of coprocess -> transparent respawn on next turn
            last_cdx=`{{tail -n 1 '{codex_pids}'}}
            kill $last_cdx >[2]/dev/null
            python3 -c 'import time; time.sleep(0.15)'
            c4={{ai:ask -q 'after idle coprocess crash'}} || exit 1

            # Idle SIGKILL of bridge.py process itself -> transparent respawn on next turn!
            for (_af in '{tmp}'/store/transport-*/bridge.alive) {{
                if (test -f $_af) {{
                    _bpid=`{{cat $_af}}
                    kill -9 $_bpid >[2]/dev/null
                }}
            }}
            python3 -c 'import time; time.sleep(0.05)'
            c5={{ai:ask -q 'after bridge sigkill'}} || exit 1

            # Mid-turn crash must FAIL cleanly (no silent retry!) and next turn recovers
            mid_rc='ok'
            if (! ai:ask -q --resume 'MID_CRASH' >/dev/null) {{
                mid_rc='failed_cleanly'
            }}
            c6={{ai:ask -q 'after mid crash'}} || exit 1

            ai:transport-close --all
            c1_items={{:get items $c1}}
            c1_first={{:first $c1_items}}
            c4_items={{:get items $c4}}
            c4_first={{:first $c4_items}}
            c5_items={{:get items $c5}}
            c5_first={{:first $c5_items}}
            :to json {{{{
                c2_title: **{{:get title $c2}},
                c3_title: **{{:get title $c3}},
                a2_title: **{{:get title $a2}},
                cdx_warm_clients: $cdx_warm_clients,
                acp_warm_clients: $acp_warm_clients,
                live_state: **{{:get {{{{connection, state}}}} $cfg_live}},
                c1_lbl: **{{:get label $c1_first}},
                c4_lbl: **{{:get label $c4_first}},
                c5_lbl: **{{:get label $c5_first}},
                mid_rc: $mid_rc,
                c6_title: **{{:get title $c6}},
            }}}}
            """,
            cwd=work,
            env=env,
        )
        assert res_hot.returncode == 0, f"hot path / recovery check failed: {res_hot.stderr}\nstdout: {res_hot.stdout}"
        hot = json.loads(res_hot.stdout)
        assert hot["c2_title"] == "Codex 400d 2", hot
        assert hot["c3_title"] == "Completed Wins", hot
        assert hot["a2_title"] == "ACP 400d 2", hot
        assert hot["cdx_warm_clients"] == "1", f"expected exactly 1 bridge client spawn (no pre-turn ping) on warm Codex turn, got {hot['cdx_warm_clients']}"
        assert hot["acp_warm_clients"] == "1", f"expected exactly 1 bridge client spawn (no pre-turn ping) on warm ACP turn, got {hot['acp_warm_clients']}"
        assert hot["live_state"] == "connected", hot
        assert hot["c4_lbl"] != hot["c1_lbl"], f"idle crash must respawn fresh coprocess: {hot}"
        assert hot["c5_lbl"] != hot["c4_lbl"], f"bridge SIGKILL must respawn fresh coprocess: {hot}"
        assert hot["mid_rc"] == "failed_cleanly", hot
        assert hot["c6_title"] == "Codex 400d 1", hot


def suite_streaming_progress(shell_bin: pathlib.Path) -> None:
    """Verify live updating TTY stderr progress indicator during streaming turns
    across Codex app-server, ACP, and Claude stream-json: shows active tool calls,
    streaming chunk counts, and elapsed seconds; erases cleanly before returning
    structured data; auto-enables on TTY unless -q/--quiet or RCRS_AI_PROGRESS=0;
    can be forced via RCRS_AI_PROGRESS=1 without corrupting stdout or |>."""
    import pty
    import re
    import select as pyselect

    def run_rcrs_raw(
        script: str,
        *,
        cwd: pathlib.Path,
        env: dict[str, str],
    ) -> tuple[int, str, str]:
        cp = subprocess.run(
            [str(shell_bin), "--clean", "-c", script],
            cwd=str(cwd),
            env=env,
            capture_output=True,
        )
        return (
            cp.returncode,
            cp.stdout.decode("utf-8", errors="replace"),
            cp.stderr.decode("utf-8", errors="replace"),
        )

    def run_rcrs_pty_stderr(
        script: str,
        *,
        cwd: pathlib.Path,
        env: dict[str, str],
    ) -> tuple[int, str, str]:
        master_fd, slave_fd = pty.openpty()
        proc = subprocess.Popen(
            [str(shell_bin), "--clean", "-c", script],
            cwd=str(cwd),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=slave_fd,
            close_fds=True,
        )
        os.close(slave_fd)
        err_chunks: list[bytes] = []
        os.set_blocking(master_fd, False)
        try:
            while True:
                rlist, _, _ = pyselect.select([master_fd], [], [], 0.05)
                if rlist:
                    try:
                        data = os.read(master_fd, 65536)
                        if data:
                            err_chunks.append(data)
                        else:
                            break
                    except OSError:
                        break
                elif proc.poll() is not None:
                    while True:
                        r2, _, _ = pyselect.select([master_fd], [], [], 0.02)
                        if not r2:
                            break
                        try:
                            data = os.read(master_fd, 65536)
                            if not data:
                                break
                            err_chunks.append(data)
                        except OSError:
                            break
                    break
            stdout_bytes = proc.stdout.read() if proc.stdout is not None else b""
            rc = proc.wait(timeout=10.0)
        finally:
            os.close(master_fd)
            if proc.stdout is not None:
                proc.stdout.close()
        return rc, stdout_bytes.decode("utf-8", errors="replace"), b"".join(err_chunks).decode("utf-8", errors="replace")

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="rcrs-prog-") as td:
        tmp = pathlib.Path(td)
        (tmp / "home").mkdir()
        (tmp / "xdg").mkdir()
        work = tmp / "work"
        work.mkdir()
        mock_bin = tmp / "bin"
        mock_bin.mkdir()

        # 1. Mock Codex app-server --stdio emitting commandExecution tool call + 3 deltas
        make_exe(
            mock_bin / "codex",
            """#!/usr/bin/env python3
import json, sys, time
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {})
    if m == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "mock-codex/1.0"}}), flush=True)
    elif m == "initialized":
        pass
    elif m == "thread/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": "cdx-prog-1"}}}), flush=True)
    elif m == "turn/start":
        tid = params["threadId"]
        prompt = params["input"][0]["text"]
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": "t1", "status": "inProgress", "items": []}}}), flush=True)
        cmd = ["zsh", "-lc", "git status\\n\\x1b[31mINJECT"] if "ANSI_TOOL" in prompt else ["zsh", "-lc", "git status"]
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "item/started",
            "params": {"threadId": tid, "turnId": "t1", "item": {"id": "cmd-1", "type": "commandExecution", "command": cmd}},
        }), flush=True)
        time.sleep(0.02)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "item/completed",
            "params": {"threadId": tid, "turnId": "t1", "item": {"id": "cmd-1", "type": "commandExecution", "command": cmd}},
        }), flush=True)
        bundle = {
            "schema_version": 1,
            "title": "Codex Progress",
            "summary": "codex progress ok",
            "kind": "review",
            "cwd": None,
            "created_at": None,
            "source": None,
            "script": None,
            "session": None,
            "provenance": None,
            "reply_to": None,
            "items": [{
                "id": "1",
                "label": "codex-item",
                "group": None,
                "detail": None,
                "path": None,
                "path_b64": None,
                "line": None,
                "end_line": None,
                "action": None,
                "tags": None,
                "value_json": None,
                "decision": None,
            }],
        }
        txt = json.dumps(bundle)
        n = len(txt) // 3
        for part in (txt[:n], txt[n : 2 * n], txt[2 * n :]):
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {"threadId": tid, "turnId": "t1", "itemId": "m1", "delta": part},
            }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "turn/completed",
            "params": {"threadId": tid, "turn": {"id": "t1", "status": "completed", "items": []}},
        }), flush=True)
""",
        )

        # 2. Mock ACP server (`agy acp`) emitting tool_call + tool_call_update + 4 agent_message_chunk
        make_exe(
            mock_bin / "agy",
            """#!/usr/bin/env python3
import json, sys, time
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {})
    if m == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": False}}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "acp-prog-1"}}), flush=True)
    elif m == "session/prompt":
        sid = params["sessionId"]
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": sid, "update": {"sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "git status", "kind": "execute", "status": "in_progress"}},
        }), flush=True)
        time.sleep(0.02)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": sid, "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "status": "completed"}},
        }), flush=True)
        bundle = {
            "schema_version": 1,
            "title": "ACP Progress",
            "summary": "acp progress ok",
            "kind": "review",
            "items": [{"id": "1", "label": "acp-item"}],
        }
        txt = json.dumps(bundle)
        step = max(1, len(txt) // 4)
        parts = [txt[0:step], txt[step : 2 * step], txt[2 * step : 3 * step], txt[3 * step :]]
        for part in parts:
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": part}}},
            }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}}), flush=True)
""",
        )

        # 3. Mock Claude stream-json emitting tool_use + tool_result + 2 stream text_delta + result
        make_exe(
            mock_bin / "claude",
            """#!/usr/bin/env python3
import json, sys, time
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    assert msg.get("type") == "user", msg
    print(json.dumps({"type": "system", "subtype": "init", "session_id": "cl-prog-1"}), flush=True)
    print(json.dumps({
        "type": "assistant",
        "message": {"role": "assistant", "content": [{"type": "tool_use", "id": "tu-1", "name": "Bash", "input": {"command": "git status"}}]},
    }), flush=True)
    time.sleep(0.02)
    print(json.dumps({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tu-1", "content": "clean"}]},
    }), flush=True)
    for part in ("part1", "part2"):
        print(json.dumps({
            "type": "stream_event",
            "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": part}},
        }), flush=True)
    bundle = {
        "schema_version": 1,
        "title": "Claude Progress",
        "summary": "claude progress ok",
        "kind": "review",
        "items": [{"id": "1", "label": "cl-item"}],
    }
    print(json.dumps({
        "type": "result",
        "subtype": "success",
        "is_error": False,
        "session_id": "cl-prog-1",
        "structured_output": bundle,
    }), flush=True)
""",
        )

        env = base_env(shell_bin, tmp, extra_path=[mock_bin, pathlib.Path(sys.executable).parent])
        env_force = dict(env, RCRS_AI_PROGRESS="1")

        # A. Codex app-server with RCRS_AI_PROGRESS=1
        rc_cdx, out_cdx, err_cdx = run_rcrs_raw(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define cdx_w {{provider: codex, model: 'gpt-5', transport: stdio, policy: read-only}}
            ai:use cdx_w
            title={ai:ask 'check status' |> :get title}
            ai:transport-close --all
            :to json $title
            """,
            cwd=work,
            env=env_force,
        )
        assert rc_cdx == 0, f"codex progress failed: {err_cdx}"
        assert json.loads(out_cdx) == "Codex Progress", out_cdx
        assert "ai [codex/gpt-5]" in err_cdx, repr(err_cdx)
        assert "tool: git status" in err_cdx, repr(err_cdx)
        assert "streaming (1 tool, 3 chunks," in err_cdx, repr(err_cdx)
        assert re.search(r"\d+\.\ds\)", err_cdx), repr(err_cdx)
        # Progress line must stay single-line (no newlines) and be erased cleanly (\r\x1b[2K) before ai:summary
        summary_idx = err_cdx.find("Codex Progress")
        assert summary_idx > 0, repr(err_cdx)
        prog_prefix = err_cdx[:summary_idx]
        assert "\n" not in prog_prefix, f"progress must stay on a single line: {prog_prefix!r}"
        assert prog_prefix.endswith("\r\x1b[2K"), repr(prog_prefix)

        # B. Control/ANSI sanitization in tool command display
        rc_ansi, out_ansi, err_ansi = run_rcrs_raw(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define cdx_w {{provider: codex, model: 'gpt-5', transport: stdio, policy: read-only}}
            ai:use cdx_w
            _b={ai:ask 'ANSI_TOOL'}
            ai:transport-close --all
            :to json **{:get title $_b}
            """,
            cwd=work,
            env=env_force,
        )
        assert rc_ansi == 0, err_ansi
        assert json.loads(out_ansi) == "Codex Progress", out_ansi
        assert "\x1b[31m" not in err_ansi, f"raw ANSI escape leaked: {err_ansi!r}"
        assert "tool: git status INJECT" in err_ansi, repr(err_ansi)
        ansi_sum_idx = err_ansi.find("Codex Progress")
        assert ansi_sum_idx > 0 and "\n" not in err_ansi[:ansi_sum_idx], repr(err_ansi[:ansi_sum_idx])

        # C. ACP with RCRS_AI_PROGRESS=1
        rc_acp, out_acp, err_acp = run_rcrs_raw(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_w {{provider: agy, transport: acp, policy: read-only}}
            ai:use agy_w
            title={ai:ask 'check status' |> :get title}
            ai:transport-close --all
            :to json $title
            """,
            cwd=work,
            env=env_force,
        )
        assert rc_acp == 0, f"acp progress failed: {err_acp}"
        assert json.loads(out_acp) == "ACP Progress", out_acp
        assert "ai [agy]" in err_acp, repr(err_acp)
        assert "tool: git status" in err_acp, repr(err_acp)
        assert "streaming (1 tool, 4 chunks," in err_acp, repr(err_acp)
        acp_sum_idx = err_acp.find("ACP Progress")
        assert acp_sum_idx > 0 and err_acp[:acp_sum_idx].endswith("\r\x1b[2K"), repr(err_acp)

        # D. Claude stream-json with RCRS_AI_PROGRESS=1
        rc_cl, out_cl, err_cl = run_rcrs_raw(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define cl_w {{provider: claude, model: sonnet, transport: stdio, policy: read-only}}
            ai:use cl_w
            title={ai:ask 'check status' |> :get title}
            ai:transport-close --all
            :to json $title
            """,
            cwd=work,
            env=env_force,
        )
        assert rc_cl == 0, f"claude progress failed: {err_cl}"
        assert json.loads(out_cl) == "Claude Progress", out_cl
        assert "ai [claude/sonnet]" in err_cl, repr(err_cl)
        assert "tool: Bash: git status" in err_cl, repr(err_cl)
        assert "streaming (1 tool, 2 chunks," in err_cl, repr(err_cl)
        cl_sum_idx = err_cl.find("Claude Progress")
        assert cl_sum_idx > 0 and err_cl[:cl_sum_idx].endswith("\r\x1b[2K"), repr(err_cl)

        # E. Non-TTY default (unset RCRS_AI_PROGRESS), RCRS_AI_PROGRESS=0, and -q/--quiet suppression
        rc_def, _out_def, err_def = run_rcrs_raw(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_w {{provider: agy, transport: acp, policy: read-only}}
            ai:use agy_w
            _b={ai:ask 'check status'}
            ai:transport-close --all
            :to json **{:get title $_b}
            """,
            cwd=work,
            env=env,
        )
        assert rc_def == 0, err_def
        assert "\x1b[2K" not in err_def and "tool: git status" not in err_def, repr(err_def)

        rc_qf, out_qf, err_qf = run_rcrs_raw(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_w {{provider: agy, transport: acp, policy: read-only}}
            ai:use agy_w
            b1={ai:ask -q 'quiet short'}
            b2={ai:ask --quiet 'quiet long'}
            ai:transport-close --all
            :to json {{a: **{:get title $b1}, b: **{:get title $b2}}}
            """,
            cwd=work,
            env=env_force,
        )
        assert rc_qf == 0, err_qf
        assert json.loads(out_qf) == {"a": "ACP Progress", "b": "ACP Progress"}
        assert err_qf == "", f"-q/--quiet must suppress all progress even when RCRS_AI_PROGRESS=1: {err_qf!r}"

        # F. Real PTY auto-detection (no RCRS_AI_PROGRESS set), plus -q and RCRS_AI_PROGRESS=0 suppression on real PTY
        rc_tty, out_tty, err_tty = run_rcrs_pty_stderr(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_w {{provider: agy, transport: acp, policy: read-only}}
            ai:use agy_w
            title={ai:ask 'pty auto check' |> :get title}
            ai:transport-close --all
            :to json $title
            """,
            cwd=work,
            env=env,
        )
        assert rc_tty == 0, f"pty auto progress failed: {err_tty!r}"
        assert json.loads(out_tty) == "ACP Progress", out_tty
        assert "tool: git status" in err_tty and "streaming (1 tool, 4 chunks," in err_tty, repr(err_tty)
        assert "\x1b[2K" in err_tty, repr(err_tty)

        rc_tty_q, out_tty_q, err_tty_q = run_rcrs_pty_stderr(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_w {{provider: agy, transport: acp, policy: read-only}}
            ai:use agy_w
            title={ai:ask -q 'pty quiet check' |> :get title}
            ai:transport-close --all
            :to json $title
            """,
            cwd=work,
            env=env,
        )
        assert rc_tty_q == 0, f"pty quiet failed: {err_tty_q!r}"
        assert json.loads(out_tty_q) == "ACP Progress", out_tty_q
        assert err_tty_q == "", f"-q must suppress progress on real TTY: {err_tty_q!r}"

        rc_tty_off, out_tty_off, err_tty_off = run_rcrs_pty_stderr(
            """
            . $RCRS_AI_ROOT^'/ai.rc'
            ai:define agy_w {{provider: agy, transport: acp, policy: read-only}}
            ai:use agy_w
            title={ai:ask 'pty disabled check' |> :get title}
            ai:transport-close --all
            :to json $title
            """,
            cwd=work,
            env=dict(env, RCRS_AI_PROGRESS="0"),
        )
        assert rc_tty_off == 0, f"pty disabled failed: {err_tty_off!r}"
        assert json.loads(out_tty_off) == "ACP Progress", out_tty_off
        assert "\x1b[2K" not in err_tty_off and "tool: git status" not in err_tty_off, f"RCRS_AI_PROGRESS=0 must suppress progress on real TTY: {err_tty_off!r}"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--shell", default=str(REPO_ROOT / "target/debug/rcrs"))
    parser.add_argument("--suite", action="append", default=[], help="Run only named suite(s)")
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
        ("transport_runtime", suite_transport_runtime),
        ("acp_adapter", suite_acp_adapter),
        ("codex_app_server", suite_codex_app_server),
        ("claude_stream_json", suite_claude_stream_json),
        ("transport_lifecycle", suite_transport_lifecycle),
        ("trace", suite_trace),
        ("warm_turn_optimization", suite_warm_turn_optimization),
        ("streaming_progress", suite_streaming_progress),
    ]
    if args.suite:
        wanted = set(args.suite)
        suites = [(name, fn) for name, fn in suites if name in wanted]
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
