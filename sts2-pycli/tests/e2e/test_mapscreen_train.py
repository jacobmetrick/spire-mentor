"""Baseline arm + per-arm harness + power check (map-encoding screen, Task 5 / Gate B)."""

from __future__ import annotations

import json
import pathlib

import numpy as np
import pytest
from ppo.e2e import contracts as C
from ppo.e2e.mapscreen import power as P
from ppo.e2e.mapscreen import train as T

CONE = {
    "RestSite": [0, 0, 0.0, 0.1, 0, 0, 0, 0.1],
    "Elite": [0.1, 0.1, 0, 0, 0, 0, 0.1, 0.1],
}


def _node(col: int, row: int, typ: str, kids: list[tuple[int, int]]) -> dict:
    return {"col": col, "row": row, "type": typ,
            "children": [{"col": c, "row": r} for c, r in kids]}  # fmt: skip


def _map(left_first: str, right_first: str) -> dict:
    other = {"RestSite": "Elite", "Elite": "RestSite"}
    return {
        "current_coord": {"col": 1, "row": 0},
        "rows": [
            [_node(1, 0, "Monster", [(0, 1), (2, 1)])],
            [_node(0, 1, left_first, [(0, 2)]), _node(2, 1, right_first, [(2, 2)])],
            [_node(0, 2, other[left_first], []), _node(2, 2, other[right_first], [])],
        ],
    }


def _row(fm: dict, hp: int = 40, mhp: int = 80) -> dict:
    """A stored row: RUNCTX, 6 MAPNODE tokens (room ids), 2 OPT_MOVE tokens."""
    rooms = {"Monster": 1, "Elite": 2, "RestSite": 3}
    nodes = [n for row in fm["rows"][1:] for n in row]
    n_tok = 1 + len(nodes) + 2
    cat = np.zeros((n_tok, C.N_CAT), np.int16)
    cont = np.zeros((n_tok, C.N_CONT), np.float16)
    sec = np.zeros(n_tok, np.int8)
    sec[0] = C.SEC["RUNCTX"]
    cont[0, C.XF["R_HP"]] = hp / 100
    cont[0, C.XF["R_MAXHP"]] = mhp / 100
    cont[0, C.XF["R_HP_FRAC"]] = hp / mhp
    for t, n in enumerate(nodes, start=1):
        sec[t] = C.SEC["MAPNODE"]
        cat[t, C.XC["X_ROOM"]] = rooms[n["type"]]
        cont[t, C.XF["N_COL"]] = n["col"] / 6
        cont[t, C.XF["N_ROW_OFF"]] = n["row"] / 17
    first = fm["rows"][1]
    for j, n in enumerate(first):
        t = 1 + len(nodes) + j
        sec[t] = C.SEC["OPT_MOVE"]
        cat[t, C.XC["X_POS"]] = n["col"] + 1
        cat[t, C.XC["X_ROOM"]] = rooms[n["type"]]
        for name, v in zip(T.CONE_NAMES, CONE[n["type"]], strict=True):
            cont[t, C.XF[name]] = v
    return {"cat": cat, "cont": cont, "sec": sec}


def _corpus(n_groups: int = 12) -> list[dict]:
    recs = []
    for g in range(n_groups):
        for lf, rt in (("RestSite", "Elite"), ("Elite", "RestSite")):
            fm = _map(lf, rt)
            recs.append(T.make_record(f"g{g}", fm, _row(fm), moves=[0, 2], max_hp=80))
    return recs


def _cfg() -> T.TrainConfig:
    return T.TrainConfig(dim=16, layers=1, heads=2, epochs=60, batch=64, seeds=1)


def test_extraction_aligns_moves_and_hp_edit() -> None:
    fm = _map("RestSite", "Elite")
    r = T.make_record("g", fm, _row(fm), moves=[2, 0], max_hp=80)  # reversed columns
    assert [int(r["room"][i]) for i in r["move_tok"]] == [2, 3]  # col 2 Elite, col 0 Rest
    x = T.with_hp(r["x"], 20, 80)
    assert x[0, T.FEATURES.index("HP_ABS")] == pytest.approx(0.2)
    assert x[0, T.FEATURES.index("HP_FRAC")] == pytest.approx(0.25)


def test_baseline_trains_on_tiny_corpus() -> None:
    res = T.train_arm("baseline", _corpus(), _cfg())
    assert res.arm == "baseline"
    assert res.train_accuracy > res.chance + 0.2
    assert res.accuracy > res.chance + 0.1
    assert res.held_out_groups


def test_eighth_data_reported() -> None:
    res = T.train_arm("baseline", _corpus(), _cfg())
    assert res.accuracy_eighth is not None
    assert 0.0 <= res.accuracy_eighth <= 1.0
    assert res.n_train_eighth < res.n_train
    d = res.to_dict()
    assert {"accuracy", "accuracy_eighth", "train_accuracy", "n_labelled", "n_skipped",
            "held_out_groups"} <= set(d)  # fmt: skip


def test_arm_contract() -> None:
    with pytest.raises(ValueError):
        T.train_arm("nope", _corpus(), _cfg())
    with pytest.raises(ValueError):
        T.train_arm("gnn2", _corpus(), _cfg())


def test_insufficient_data_flagged(tmp_path: pathlib.Path) -> None:
    res = T.train_arm("baseline", _corpus(2), _cfg())
    assert not res.held_out_groups
    assert T.decision(res.to_dict()) == "INSUFFICIENT_DATA"


def test_power_check_reports_budget() -> None:
    r = P.power_check(n_groups=68, n_labelled=9460)
    assert r["required_n"] > 0
    assert r["n_decisions"] == pytest.approx(946)
    assert isinstance(r["sufficient"], bool)
    assert r["anchor"] == {"groups": 68, "labelled": 9460}
    tiny = P.power_check(n_groups=5, n_labelled=50)
    assert tiny["sufficient"] is False
    assert P.power_check(68, 9460, margin=0.02)["required_n"] > r["required_n"]


def test_cli_writes_json(tmp_path: pathlib.Path) -> None:
    out = tmp_path / "b.json"
    T.main(["--arm", "baseline", "--corpus", str(tmp_path / "none"), "--out", str(out)])  # fmt: skip
    assert json.loads(out.read_text())["decision"] == "INSUFFICIENT_DATA"


# --- R5b: per-node route aggregates on every MAPNODE token (python, offline screen) ---

R_NAMES = tuple(f"R_{n}" for n in (
    "ELITE_MIN", "ELITE_MAX", "REST_MIN", "REST_MAX", "SHOP_MAX", "UNKNOWN_MAX",
    "FIGHTS_TO_REST", "ROWS_LEFT"))  # fmt: skip


def _scaled(v: list[float]) -> list[float]:
    return [x / 5.0 for x in v[:7]] + [v[7] / 17.0]


def test_route_matches_tokens_rs() -> None:
    from ppo.e2e.mapscreen import r5b

    rt = r5b.route(_map("RestSite", "Elite"))
    assert rt[0, 2] == [1, 1, 0, 0, 0, 0, 1, 1]  # Elite leaf, boss_row = 3
    assert rt[2, 2] == [0, 0, 1, 1, 0, 0, 0, 1]  # Rest leaf
    assert rt[0, 1] == [1, 1, 1, 1, 0, 0, 0, 2]  # Rest -> Elite
    assert rt[2, 1] == [1, 1, 1, 1, 0, 0, 1, 2]  # Elite -> Rest


def test_r5b_aggregates_land_on_matching_mapnode_tokens() -> None:
    from ppo.e2e.mapscreen import r5b

    fm = _map("RestSite", "Elite")
    r = T.make_record("g", fm, _row(fm), moves=[0, 2], max_hp=80)
    cols = [T.FEATURES.index(n) for n in R_NAMES]
    nodes = [i for i in range(len(r["ttype"])) if r["ttype"][i] == T.T_NODE]
    want = {(0, 1): [1, 1, 1, 1, 0, 0, 0, 2], (2, 1): [1, 1, 1, 1, 0, 0, 1, 2],
            (0, 2): [1, 1, 0, 0, 0, 0, 1, 1], (2, 2): [0, 0, 1, 1, 0, 0, 0, 1]}  # fmt: skip
    order = [(0, 1), (2, 1), (0, 2), (2, 2)]  # cone order: (row, col)
    assert len(nodes) == 4
    for tok, key in zip(nodes, order, strict=True):
        assert r["x"][tok, cols] == pytest.approx(_scaled(want[key]), abs=1e-6)
    for i in range(len(r["ttype"])):  # non-node tokens carry no aggregates
        if r["ttype"][i] != T.T_NODE:
            assert not r["x"][i, cols].any()
    assert r5b is not None


def test_r5b_alignment_mismatch_raises() -> None:
    fm = _map("RestSite", "Elite")
    row = _row(fm)
    t0, t1 = 1, 2  # swap two MAPNODE tokens: stored order no longer the cone's
    for a in ("cat", "cont"):
        row[a][[t0, t1]] = row[a][[t1, t0]]
    with pytest.raises(ValueError, match="MAPNODE"):
        T.make_record("g", fm, row, moves=[0, 2], max_hp=80)


def _scores_of(arm: str, r: dict, x: np.ndarray, hp: int = 40) -> np.ndarray:
    import torch

    r2 = dict(r, x=x)
    *batch, _ = T._pack([r2], [(0, hp, 80, 0)])
    torch.manual_seed(0)
    net = T.make_net(arm, 16, 1, 2)
    net.eval()
    with torch.no_grad():
        return T._scores(net, *batch).numpy()


def test_perturbing_r5b_aggregate_changes_scores_only_for_r5b() -> None:
    fm = _map("RestSite", "Elite")
    r = T.make_record("g", fm, _row(fm), moves=[0, 2], max_hp=80)
    node = int(np.nonzero(r["ttype"] == T.T_NODE)[0][2])  # interior-ish node (0, 2)
    x2 = r["x"].copy()
    x2[node, T.FEATURES.index("R_ELITE_MIN")] += 0.7
    x2[node, T.FEATURES.index("R_ROWS_LEFT")] += 0.5
    assert not np.allclose(_scores_of("r5b", r, r["x"]), _scores_of("r5b", r, x2))
    np.testing.assert_allclose(_scores_of("baseline", r, r["x"]), _scores_of("baseline", r, x2))
    x3 = r["x"].copy()  # a plain node feature reaches both arms
    x3[node, T.FEATURES.index("N_PATHS")] += 0.7
    for arm in ("baseline", "r5b"):
        assert not np.allclose(_scores_of(arm, r, r["x"]), _scores_of(arm, r, x3))


def test_r5b_trains_and_reports_metrics() -> None:
    res = T.train_arm("r5b", _corpus(), _cfg())
    assert res.arm == "r5b"
    assert res.accuracy > res.chance + 0.1
    assert res.accuracy_eighth is not None and res.held_out_groups
    assert res.n_skipped == 0


def test_adjacency_pairs_align_to_mapnode_tokens() -> None:
    # Hand-built DAG: (1,0) -> (0,1),(2,1); (0,1)->(0,2); (2,1)->(0,2),(2,2).
    fm = {
        "current_coord": {"col": 1, "row": 0},
        "rows": [
            [_node(1, 0, "Monster", [(0, 1), (2, 1)])],
            [_node(0, 1, "RestSite", [(0, 2)]), _node(2, 1, "Elite", [(0, 2), (2, 2)])],
            [_node(0, 2, "Elite", []), _node(2, 2, "RestSite", [])],
        ],
    }
    r = T.make_record("g", fm, _row(fm), moves=[0, 2], max_hp=80)
    # record tokens: 0 STATE, 1..4 = (0,1),(2,1),(0,2),(2,2), then moves
    assert sorted(map(tuple, r["edges"].tolist())) == [(1, 3), (2, 3), (2, 4)]
    x, F = r["x"], T.FEATURES.index
    # (2,1) is token 2: two children (0,2): dx=-2/6, dy=1/17 ; (2,2): dx=0, dy=1/17
    assert x[2, F("E_NCHILD")] == pytest.approx(2 / 3)
    assert x[2, F("E_C0_DX")] == pytest.approx(-2 / 6) and x[2, F("E_C0_DY")] == pytest.approx(
        1 / 17
    )
    assert x[2, F("E_C1_DX")] == 0 and x[2, F("E_C1_DY")] == pytest.approx(1 / 17)
    assert x[2, F("E_C2_DY")] == 0  # masked slot
    assert x[3, F("E_NCHILD")] == 0 and x[0, F("E_NCHILD")] == 0  # leaf / STATE


def test_perturbing_edge_feature_changes_scores_only_for_edges() -> None:
    fm = _map("RestSite", "Elite")
    r = T.make_record("g", fm, _row(fm), moves=[0, 2], max_hp=80)
    node = int(np.nonzero(r["ttype"] == T.T_NODE)[0][0])
    x2 = r["x"].copy()
    x2[node, T.FEATURES.index("E_C0_DX")] += 0.7
    x2[node, T.FEATURES.index("E_NCHILD")] += 0.5
    assert not np.allclose(_scores_of("edges", r, r["x"]), _scores_of("edges", r, x2))
    np.testing.assert_allclose(_scores_of("baseline", r, r["x"]), _scores_of("baseline", r, x2))
    np.testing.assert_allclose(_scores_of("r5b", r, r["x"]), _scores_of("r5b", r, x2))
    # the edges arm does not see the R5b aggregates
    x3 = r["x"].copy()
    x3[node, T.FEATURES.index("R_ELITE_MIN")] += 0.7
    np.testing.assert_allclose(_scores_of("edges", r, r["x"]), _scores_of("edges", r, x3))


def test_edges_trains_and_reports_metrics() -> None:
    res = T.train_arm("edges", _corpus(), _cfg())
    assert res.arm == "edges"
    assert res.accuracy > res.chance + 0.1
    assert res.accuracy_eighth is not None and res.held_out_groups


# ---- GNN arm -------------------------------------------------------------------


def _rec() -> dict:
    fm = _map("RestSite", "Elite")
    return T.make_record("g", fm, _row(fm), moves=[0, 2], max_hp=80)


def test_gnn_trains_and_reports_metrics() -> None:
    res = T.train_arm("gnn", _corpus(), _cfg())
    assert res.arm == "gnn"
    assert res.accuracy > res.chance + 0.1
    assert res.accuracy_eighth is not None and res.held_out_groups
    assert res.n_skipped == 0


def test_gnn_scores_depend_on_edges_others_do_not() -> None:
    r = _rec()
    assert len(r["edges"]) > 0
    for drop in (0, 1):  # remove one edge, then all of them
        r2 = dict(r, edges=r["edges"][drop + 1 :] if drop == 0 else r["edges"][:0])
        assert not np.allclose(_scores_of("gnn", r, r["x"]), _scores_of("gnn", r2, r["x"]))
        for arm in ("baseline", "r5b", "edges"):
            np.testing.assert_allclose(
                _scores_of(arm, r, r["x"]), _scores_of(arm, r2, r["x"]), err_msg=arm
            )


def test_gnn_is_hp_conditional() -> None:
    r = _rec()
    # _pack rewrites the STATE HP scalars from the swept hp (as the sweep does)
    assert not np.allclose(_scores_of("gnn", r, r["x"], hp=40), _scores_of("gnn", r, r["x"], hp=10))
    np.testing.assert_allclose(  # control: the same hp twice is deterministic
        _scores_of("gnn", r, r["x"], hp=10), _scores_of("gnn", r, r["x"], hp=10)
    )


def test_gnn_uses_baseline_node_features_only() -> None:
    r = _rec()
    node = int(np.nonzero(r["ttype"] == T.T_NODE)[0][0])
    for name in ("R_ELITE_MIN", "E_C0_DX", "E_NCHILD"):
        x2 = r["x"].copy()
        x2[node, T.FEATURES.index(name)] += 0.7
        np.testing.assert_allclose(_scores_of("gnn", r, r["x"]), _scores_of("gnn", r, x2))


def test_move_destination_alignment_and_scorer_reads_it() -> None:
    # _map: (1,0) -> (0,1)->(0,2) and (2,1)->(2,2); tokens 1..4 = (0,1),(2,1),(0,2),(2,2).
    fm = _map("RestSite", "Elite")
    r = T.make_record("g", fm, _row(fm), moves=[2, 0], max_hp=80)  # reversed columns
    assert r["move_dest"].tolist() == [2, 1]  # col 2 -> node (2,1); col 0 -> node (0,1)
    base = _scores_of("gnn", r, r["x"])  # [score(col 2), score(col 0)]
    x2 = r["x"].copy()
    x2[1, T.FEATURES.index("N_PATHS")] += 0.9  # destination node of col 0 (second move)
    s = _scores_of("gnn", r, x2)
    assert s[0, 0] == pytest.approx(base[0, 0]) and s[0, 1] != pytest.approx(base[0, 1])
    x3 = r["x"].copy()
    x3[2, T.FEATURES.index("N_PATHS")] += 0.9  # destination node of col 2 (first move)
    s = _scores_of("gnn", r, x3)
    assert s[0, 1] == pytest.approx(base[0, 1]) and s[0, 0] != pytest.approx(base[0, 0])
    # a grandchild only reaches its ancestor's move through the edge
    x4 = r["x"].copy()
    x4[3, T.FEATURES.index("N_PATHS")] += 0.9  # (0,2), child of (0,1)
    s = _scores_of("gnn", r, x4)
    assert s[0, 0] == pytest.approx(base[0, 0]) and s[0, 1] != pytest.approx(base[0, 1])


def test_pick_device_honours_cpu_override(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("MAPSCREEN_CPU", "1")
    assert T._pick_device().type == "cpu"
