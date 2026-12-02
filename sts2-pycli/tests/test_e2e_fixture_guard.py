"""``scripts/e2e-fixtures.sh``: the gate and land guard for the e2e fixtures.

``env_parity``, ``tok_parity`` and ``net_parity`` (``sts2-rs/crates/sts2-e2e/
tests``) print SKIP and pass when their fixtures are absent, as they must in
the public export. #1945 landed from a host without them and broke ``main``.
Now ``just gate`` warns there, and ``just land`` refuses a branch that
changes what those tests cover unless ``LAND_WITHOUT_E2E_FIXTURES=1``.

Hermetic: a throwaway git repo under ``tmp_path``, fixtures faked as empty
``*.jsonl.gz`` files.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "e2e-fixtures.sh"
DEFAULT_DIR = ROOT / "sts2-rs" / "crates" / "sts2-e2e" / "tests" / "fixture" / "default_dir.txt"


def _bash() -> str:
    bash = shutil.which("bash")
    # On Windows `bash` can resolve to the WSL launcher in System32.
    if bash is None or (sys.platform == "win32" and "system32" in bash.lower()):
        pytest.skip("needs bash (Git Bash on Windows)")
    return bash


def _git(repo: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
        cwd=repo,
        check=True,
        capture_output=True,
    )


def _commit(repo: Path, rel: str) -> None:
    path = repo / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(rel, encoding="utf-8")
    _git(repo, "add", rel)
    _git(repo, "commit", "-q", "-m", rel)


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    r = tmp_path / "repo"
    r.mkdir()
    _git(r, "init", "-q", "-b", "main")
    _commit(r, "README.md")
    _git(r, "checkout", "-q", "-b", "feature")
    return r


def _run(
    repo: Path, *args: str, fixtures: Path | None, **env: str
) -> subprocess.CompletedProcess[str]:
    e = {
        k: v
        for k, v in os.environ.items()
        if k not in ("E2E_FIXTURES", "LAND_WITHOUT_E2E_FIXTURES")
    }
    if fixtures is not None:
        e["E2E_FIXTURES"] = fixtures.as_posix()
    e.update(env)
    return subprocess.run(
        [_bash(), SCRIPT.as_posix(), *args],
        cwd=repo,
        env=e,
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )


def _fixtures(tmp_path: Path, *, with_files: bool) -> Path:
    d = tmp_path / "fixtures"
    d.mkdir(exist_ok=True)
    if with_files:
        (d / "1.jsonl.gz").write_bytes(b"")
    return d


@pytest.mark.parametrize(
    "rel",
    [
        "sts2-rs/crates/sts2-core/src/x.rs",
        "sts2-rs/crates/sts2-content/src/x.rs",
        "sts2-rs/crates/sts2-e2e/src/x.rs",
        "sts2-pycli/python/ppo/e2e/x.py",
        "sts2-pycli/data/e2e/x.e2ew",
    ],
)
def test_land_refuses_an_engine_change_without_fixtures(
    repo: Path, tmp_path: Path, rel: str
) -> None:
    _commit(repo, rel)
    p = _run(repo, "land-check", "main", fixtures=_fixtures(tmp_path, with_files=False))
    assert p.returncode == 1, p.stdout + p.stderr
    assert "refusing" in p.stderr
    assert rel in p.stderr
    assert "LAND_WITHOUT_E2E_FIXTURES=1" in p.stderr


def test_land_passes_an_engine_change_with_fixtures(repo: Path, tmp_path: Path) -> None:
    _commit(repo, "sts2-rs/crates/sts2-core/src/x.rs")
    p = _run(repo, "land-check", "main", fixtures=_fixtures(tmp_path, with_files=True))
    assert p.returncode == 0, p.stdout + p.stderr
    assert p.stdout + p.stderr == ""


def test_land_passes_a_change_the_parity_tests_do_not_cover(repo: Path, tmp_path: Path) -> None:
    _commit(repo, "sts2-rs/crates/sts2-workbench/src/x.rs")
    _commit(repo, "docs/x.md")
    _commit(repo, "sts2-pycli/data/e2e/x.provenance.md")  # the net's notes, not the net
    p = _run(repo, "land-check", "main", fixtures=_fixtures(tmp_path, with_files=False))
    assert p.returncode == 0, p.stdout + p.stderr


def test_the_override_lands_with_a_warning(repo: Path, tmp_path: Path) -> None:
    _commit(repo, "sts2-rs/crates/sts2-core/src/x.rs")
    p = _run(
        repo,
        "land-check",
        "main",
        fixtures=_fixtures(tmp_path, with_files=False),
        LAND_WITHOUT_E2E_FIXTURES="1",
    )
    assert p.returncode == 0, p.stdout + p.stderr
    assert "WARNING" in p.stdout


def test_gate_warns_loudly_when_the_fixtures_are_absent(repo: Path, tmp_path: Path) -> None:
    _commit(repo, "sts2-rs/crates/sts2-core/src/x.rs")
    p = _run(repo, "gate-warn", "main", fixtures=_fixtures(tmp_path, with_files=False))
    assert p.returncode == 0, p.stderr
    assert "SKIPPED" in p.stdout
    assert "sts2-rs/crates/sts2-core/src/x.rs" in p.stdout
    assert "will refuse" in p.stdout


def test_gate_is_silent_when_the_fixtures_are_present(repo: Path, tmp_path: Path) -> None:
    p = _run(repo, "gate-warn", "main", fixtures=_fixtures(tmp_path, with_files=True))
    assert p.returncode == 0, p.stderr
    assert p.stdout == ""


def test_the_default_dir_is_the_one_the_rust_tests_read(repo: Path, tmp_path: Path) -> None:
    home = tmp_path / "home"
    p = _run(repo, "dir", fixtures=None, HOME=home.as_posix())
    assert p.returncode == 0, p.stderr
    # Git Bash rewrites HOME into its own spelling (/tmp/...), so compare the tail.
    assert p.stdout.strip().endswith(f"/home/{DEFAULT_DIR.read_text(encoding='utf-8').strip()}"), (
        p.stdout
    )
    for test in ("env_parity.rs", "tok_parity.rs", "fixture/mod.rs"):
        src = (DEFAULT_DIR.parent.parent / test).read_text(encoding="utf-8")
        assert "default_dir.txt" in src, f"{test} no longer reads default_dir.txt"
        assert "fixtures-allchar-" not in src, f"{test} hardcodes a fixture dir again"


def test_gate_and_land_call_the_guard() -> None:
    assert "e2e-fixtures.sh gate-warn" in (ROOT / "scripts" / "gate.sh").read_text(encoding="utf-8")
    assert "e2e-fixtures.sh land-check" in (ROOT / "scripts" / "land.sh").read_text(
        encoding="utf-8"
    )
