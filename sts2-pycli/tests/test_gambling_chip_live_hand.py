"""GH #2098: Gambling Chip's screen offers the cards turn start adds to the hand.

Gambling Chip opens its turn-1 discard screen in ``AfterPlayerTurnStart``
(``CardSelectCmd.FromHandForDiscard``). The open screen pauses the turn's
setup, and ``CombatManager.StartTurn`` runs ``AfterSideTurnStart`` meanwhile
(v0.111.0 ``CombatManager.cs:779-785``): Crossbow adds a free Attack to the
hand then. Without a selector the game builds the screen's list after that
pause (``CardSelectCmd.cs:833-839``), so the Attack is on offer. The host's
selector got the list from before the pause and left it out.
"""

from __future__ import annotations

DECK = ["DEFEND_IRONCLAD", "DEFEND_IRONCLAD", "DEFEND_IRONCLAD", "STRIKE_IRONCLAD", "BASH"]


def test_gambling_chip_offers_crossbows_attack(game):
    state = game.start(seed="GCHIP")
    game.skip_neow(state)
    game.set_player(hp=80, max_hp=80, deck=DECK, relics=["GAMBLING_CHIP", "CROSSBOW"], potions=[])
    state = game.enter_room("monster")
    assert state["decision"] == "card_select"
    assert state["min_select"] == 0
    offered = [c["id"] for c in state["cards"]]
    assert len(offered) == len(DECK) + 1, offered
    assert sorted(offered[: len(DECK)]) == sorted(f"CARD.{c}" for c in DECK)
    crossbow_attack = len(DECK)
    state = game.act("select_cards", indices=str(crossbow_attack))
    assert state["decision"] == "combat_play"
    assert len(state["hand"]) == len(DECK) + 1  # one card replaced, none lost
