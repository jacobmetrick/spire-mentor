"""GH #1210: the Rust workbench backend's intent view gives ``damage`` to attacks only.

The C# host writes ``damage`` for an ``AttackIntent`` only. The wire's
``amount`` on a Buff or Debuff is the power amount; read as ``damage`` the
board drew it under Soul Fysh's buff icon and the coach read it as "attack 2".
"""

from __future__ import annotations

import pytest
from workbench.backends.rust_game import _intent


@pytest.mark.parametrize("kind", ["Buff", "Debuff"])
def test_power_intents_carry_no_damage(kind: str) -> None:
    assert _intent({"kind": kind, "amount": 2, "effective_amount": 2}) == {"type": kind}


def test_attacks_keep_their_damage() -> None:
    assert _intent({"kind": "Attack", "amount": 6, "effective_amount": 9, "times": 2}) == {
        "type": "Attack",
        "damage": 9,
        "base_damage": 6,
        "hits": 2,
    }
    assert _intent({"kind": "DeathBlow", "amount": 30}) == {"type": "DeathBlow", "damage": 30}
