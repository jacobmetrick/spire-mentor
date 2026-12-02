"""Relic icon status parity axis (GH #1922).

The C# host reports ``player.relics[].status`` (``RelicModel.Status``, PR
#1923); the Rust engine derives it (``sts2_core::relic_status``) and reports
it through ``RunManager.relic_states()``. The engine-free half checks the
comparison; the oracle half walks both engines in lockstep over random
loadouts (which graft many status relics) and requires every compared step to
agree.
"""

from __future__ import annotations

import pytest
from relic_status_parity import (
    DEFERRED_RELICS,
    csharp_relic_statuses,
    diff_relic_status,
    non_normal,
    rust_relic_statuses,
)


def _view(*relics: tuple[str, str | None]) -> dict:
    return {"player": {"relics": [{"id": rid, "status": st} for rid, st in relics]}}


def test_csharp_statuses_canon_the_id() -> None:
    v = _view(("VENERABLE_TEA_SET", "active"), ("BURNING_BLOOD", "normal"))
    assert csharp_relic_statuses(v) == [("VENERABLETEASET", "active"), ("BURNINGBLOOD", "normal")]


def test_csharp_statuses_absent_on_an_old_oracle() -> None:
    assert csharp_relic_statuses(_view(("BURNING_BLOOD", None))) is None
    assert csharp_relic_statuses({}) is None


def test_rust_statuses_read_relic_states() -> None:
    rs = [{"id": "KUNAI", "status": "active", "counter": 2}]
    assert rust_relic_statuses(rs) == [("KUNAI", "active")]


def test_diff_flags_a_status_split() -> None:
    cs = [("KUNAI", "active"), ("ANCHOR", "normal")]
    rs = [("ANCHOR", "normal"), ("KUNAI", "normal")]
    assert diff_relic_status(cs, rs) == ["relic_status[KUNAI]: cs=active rs=normal"]


def test_diff_skips_a_relic_one_engine_lacks() -> None:
    assert diff_relic_status([("KUNAI", "active")], []) == []


def test_diff_leaves_out_skipped_relics() -> None:
    cs = [("PANTOGRAPH", "active"), ("KUNAI", "active")]
    rs = [("PANTOGRAPH", "normal"), ("KUNAI", "normal")]
    assert diff_relic_status(cs, rs, skip=frozenset({"PANTOGRAPH"})) == [
        "relic_status[KUNAI]: cs=active rs=normal"
    ]


def test_no_relic_is_deferred() -> None:
    """GH #1991 ported the last four relics the axis left out."""
    assert not DEFERRED_RELICS


def test_diff_compares_duplicates_copy_by_copy() -> None:
    cs = [("X", "normal"), ("X", "disabled")]
    assert diff_relic_status(cs, [("X", "normal"), ("X", "disabled")]) == []
    assert diff_relic_status(cs, [("X", "normal"), ("X", "normal")]) == [
        "relic_status[X]: cs=disabled rs=normal"
    ]


def test_non_normal_counts_lit_icons() -> None:
    assert non_normal([("A", "normal"), ("B", "active"), ("C", "disabled")]) == 2


def test_rust_reports_the_tea_set_charge() -> None:
    """Public #49: the Python run API shows a pending Tea Set charge."""
    sts2_rs = pytest.importorskip("sts2_rs")
    rm = sts2_rs.RunManager(seed=0, character="Ironclad")
    rm.debug_set_loadout(relics=[*rm.relics(), "VENERABLE_TEA_SET"])
    tea = [r for r in rm.relic_states() if r["id"] == "VENERABLE_TEA_SET"]
    assert tea == [{"id": "VENERABLE_TEA_SET", "status": "normal", "counter": None}]
    assert [f"RELIC.{r['id']}" for r in rm.relic_states()] == rm.relics()


@pytest.mark.slow
@pytest.mark.oracle
@pytest.mark.parametrize("character", ["Ironclad", "Defect"])
def test_relic_status_matches_the_host_over_random_loadouts(character: str) -> None:
    import act23_state_parity as a23

    out = a23.run_one_invincible(
        "1922",
        character,
        max_steps=400,
        random_loadout=True,
        relic_status=True,
        relic_status_skip=DEFERRED_RELICS,
    )
    assert out.relic_status_steps > 0, out.result.terminal
    assert out.relic_status_lit > 0, "no relic showed a non-normal status"
    assert out.relic_status_split is None, str(out.relic_status_split)
