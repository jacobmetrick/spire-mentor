"""``game_log.cleanup_old_logs`` under concurrent sweeps."""

from __future__ import annotations

import os
import time
from pathlib import Path

import game_log


def test_a_log_another_run_already_removed_is_skipped(tmp_path: Path, monkeypatch) -> None:
    old = tmp_path / "old.jsonl"
    old.write_text("{}\n", encoding="utf-8")
    stale = time.time() - 30 * 86400
    os.utime(old, (stale, stale))
    monkeypatch.setattr(game_log, "LOG_DIR", str(tmp_path))
    # A second run listed the directory too and removed this one first.
    monkeypatch.setattr(game_log.os, "listdir", lambda _d: ["gone.jsonl", "old.jsonl"])

    game_log.cleanup_old_logs(max_age_days=7)

    assert not old.exists()
