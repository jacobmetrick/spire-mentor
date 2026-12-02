"""The game's deck select screens on the Rust backend (GH #1619, #1621).

The agent-parity lane builds its Rust run with ``deck_select_screens``: Smith's
and Cook's selects are cancelable (``skip_select``) and a pick-N deck select is
one ``card_select`` whose ``select_cards`` takes every index at once.
"""

from __future__ import annotations

import sts2_rs
from workbench.backends.base import make_backend


def _lane_game():
    g = make_backend("rust", target_convention="csharp", agent_lane=True)()
    g.start(character="Ironclad", seed="DSS1", ascension=0, interactive_potion_swap=True)
    assert g.rm.deck_select_screens
    return g


def _smith_option(view):
    return next(o["index"] for o in view["options"] if o["option_id"] == "SMITH")


def test_smith_select_cancels_back_to_the_campfire():
    g = _lane_game()
    g.rm.debug_clear_pending_choices()
    g.rm.debug_enter_rest_site([])
    view = g._serialize()
    assert view["decision"] == "rest_site"
    deck = list(g.rm.master_deck_detailed())
    sel = g.act("choose_option", option_index=_smith_option(view))
    assert sel["decision"] == "card_select"
    assert sel["can_skip"] and sel["cancelable"]
    assert (sel["min_select"], sel["max_select"]) == (1, 1)
    back = g.act("skip_select")
    assert back["decision"] == "rest_site"
    assert [o["option_id"] for o in back["options"]] == [o["option_id"] for o in view["options"]]
    assert list(g.rm.master_deck_detailed()) == deck


def test_pick_n_upgrade_is_one_select():
    g = _lane_game()
    g.rm.debug_clear_pending_choices()
    g.rm.debug_queue_deck_upgrades(2)
    view = g._serialize()
    assert view["decision"] == "card_select"
    assert (view["min_select"], view["max_select"]) == (2, 2)
    assert not view["can_skip"]
    before = sum(up for _, up in g.rm.master_deck_detailed())
    g.act("select_cards", indices="0,1")
    assert g.rm.pending_deck_upgrades == 0
    assert sum(up for _, up in g.rm.master_deck_detailed()) == before + 2


def test_parity_mode_keeps_the_oracle_select():
    rm = sts2_rs.RunManager(seed=1, character="Ironclad", mode="agent")
    assert not rm.deck_select_screens
    rm.debug_enter_rest_site([])
    rm.take_action({"action": "rest_option", "idx": 1})
    assert {"action": "confirm_deck_selection"} not in rm.available_actions()
    assert not rm.deck_select_cancelable


def _removal_screen():
    """The lane's reward screen (GH #1620) with a gold reward and a card removal."""
    g = _lane_game()
    assert g.rm.reward_screen
    g.rm.debug_clear_pending_choices()
    g.rm.debug_open_reward_screen([{"type": "gold", "amount": 10}, {"type": "card_removal"}])
    view = g._serialize()
    assert view["decision"] == "rewards"
    assert [r["type"] for r in view["rewards"]] == ["gold", "card_removal"]
    return g


def test_a_reward_card_removal_cancels_back_to_the_screen():
    """GH #2087: C# `CardRemovalReward.OnSelect` -> `DoUnsyncedCardRemoval` opens
    the removal select with `Cancelable = true`; the cancel leaves the reward on
    the screen, unclaimed, to take later or leave."""
    g = _removal_screen()
    deck = list(g.rm.master_deck_detailed())
    sel = g.act("take_reward", reward_index=1)
    assert sel["decision"] == "card_select" and sel["context"] == "remove"
    assert sel["can_skip"] and sel["cancelable"]
    assert (sel["min_select"], sel["max_select"]) == (1, 1)
    back = g.act("skip_select")
    assert back["decision"] == "rewards"
    assert [(r["index"], r["type"]) for r in back["rewards"]] == [(0, "gold"), (1, "card_removal")]
    assert list(g.rm.master_deck_detailed()) == deck
    # Taken later: the removal goes through.
    sel = g.act("take_reward", reward_index=1)
    assert sel["decision"] == "card_select"
    after = g.act("select_cards", indices="0")
    assert len(g.rm.master_deck_detailed()) == len(deck) - 1
    assert after["decision"] == "rewards"
    assert [r["type"] for r in after["rewards"]] == ["gold"]


def test_a_cancelled_reward_card_removal_can_be_left():
    g = _removal_screen()
    deck = list(g.rm.master_deck_detailed())
    g.act("take_reward", reward_index=1)
    g.act("skip_select")
    view = g.act("proceed")
    assert view["decision"] != "rewards"
    assert list(g.rm.master_deck_detailed()) == deck


def test_the_ppo_mask_never_offers_the_reward_removal_cancel():
    """A policy with no row for the cancel keeps its removal select (GH #2087)."""
    from ppo.env import mask_rejectable

    rm = sts2_rs.RunManager(seed=1, character="Ironclad", mode="agent", reward_screen=True)
    rm.debug_clear_pending_choices()
    rm.debug_open_reward_screen([{"type": "card_removal", "count": 1}])
    rm.take_action({"action": "take_reward", "idx": 0})
    actions = rm.available_actions()
    assert actions[-1] == {"action": "confirm_deck_selection"}
    masked = mask_rejectable(rm, rm.phase(), actions)
    assert masked and all(a["action"] == "remove_deck_card" for a in masked)
