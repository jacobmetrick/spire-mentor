"""The golden dump scripts write LF and the check ignores only what it should (GH #1611).

On Windows, text-mode writes turned every ``\\n`` into ``\\r\\n``, so
``just workbench-golden-check`` flagged all ~2800 committed (LF) fixture files.
"""

from __future__ import annotations

import ast
import importlib.util
import json
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location(
    "dump_workbench_golden", ROOT / "scripts" / "dump_workbench_golden.py"
)
assert _spec and _spec.loader
dwg = importlib.util.module_from_spec(_spec)
sys.modules["dump_workbench_golden"] = dwg
_spec.loader.exec_module(dwg)

#: Every script whose output a golden check or a Rust replay test compares.
DUMP_SCRIPTS = (
    "dump_workbench_golden.py",
    "dump_simlab_sweep_golden.py",
    "dump_state_import_golden.py",
)


class _Resp:
    status_code = 200
    text = ""

    def json(self) -> Any:
        return {"decision": "map_select", "state": {"context": "", "label": "a\nb"}}


class _Client:
    def get(self, _route: str) -> _Resp:
        return _Resp()

    def post(self, _route: str, **_kwargs: Any) -> _Resp:
        return _Resp()


def test_recorder_writes_lf_requests_and_responses(tmp_path: Path) -> None:
    rec = dwg.Recorder(_Client(), tmp_path, full_steps=0, full=False)
    rec.request("GET", "/api/live/state", None, probe=True)
    rec.request("POST", "/api/live/action", {"action": "x"}, probe=True)
    rec.close()
    written = [tmp_path / "requests.jsonl", *sorted((tmp_path / "responses").iterdir())]
    assert len(written) == 3
    for path in written:
        data = path.read_bytes()
        assert b"\n" in data and b"\r" not in data, path.name


def test_write_scenarios_writes_lf(tmp_path: Path) -> None:
    assert dwg.write_scenarios(tmp_path) > 0
    for path in tmp_path.glob("*.json"):
        assert b"\r" not in path.read_bytes(), path.name


def _text_writes_without_newline(path: Path) -> list[int]:
    """Lines of ``write_text(...)`` / text-mode ``open(...)`` calls that leave out ``newline=``."""
    bad = []
    for node in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
        if not isinstance(node, ast.Call):
            continue
        func = node.func
        name = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")
        if name == "write_text":
            pass
        elif name == "open":
            mode = next(
                (a.value for a in node.args if isinstance(a, ast.Constant)),
                next((k.value.value for k in node.keywords if k.arg == "mode"), "r"),
            )
            if not isinstance(mode, str) or not set(mode) & set("wax") or "b" in mode:
                continue
        else:
            continue
        if not any(k.arg == "newline" for k in node.keywords):
            bad.append(node.lineno)
    return bad


def test_every_dump_script_text_write_names_its_newline() -> None:
    bad = {
        name: lines
        for name in DUMP_SCRIPTS
        if (lines := _text_writes_without_newline(ROOT / "scripts" / name))
    }
    assert not bad, f'text writes without newline="\\n" (CRLF on Windows): {bad}'


def _golden(root: Path, *, src_hash: str, response: str = "{}\n") -> Path:
    scn = root / "scn"
    (scn / "responses").mkdir(parents=True)
    (scn / "responses" / "0.json").write_text(response, encoding="utf-8", newline="\n")
    meta = {"engine": {"src_hash": src_hash, "version": "0.0.1"}, "steps_played": 3}
    (scn / "meta.json").write_text(dwg.pretty_json(meta), encoding="utf-8", newline="\n")
    return root


def test_compare_ignores_only_the_engine_src_hash(tmp_path: Path) -> None:
    fresh = _golden(tmp_path / "fresh", src_hash="aaaaaaaaaaaaaaaa")
    committed = _golden(tmp_path / "committed", src_hash="bbbbbbbbbbbbbbbb")
    (committed / "README.md").write_text("hand-written\n", encoding="utf-8")
    (committed / "simlab_sweep.json").write_text("{}\n", encoding="utf-8")
    assert dwg.compare_golden(fresh, committed) == []
    assert dwg.main(["--compare", str(fresh), str(committed)]) == 0

    meta = json.loads((fresh / "scn" / "meta.json").read_text(encoding="utf-8"))
    meta["steps_played"] = 4
    (fresh / "scn" / "meta.json").write_text(dwg.pretty_json(meta), encoding="utf-8", newline="\n")
    diffs = dwg.compare_golden(fresh, committed)
    assert len(diffs) == 1 and "meta.json" in diffs[0], diffs


def test_compare_flags_crlf_extra_and_missing_files(tmp_path: Path) -> None:
    fresh = _golden(tmp_path / "fresh", src_hash="a" * 16)
    committed = _golden(tmp_path / "committed", src_hash="a" * 16)
    (fresh / "scn" / "responses" / "0.json").write_bytes(b"{}\r\n")
    meta = fresh / "scn" / "meta.json"
    meta.write_bytes(meta.read_bytes().replace(b"\n", b"\r\n"))
    (fresh / "scn" / "responses" / "1.json").write_text("{}\n", encoding="utf-8")
    (committed / "scn" / "requests.jsonl").write_text("\n", encoding="utf-8")
    diffs = dwg.compare_golden(fresh, committed)
    assert len(diffs) == 4, diffs
    assert any(d.startswith("Only in") and d.endswith("scn/responses/1.json") for d in diffs)
    assert any(d.startswith("Only in") and d.endswith("scn/requests.jsonl") for d in diffs)
    assert dwg.main(["--compare", str(fresh), str(committed)]) == 1
