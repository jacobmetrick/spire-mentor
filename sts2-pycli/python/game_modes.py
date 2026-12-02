"""The C# headless host's game modes: the switches that make it play a
decision the way the real game does, instead of auto-resolving it.

The host reads each once, at process start (``RefereeRng.cs``); a keyed
(referee) host has them all on regardless. Every driver that plays like the
real game (corpus record and replay, the bench agents, the agent-mode parity
lane) applies the whole list through :func:`apply_game_modes`, so no driver
can miss one. Missing one is how a recording and its replay came to disagree
about Entropy's pick twice (GH #1998). The parity drivers leave them off:
off, the host mirrors the Rust engine's no-agent stand-ins.
"""

from __future__ import annotations

import os
from collections.abc import MutableMapping

GAME_MODES: dict[str, str] = {
    # Every reward screen is the player's: take or skip each, any order.
    "STS2_INTERACTIVE_REWARDS": "1",
    # A turn-start pick (Entropy's transform) is a real screen.
    "STS2_INTERACTIVE_TURN_START_PICKS": "1",
    # Trial's Double Down abandons the run, as in the game.
    "STS2_TRIAL_DOUBLE_DOWN_ABANDONS": "1",
    # The Crystal Sphere is dug by the client, one divination per action.
    "STS2_CRYSTAL_SPHERE_INTERACTIVE": "1",
}


def apply_game_modes(environ: MutableMapping[str, str] | None = None) -> None:
    """Switch every game mode on, keeping any value the caller already set.

    Call before the first host starts: the host reads the environment once,
    and pool workers inherit it.
    """
    env = os.environ if environ is None else environ
    for key, value in GAME_MODES.items():
        env.setdefault(key, value)
