"""R5b arm: per-node route aggregates for every MAPNODE token (python port).

Port of ``route()`` in ``sts2-rs/crates/sts2-e2e/src/tokens.rs``: a backward DP
over the FULL map DAG (not the cone: the tokenizer's ``rt`` is computed on all
nodes, and the baseline's per-move ``M_*`` values come from the same table), per
node ``[elite_min, elite_max, rest_min, rest_max, shop_max, unknown_max,
fights_to_rest, rows_left]``. The Rust tokenizer writes this only on move
columns; R5b attaches it to every cone node, in Python, for the offline screen.
"""

from __future__ import annotations

import numpy as np

from .oracle import Coord, MapDag, _k

#: Same scales as the tokenizer's ``M_*`` columns (/5, rows_left /17).
SCALE = (5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 17.0)


def route(full_map: dict) -> dict[Coord, list[float]]:
    """``_route(nodes, boss_row)`` of tokens.rs over every node of the map."""
    nodes: dict[Coord, dict] = {}
    order: list[Coord] = []
    rows = full_map.get("rows") or []
    for row in rows:
        for n in row or []:
            k = _k(n)
            if k not in nodes:
                order.append(k)
            nodes[k] = n
    boss = full_map.get("boss")
    boss_row = int(boss.get("row") or 0) if boss and boss.get("row") is not None else len(rows)
    memo: dict[Coord, list[float]] = {}
    for key in sorted(order, key=lambda k: -k[1]):
        n = nodes[key]
        typ = str(n.get("type"))
        e, r, sh = float(typ == "Elite"), float(typ == "RestSite"), float(typ == "Shop")
        un = float(typ in ("Unknown", "Event"))
        fight = float(typ in ("Monster", "Elite"))
        ks = [memo[k] for k in (_k(c) for c in n.get("children") or []) if k in memo]
        left = float(boss_row - key[1])
        if not ks:
            memo[key] = [e, e, r, r, sh, un, fight if not r else 0.0, left]
            continue

        def lo(i: int, ks: list[list[float]] = ks) -> float:
            return min(k[i] for k in ks)

        def hi(i: int, ks: list[list[float]] = ks) -> float:
            return max(k[i] for k in ks)

        memo[key] = [e + lo(0), e + hi(1), r + lo(2), r + hi(3), sh + hi(4), un + hi(5),
                     fight + lo(6) if not r else 0.0, left]  # fmt: skip
    return memo


def node_aggregates(full_map: dict, dag: MapDag) -> np.ndarray:
    """``[len(cone), 8]`` scaled aggregates, row k = cone node k (tokenizer order)."""
    rt = route(full_map)
    out = np.zeros((len(dag.cone), 8), np.float32)
    for i, k in enumerate(dag.cone):
        out[i] = np.asarray(rt[k], np.float32) / np.asarray(SCALE, np.float32)
    return out


def check_alignment(rb_nodes: np.ndarray, dag: MapDag, cur_row: int) -> None:
    """Stored MAPNODE (N_COL, N_ROW_OFF) must match the cone node at the same index."""
    if len(rb_nodes) != len(dag.cone):
        raise ValueError(f"MAPNODE count {len(rb_nodes)} != parse_dag cone size {len(dag.cone)}")
    for i, (col, row) in enumerate(dag.cone):
        want = (col / 6.0, (row - cur_row) / 17.0)
        if not np.allclose(rb_nodes[i], want, atol=3e-3):
            raise ValueError(
                f"MAPNODE token {i} (N_COL, N_ROW_OFF)={tuple(map(float, rb_nodes[i]))} "
                f"does not match cone node {(col, row)} -> {want}"
            )
