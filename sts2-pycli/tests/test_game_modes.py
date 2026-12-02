"""One list of the host's game modes, applied by every driver that plays like
the real game (GH #1998: a recording and its replay disagreed about Entropy's
pick because one driver missed one switch)."""

from __future__ import annotations

import re
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
PY = ROOT / "python"
sys.path.insert(0, str(PY))

from game_modes import GAME_MODES, apply_game_modes  # noqa: E402

HOST = ROOT / "src" / "Sts2Headless" / "RefereeRng.cs"

#: Drivers that play the real game's decisions on a headless host.
DRIVERS = ("record_corpus.py", "replay_corpus.py", "bench_agents/search_agent.py")


def test_the_list_is_every_switch_the_host_has() -> None:
    if not HOST.exists():
        pytest.skip("the host's source is not in this checkout")
    src = HOST.read_text(encoding="utf-8")
    switches = set(re.findall(r'Keyed \|\| Environment\.GetEnvironmentVariable\("(\w+)"\)', src))
    assert switches == set(GAME_MODES)


def test_apply_switches_every_mode_on_and_keeps_a_callers_value() -> None:
    env = {"STS2_INTERACTIVE_REWARDS": "0"}
    apply_game_modes(env)
    assert env == {**GAME_MODES, "STS2_INTERACTIVE_REWARDS": "0"}


@pytest.mark.parametrize("driver", DRIVERS)
def test_each_driver_applies_the_whole_list(driver: str) -> None:
    src = (PY / driver).read_text(encoding="utf-8")
    assert "apply_game_modes()" in src
    named = [k for k in GAME_MODES if k in src]
    assert named == [], f"{driver} names a game mode by hand: {named}"
