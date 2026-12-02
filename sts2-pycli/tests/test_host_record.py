"""host_record.ReplayHost answers from a recording and stops at a new command."""

from __future__ import annotations

import gzip
import json

import pytest
from host_record import ReplayDiverged, ReplayHost


def _recording(tmp_path):
    path = tmp_path / "1.jsonl.gz"
    lines = [
        {"meta": {"seed": 1, "character": "Ironclad", "ascension": 10}},
        {"c": {"cmd": "get_map"}, "r": {"type": "map", "rows": 15}},
        {"c": {"cmd": "action", "action": "proceed"}, "r": {"decision": "rewards"}},
        {"end": {"world_errors": {"count": 0, "sample": []}}},
    ]
    with gzip.open(path, "wt", encoding="utf-8") as fh:
        fh.writelines(json.dumps(x) + "\n" for x in lines)
    return path


def test_a_replay_answers_the_recorded_commands(tmp_path):
    game = ReplayHost(_recording(tmp_path))
    assert game.get_map() == {"type": "map", "rows": 15}
    assert game.proceed() == {"decision": "rewards"}
    assert game.exhausted
    assert game.world_errors()["count"] == 0


def test_a_replay_stops_at_a_command_it_has_not_seen(tmp_path):
    game = ReplayHost(_recording(tmp_path))
    game.get_map()
    with pytest.raises(ReplayDiverged):
        game.end_turn()
    assert game.diverged is not None
    assert game.diverged.step == 1
    assert game.diverged.recorded == {"cmd": "action", "action": "proceed"}
