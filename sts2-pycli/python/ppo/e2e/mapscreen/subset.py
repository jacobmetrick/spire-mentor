"""Structural eval-subset selector for the map-encoding screen.

Pure Python. Picks the decisions where HP-conditional routing CAN matter from
the DAG structure alone (never from labels): one move leads on to a rest site
before any elite, another to an elite before any rest. Works on the same
truncated cone (and horizon) the oracle sees.
"""

from __future__ import annotations

from ppo.e2e.mapscreen.oracle import Coord, HpModel, MapDag, survival_move


def _first_special(dag: MapDag, move: Coord) -> tuple[bool, bool]:
    """(rest_first, elite_first) over paths from ``move`` (inclusive).

    ``rest_first``: some path meets a RestSite before any Elite; ``elite_first``:
    some path meets an Elite before any RestSite. Paths stop at the horizon.
    """
    rest_first = elite_first = False
    seen: set[Coord] = set()
    stack = [move]
    while stack:
        node = stack.pop()
        if node in seen:
            continue
        seen.add(node)
        typ = dag.node_type[node]
        if typ == "RestSite":
            rest_first = True
            continue
        if typ == "Elite":
            elite_first = True
            continue
        if dag.horizon is not None and node[1] >= dag.horizon:
            continue
        stack.extend(dag.children.get(node, []))
    return rest_first, elite_first


def _moves(dag: MapDag, cur: Coord | None) -> list[Coord]:
    if cur is None or cur == dag.start:
        return list(dag.start_children)
    return list(dag.children.get(cur, []))


def is_hp_relevant(dag: MapDag, cur: Coord | None) -> bool:
    """True iff two distinct moves contrast: rest-before-elite vs elite-before-rest."""
    flags = [_first_special(dag, m) for m in _moves(dag, cur)]
    return any(
        i != j and flags[i][0] and flags[j][1] for i in range(len(flags)) for j in range(len(flags))
    )


def hp_flip_candidates(dag: MapDag, cur: Coord | None, max_hp: int, cost: HpModel) -> bool:
    """True iff the oracle's move changes somewhere across the entry-HP sweep.

    Optional confirmation only; eval-set selection uses ``is_hp_relevant``.
    """
    moves = {survival_move(dag, cur, hp, max_hp, cost) for hp in range(1, max_hp + 1)}
    return len(moves) > 1
