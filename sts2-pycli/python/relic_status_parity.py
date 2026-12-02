"""Relic icon status parity axis (GH #1922).

The C# host reports each relic's icon state as ``player.relics[].status``
(``RelicModel.Status``: ``normal`` / ``active`` / ``disabled``, PR #1923); the
Rust engine derives the same state from its relic counters and reports it
through ``RunManager.relic_states()`` (``sts2_core::relic_status``). This
module compares the two at one lockstep step. ``act23_state_parity.py
--relic-status`` calls it at every step where both engines show the same
phase and records the first mismatch per run.

Relic *identity* is the coarse run diff's job (``run_parity.diff_snaps``):
only relics both engines hold are compared here, so a missing relic is not
reported twice.
"""

from __future__ import annotations

from collections import Counter
from typing import Any

from run_parity import _canon


def csharp_relic_statuses(view: dict[str, Any]) -> list[tuple[str, str]] | None:
    """``(canon id, status)`` per relic of a C# view, in owned order, or
    ``None`` when the view carries no status (an oracle build before PR #1923,
    or a view without the player)."""
    relics = (view.get("player") or {}).get("relics") or []
    out: list[tuple[str, str]] = []
    for r in relics:
        if not isinstance(r, dict) or r.get("status") is None:
            return None
        out.append((_canon(r.get("id") or r.get("name") or "?"), str(r["status"]).lower()))
    return out or None


def rust_relic_statuses(relic_states: list[dict[str, Any]]) -> list[tuple[str, str]]:
    """``(canon id, status)`` per relic of ``RunManager.relic_states()``."""
    return [(_canon(r["id"]), str(r["status"])) for r in relic_states]


#: The relics the engine does not derive a status for yet, left out of the
#: comparison (canon ids). Empty since GH #1991 ported the last four
#: (Pantograph, Bath Robes, Regal Pillow, Emotion Chip).
DEFERRED_RELICS: frozenset[str] = frozenset()


def diff_relic_status(
    cs: list[tuple[str, str]],
    rs: list[tuple[str, str]],
    skip: frozenset[str] = frozenset(),
) -> list[str]:
    """``relic_status[ID]: cs=.. rs=..`` per relic whose status differs.

    Relics are matched by id, in owned order within an id (a duplicate is
    compared copy by copy); a relic one engine lacks, or one in ``skip``
    (canon ids), is skipped."""
    by_id_rs: dict[str, list[str]] = {}
    for rid, st in rs:
        by_id_rs.setdefault(rid, []).append(st)
    seen: Counter = Counter()
    out: list[str] = []
    for rid, cs_st in cs:
        k = seen[rid]
        seen[rid] += 1
        rs_list = by_id_rs.get(rid) or []
        if rid in skip or k >= len(rs_list):
            continue
        if rs_list[k] != cs_st:
            out.append(f"relic_status[{rid}]: cs={cs_st} rs={rs_list[k]}")
    return out


def non_normal(statuses: list[tuple[str, str]]) -> int:
    """How many relics show a non-``normal`` status: the axis's coverage (a
    sweep where every icon stayed plain compared nothing interesting)."""
    return sum(1 for _, st in statuses if st != "normal")
