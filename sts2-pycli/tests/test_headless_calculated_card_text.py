"""A counted card's text shows the live count, as the game draws it.

NCard fills each dynamic var's shown value before it draws the card
(CardModel.UpdateDynamicVarPreview); the host rendered the bare description,
so Pull From Below read "(Hits 0 times)" with Ethereal plays behind it
(PullFromBelow.cs: CalculatedHits counts CardPlayFinishedEntry.WasEthereal).
"""

from __future__ import annotations

import re


def _hits(state: dict) -> list[int]:
    hand = state["hand"]
    return [
        int(re.search(r"\(Hits (\d+) times?\)", c["description"]).group(1))
        for c in hand
        if c["id"].endswith("PULL_FROM_BELOW")
    ]


def test_pull_from_below_shows_the_ethereal_plays(game):
    state = game.start(character="Necrobinder", seed="CALCTEXT1")
    game.skip_neow(state)
    deck = ["PULL_FROM_BELOW"] * 2 + ["APPARITION"] * 3
    r = game.set_player(hp=70, max_hp=80, deck=deck, relics=[], potions=[])
    assert r.get("type") != "error", r
    s = game.enter_room("combat", encounter="TOADPOLES_WEAK")
    assert _hits(s) == [0, 0], [c["description"] for c in s["hand"]]
    app = next(i for i, c in enumerate(s["hand"]) if c["id"].endswith("APPARITION"))
    s = game.play_card(app)
    assert s.get("type") != "error", s
    assert _hits(s) == [1, 1], [c["description"] for c in s["hand"]]
