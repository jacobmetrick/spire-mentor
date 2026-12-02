"""Computable HP-path routing oracle for the map-encoding screen.

Pure Python (no ``sts2_rs``, no game). Ground-truth labeler: given the map DAG
the net sees and an entry HP, which next-move column maximizes the chance of
reaching the boss alive under a simple expected-HP-delta model.

The DAG is the tokenizer's view, ported from
``sts2-rs/crates/sts2-e2e/src/tokens.rs`` (``map_nodes`` and the cone build in
``map_body``): the nodes reachable from the current node's children, ordered
``(row, col)`` and truncated to ``MAX_MAPNODES``. Nodes outside that cone are
invisible to the net, so the oracle never references them (a child dropped by
the truncation counts as absent).
"""

from __future__ import annotations

from dataclasses import dataclass, field
from functools import cache

Coord = tuple[int, int]  # (col, row), as in tokens.rs

# sts2-e2e/src/schema.rs `MAX_MAPNODES`: MAPNODE tokens per decision at most.
MAX_MAPNODES = 40


@dataclass(frozen=True)
class HpModel:
    """Expected HP change on ENTERING a room (not win rate; different units).

    Seeded with plausible Ironclad-A10 values and meant to be recalibrated:
    nothing in the tests pins magnitudes, only the orderings they produce.
    Fights cost HP, a rest site heals ``rest_heal_frac * max_hp`` (capped at
    max HP), every other room is ~0: Unknown (?), Shop and Treasure cost 0 HP,
    so the oracle never avoids a ``?`` fight (a deliberate simplification). HP <= 0 after a room is death.
    """

    monster: float = -12.0
    elite: float = -30.0
    rest_heal_frac: float = 0.3
    other: float = 0.0

    def delta(self, room_type: str, max_hp: int) -> float:
        if room_type == "Monster":
            return self.monster
        if room_type == "Elite":
            return self.elite
        if room_type == "RestSite":
            return self.rest_heal_frac * max_hp
        return self.other


@dataclass
class MapDag:
    """The truncated reachable cone plus the node the player stands on."""

    start: Coord | None  # current node (resolved as map_body does), or None
    cone: list[Coord]  # sorted (row, col), at most MAX_MAPNODES
    node_type: dict[Coord, str] = field(default_factory=dict)  # cone nodes
    children: dict[Coord, list[Coord]] = field(default_factory=dict)  # cone-only
    start_children: list[Coord] = field(default_factory=list)  # kept moves
    # Last row the DP may enter: the last row with no truncated node. None when
    # nothing was truncated (the DP then runs to the real boss row).
    horizon: int | None = None


def _k(n: dict) -> Coord:
    return (int(n.get("col") or 0), int(n.get("row") or 0))


def parse_dag(full_map: dict) -> MapDag:
    """Port of ``map_nodes`` + the ``map_body`` cone build (``current_coord`` aware)."""
    nodes: dict[Coord, dict] = {}
    order: list[Coord] = []
    for row in full_map.get("rows") or []:
        for n in row or []:
            k = _k(n)
            if k not in nodes:
                order.append(k)
            nodes[k] = n  # BTreeMap insert: last wins, order keeps first

    def kids(k: Coord) -> list[Coord]:
        return [_k(c) for c in nodes[k].get("children") or []]

    cur = full_map.get("current_coord")
    start: Coord | None = None
    cr = -1
    if cur:
        cr = int(cur.get("row") or 0)
        start = (int(cur.get("col") or 0), cr)
    else:
        # An act's first move: the lone row-0 node is current (GH #1616).
        row0 = [k for k in order if k[1] == 0]
        if len(row0) == 1:
            cr = 0
            start = row0[0]
    if start is not None and start in nodes:
        first = kids(start)
    else:
        first = [k for k in order if k[1] == cr + 1]

    # _paths_through: flood from the first moves, rows ascending.
    cnt: dict[Coord, int] = {}
    for k in first:
        if k in nodes:
            cnt[k] = cnt.get(k, 0) + 1
    for k in sorted(order, key=lambda k: k[1]):
        c = cnt.get(k, 0)
        if c == 0:
            continue
        for ch in kids(k):
            if ch in nodes:
                cnt[ch] = cnt.get(ch, 0) + c
    cone = sorted(cnt, key=lambda k: (k[1], k[0]))[:MAX_MAPNODES]
    kept = set(cone)
    dropped = [k[1] for k in cnt if k not in kept]
    horizon = None
    if dropped:
        # Rows below the first partially-dropped row are fully kept. Comparing
        # branches only to that uniform depth keeps the cut location out of
        # the labels (a branch the cut ends early would face fewer fights).
        first_row = min((k[1] for k in first if k in kept), default=min(dropped))
        horizon = max(min(dropped) - 1, first_row)
    return MapDag(
        start=start,
        cone=cone,
        node_type={k: str(nodes[k].get("type")) for k in cone},
        children={k: [c for c in kids(k) if c in kept] for k in cone},
        start_children=[k for k in first if k in kept],
        horizon=horizon,
    )


def survival_move(
    dag: MapDag, cur: Coord | None, entry_hp: int, max_hp: int, cost: HpModel
) -> int | None:
    """Child column of ``cur`` whose subtree best survives to the boss.

    Backward DP over the cone: a node's value is ``(survives, final_hp)`` for a
    given arrival HP, HP clamped to ``[0, max_hp]`` and ``<= 0`` after a room
    meaning death (that path is dominated). When the cone was truncated the DP
    stops at ``dag.horizon`` (the last untruncated row) and a horizon node is
    valued by its arriving HP alone, so every branch is compared at the same
    depth. Entry HP is clamped to ``[0, max_hp]`` (0 is not special-cased: the
    first room decides death). Ties go to the lower column. ``None`` when
    ``cur`` has no move in the cone.
    """
    max_hp = max(int(max_hp), 1)
    hp0 = float(min(max(int(entry_hp), 0), max_hp))
    if cur is None:
        cur = dag.start
    moves = dag.start_children if cur == dag.start else dag.children.get(cur, [])
    if not moves:
        return None

    @cache
    def value(node: Coord, hp: float) -> tuple[int, float]:
        hp = min(hp + cost.delta(dag.node_type[node], max_hp), max_hp)
        if hp <= 0:
            return (0, 0.0)
        if dag.horizon is not None and node[1] >= dag.horizon:
            return (1, hp)
        ch = dag.children[node]
        return max(value(c, hp) for c in ch) if ch else (1, hp)

    # Value is (survives, hp) ordered lexicographically; col breaks ties low.
    return max(moves, key=lambda c: (value(c, hp0), -c[0]))[0]
