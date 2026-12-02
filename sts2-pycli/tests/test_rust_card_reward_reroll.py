"""Driftwood's card-reward Reroll on the Rust backend (GH #1608).

The agent-parity lane builds its Rust run with ``card_reward_reroll``: a card
reward lists the game's REROLL button as an ``alternatives`` entry (the C#
host's shape, ``CardRewardAlternative.Generate``) while Driftwood is owned, and
``card_reward_alternative`` presses it once per reward.
"""

from __future__ import annotations

from typing import Any

import sts2_rs
from workbench.backends.base import make_backend


def _with_driftwood(agent_lane: bool) -> Any:
    g = make_backend("rust", target_convention="csharp", agent_lane=agent_lane)()
    view = g.start(character="Ironclad", seed="DRIFT1", ascension=0, interactive_potion_swap=True)
    owned = [str(r["id"]).removeprefix("RELIC.") for r in view["player"]["relics"]]
    g.set_player(relics=[*owned, "DRIFTWOOD"])
    return g


def _to_card_reward(g: Any) -> dict[str, Any]:
    """Take the engine's first action (an event's last option) until a card
    reward with cards, keeping the player alive."""
    rm = g.rm
    for _ in range(3000):
        view = g._serialize()
        if view.get("decision") == "card_reward" and view.get("cards"):
            return view
        assert rm.phase() != "run_over", "run ended before a card reward"
        rm.set_player(hp=999, max_hp=999, gold=None)
        actions = rm.available_actions()
        if rm.phase() == "event":
            choices = [a for a in actions if a.get("action") == "event_choice"]
            actions = choices[-1:] or actions
        rm.take_action(actions[0])
    raise AssertionError("no card reward reached")


def test_the_lane_lists_and_presses_the_reroll_once():
    g = _with_driftwood(agent_lane=True)
    assert g.rm.card_reward_reroll
    view = _to_card_reward(g)
    assert view["alternatives"] == [{"index": 0, "id": "REROLL", "name": "Reroll"}]
    after = g.act("card_reward_alternative", alternative_index=0)
    assert after["decision"] == "card_reward"
    assert len(after["cards"]) == len(view["cards"])
    # Once per reward.
    assert "alternatives" not in after
    assert after["can_skip"]


def test_without_the_flag_there_is_no_reroll():
    g = _with_driftwood(agent_lane=False)
    assert not g.rm.card_reward_reroll
    view = _to_card_reward(g)
    assert "alternatives" not in view
    assert not any(a.get("action") == "reroll_card_reward" for a in g.rm.available_actions())


def test_parity_mode_default_is_off():
    assert not sts2_rs.RunManager(seed=1, character="Ironclad", mode="agent").card_reward_reroll
