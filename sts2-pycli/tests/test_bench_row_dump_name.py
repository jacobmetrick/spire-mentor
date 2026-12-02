"""A row dump stays under its root whatever episode id the referee sends."""

from __future__ import annotations

import gzip
from pathlib import Path

import pytest
from bench_agents.search_agent import _finish_row_dump, _start_row_dump


@pytest.mark.parametrize("episode_id", ["../../escaped", "/abs/escaped", "a/../../escaped", ".."])
def test_a_hostile_episode_id_cannot_leave_the_dump_root(tmp_path: Path, episode_id: str) -> None:
    root = tmp_path / "rows"
    part = _start_row_dump(str(root), 0)
    assert part is not None
    part.write_text('{"r": 1}\n', encoding="utf-8")
    _finish_row_dump(part, str(root), {"arm": "referee", "episode_id": episode_id, "seed": None})
    written = [p for p in tmp_path.rglob("*.jsonl.gz")]
    assert len(written) == 1
    assert written[0].resolve().is_relative_to(root.resolve() / "referee")
    with gzip.open(written[0], "rt", encoding="utf-8") as f:
        assert f.read() == '{"r": 1}\n'


def test_a_plain_episode_id_keeps_its_name(tmp_path: Path) -> None:
    root = tmp_path / "rows"
    part = _start_row_dump(str(root), 0)
    assert part is not None
    _finish_row_dump(
        part, str(root), {"arm": "local", "episode_id": "SB-instinct-000042", "seed": None}
    )
    assert (root / "local" / "SB-instinct-000042.jsonl.gz").exists()
