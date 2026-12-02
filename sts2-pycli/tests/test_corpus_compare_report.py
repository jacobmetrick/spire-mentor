"""corpus_compare's summary does not count a replay that stopped early as
clean (GH #1998)."""

from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest

PY = Path(__file__).resolve().parents[1] / "python"
sys.path.insert(0, str(PY))

import corpus_compare  # noqa: E402


def test_a_replay_that_stopped_early_is_not_clean(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    rows = [
        {"seed": 1, "replay_whole": True, "replay_error": None, "diffs": [], "split": None},
        {
            "seed": 884,
            "replay_whole": False,
            "replay_error": "sent select_cards '0', recorded '1'",
            "diffs": [],
            "split": None,
        },
    ]
    (tmp_path / "seeds.0.jsonl").write_text(
        "".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8"
    )
    corpus_compare.report(tmp_path)
    out = capsys.readouterr().out
    assert "2 runs: 1 with no input difference, 1 with no split" in out
    assert "1 replays STOPPED EARLY" in out
    assert "884" in out
