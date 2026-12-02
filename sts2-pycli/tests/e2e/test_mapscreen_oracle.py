"""Tests of the map-encoding screen's HP-path oracle (pure Python, no game)."""

from __future__ import annotations

from ppo.e2e.mapscreen.oracle import MAX_MAPNODES, HpModel, parse_dag, survival_move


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


def _fork():
    """Start (0,0); branch col 1: rest -> elite, branch col 2: elite -> rest."""
    return _fm(
        [
            _node(0, 0, "Monster", [(1, 1), (2, 1)]),
            _node(1, 1, "RestSite", [(1, 2)]),
            _node(2, 1, "Elite", [(2, 2)]),
            _node(1, 2, "Elite", [(1, 3)]),
            _node(2, 2, "RestSite", [(2, 3)]),
            _node(1, 3, "Boss"),
            _node(2, 3, "Boss"),
        ],
        current=(0, 0),
    )


def test_prefers_rest_before_elite_when_low_hp():
    dag = parse_dag(_fork())
    m = HpModel()
    assert survival_move(dag, (0, 0), 20, 80, m) == 1  # rest-first survives
    # at full HP both survive; the oracle still returns a legal move
    assert survival_move(dag, (0, 0), 80, 80, m) in (1, 2)


def test_truncated_cone_only():
    nodes = [_node(0, 0, "Monster", [(c, 1) for c in range(7)])]
    for r in range(1, 9):
        for c in range(7):
            kids = [(c, r + 1)] if r < 8 else []
            nodes.append(_node(c, r, "Monster", kids))
    dag = parse_dag(_fm(nodes, current=(0, 0)))
    assert len(dag.cone) == MAX_MAPNODES
    assert dag.cone == sorted(dag.cone, key=lambda k: (k[1], k[0]))
    kept = set(dag.cone)
    assert all(k in kept for k in dag.children)  # no key outside the cone
    assert all(c in kept for cs in dag.children.values() for c in cs)
    assert survival_move(dag, (0, 0), 80, 80, HpModel()) in range(7)


def test_hp_clamped():
    dag = parse_dag(_fork())
    m = HpModel()
    assert survival_move(dag, (0, 0), 10_000, 80, m) == survival_move(dag, (0, 0), 80, 80, m)
    # entry HP <= 0 is clamped to 0 (not special-cased); tie goes to the lower column
    assert survival_move(dag, (0, 0), 0, 80, m) in (1, 2)
    assert survival_move(dag, (0, 0), -5, 80, m) in (1, 2)
    # a fatal branch loses to a surviving one
    fm = _fm(
        [
            _node(0, 0, "Monster", [(1, 1), (2, 1)]),
            _node(1, 1, "Elite", [(1, 2)]),
            _node(2, 1, "Shop", [(2, 2)]),
            _node(1, 2, "Boss"),
            _node(2, 2, "Boss"),
        ],
        current=(0, 0),
    )
    assert survival_move(parse_dag(fm), (0, 0), 10, 80, m) == 2


def test_degenerate_single_path_and_first_move():
    single = _fm(
        [_node(0, 0, "Monster", [(0, 1)]), _node(0, 1, "Monster", [(0, 2)]), _node(0, 2, "Boss")],
        current=(0, 0),
    )
    assert survival_move(parse_dag(single), (0, 0), 50, 80, HpModel()) == 0
    # terminal node: no move
    assert survival_move(parse_dag(single), (0, 2), 50, 80, HpModel()) is None
    # current_coord absent: the lone row-0 node is current
    first = _fork()
    del first["current_coord"]
    dag = parse_dag(first)
    assert dag.start == (0, 0)
    assert survival_move(dag, dag.start, 20, 80, HpModel()) == 1


def test_truncation_cut_does_not_decide_the_label():
    # Col 0 and col 6 are 8-room Monster chains; cols 1-5 are filler hanging off
    # col 0. 51 reachable nodes -> truncated; row 7 keeps cols 0-2 only, so the
    # col-6 chain is cut one row EARLIER than the col-0 chain. Rows 1-6 are clean.
    nodes = [_node(0, 0, "Monster", [(0, 1), (6, 1)])]
    for r in range(1, 9):
        for c in (0, 6):
            nodes.append(_node(c, r, "Monster", [(c, r + 1)] if r < 8 else []))
        if r >= 2:
            for c in range(1, 6):
                nodes.append(_node(c, r, "Monster", [(c, r + 1)] if r < 8 else []))
    # filler enters at row 2 from the col-0 row-1 node
    nodes[1]["children"] += [{"col": c, "row": 2} for c in range(1, 6)]
    dag = parse_dag(_fm(nodes, current=(0, 0)))
    assert dag.horizon == 6
    assert (6, 7) not in dag.cone and (0, 7) in dag.cone
    # Without a uniform horizon the early-cut col-6 branch (fewer fights) won.
    assert survival_move(dag, (0, 0), 80, 80, HpModel()) == 0
