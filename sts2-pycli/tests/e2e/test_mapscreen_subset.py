"""Tests of the structural HP-relevant decision selector (pure Python)."""

from __future__ import annotations

from ppo.e2e.mapscreen.oracle import MAX_MAPNODES, parse_dag
from ppo.e2e.mapscreen.subset import is_hp_relevant


def _node(col, row, typ, kids=()):
    return {
        "col": col,
        "row": row,
        "type": typ,
        "children": [{"col": c, "row": r} for c, r in kids],
    }


def _fm(nodes, current=None):
    rows: dict[int, list] = {}
    for n in nodes:
        rows.setdefault(n["row"], []).append(n)
    fm = {"rows": [rows[r] for r in sorted(rows)]}
    if current is not None:
        fm["current_coord"] = {"col": current[0], "row": current[1]}
    return fm


def _check(nodes, cur=(0, 0)):
    dag = parse_dag(_fm(nodes, current=cur))
    return is_hp_relevant(dag, cur)


def test_selects_rest_vs_no_rest_fork():
    assert _check(
        [
            _node(0, 0, "Monster", [(1, 1), (2, 1)]),
            _node(1, 1, "RestSite", [(1, 2)]),
            _node(2, 1, "Elite", [(2, 2)]),
            _node(1, 2, "Elite", [(1, 3)]),
            _node(2, 2, "RestSite", [(2, 3)]),
            _node(1, 3, "Boss"),
            _node(2, 3, "Boss"),
        ]
    )


def test_excludes_symmetric_fork():
    assert not _check(
        [
            _node(0, 0, "Monster", [(1, 1), (2, 1)]),
            _node(1, 1, "Monster", [(1, 2)]),
            _node(2, 1, "Monster", [(2, 2)]),
            _node(1, 2, "RestSite", [(1, 3)]),
            _node(2, 2, "RestSite", [(2, 3)]),
            _node(1, 3, "Boss"),
            _node(2, 3, "Boss"),
        ]
    )


def test_excludes_single_option():
    assert not _check(
        [
            _node(0, 0, "Monster", [(1, 1)]),
            _node(1, 1, "RestSite", [(1, 2)]),
            _node(1, 2, "Elite"),
        ]
    )


def test_truncated_cone():
    # Contrast sits at the cone's far end: a wide filler pushes it out of the
    # 40-node cone, so the visible cone has no contrast; a near contrast stays.
    width = MAX_MAPNODES  # plenty of nodes per row -> row 1 alone fills the cone
    far = [_node(0, 0, "Monster", [(c, 1) for c in range(width)])]
    for c in range(width):
        far.append(_node(c, 1, "Monster", [(c, 2)]))
    far.append(_node(0, 2, "RestSite"))
    far.append(_node(1, 2, "Elite"))
    for c in range(2, width):
        far.append(_node(c, 2, "Monster"))
    dag = parse_dag(_fm(far, current=(0, 0)))
    assert len(dag.cone) == MAX_MAPNODES
    assert not is_hp_relevant(dag, (0, 0))
    # Same contrast within the cone is selected.
    near = [
        _node(0, 0, "Monster", [(0, 1), (1, 1)]),
        _node(0, 1, "RestSite"),
        _node(1, 1, "Elite"),
    ]
    assert _check(near)
