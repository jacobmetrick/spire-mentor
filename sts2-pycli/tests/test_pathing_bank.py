"""The pathing-trainer drill bank's pure logic (`pathing_bank`): no engine needed."""

from __future__ import annotations

import json
import math
import random

import pathing_bank as pb
import pytest


def _node(col, row, typ, kids=()):
    return {
        "col": col,
        "row": row,
        "type": typ,
        "children": [{"col": c, "row": r} for c, r in kids],
    }


# Rows 1..4, a diamond: two starts, a merge, a fork, a merge.
#   row 4: (0,4) RestSite        (2,4) Elite
#   row 3: (0,3) Elite -> 0,4    (2,3) Monster -> 0,4 / 2,4
#   row 2: (1,2) Monster -> 0,3 / 2,3
#   row 1: (0,1) Monster -> 1,2  (2,1) Unknown -> 1,2
FM = {
    "rows": [
        [_node(1, 0, "Ancient", [(0, 1), (2, 1)])],
        [_node(0, 1, "Monster", [(1, 2)]), _node(2, 1, "Unknown", [(1, 2)])],
        [_node(1, 2, "Monster", [(0, 3), (2, 3)])],
        [_node(0, 3, "Elite", [(0, 4)]), _node(2, 3, "Monster", [(0, 4), (2, 4)])],
        [_node(0, 4, "RestSite"), _node(2, 4, "Elite")],
    ]
}


def test_enumerate_paths_covers_every_route_from_the_first_row():
    nodes = pb.node_map(FM)
    starts = pb.start_coords(nodes, None)
    assert starts == [(0, 1), (2, 1)]
    paths = pb.enumerate_paths(nodes, starts)
    # 2 starts x (elite->rest | monster->rest | monster->elite)
    assert len(paths) == 6
    assert all(p[0][1] == 1 and p[-1][1] == 4 for p in paths)
    assert len({tuple(p) for p in paths}) == 6


def test_start_coords_from_a_current_room_are_its_children():
    nodes = pb.node_map(FM)
    assert sorted(pb.start_coords(nodes, (1, 2))) == [(0, 3), (2, 3)]


def test_features_count_hard_hallways_and_fire_order():
    f = pb.features(
        ["Monster", "Monster", "Monster", "Monster", "Elite", "Elite", "RestSite", "Elite"]
    )
    assert f["monsters"] == 4
    assert f["hard_hallway"] == 1  # act 1's first three hallway fights are the weak pool
    assert f["elites"] == 3
    assert f["rest_before_elite"] == 0
    assert f["elite_pairs_no_rest"] == 1  # elite, elite back to back; the next pair has a rest
    g = pb.features(["Monster", "RestSite", "Elite", "Shop", "Unknown"])
    assert g["rest_before_elite"] == 1
    assert (g["shops"], g["unknowns"], g["rests"]) == (1, 1, 1)
    assert pb.features(["Monster", "Unknown"])["rest_before_elite"] == 0


def test_must_bail_only_below_half_hp_with_an_elite_before_the_next_rest():
    nodes = pb.node_map(FM)
    plan = [(0, 1), (1, 2), (0, 3), (0, 4)]  # elite at row 3, rest at row 4
    assert pb.must_bail(plan, 3, 30, 80, nodes)
    assert not pb.must_bail(plan, 3, 40, 80, nodes)  # exactly half: no bail
    assert not pb.must_bail(plan, 4, 10, 80, nodes)  # the rest comes first
    plan2 = [(0, 1), (1, 2), (2, 3), (0, 4)]  # no elite left
    assert not pb.must_bail(plan2, 3, 10, 80, nodes)


def test_plan_steer_follows_the_plan():
    nodes = pb.node_map(FM)
    st = pb.PlanSteer([(0, 1), (1, 2), (2, 3), (2, 4)], nodes)
    assert st.choose(None, 80, 80, {(0, 1): 0, (2, 1): 1}, 0) == 0
    assert st.choose((1, 2), 80, 80, {(0, 3): 0, (2, 3): 1}, 2) == 1
    assert st.choose((2, 3), 80, 80, {(0, 4): 0, (2, 4): 1}, 3) == 1
    assert st.mode == "plan" and st.bail_floor is None


def test_plan_steer_bails_to_the_nearest_rest_then_frees_the_net():
    nodes = pb.node_map(FM)
    st = pb.PlanSteer([(0, 1), (1, 2), (2, 3), (2, 4)], nodes)
    # at (2,3) with low HP: the plan's next room is an elite with no rest first
    assert st.choose((2, 3), 20, 80, {(0, 4): 0, (2, 4): 1}, 3) == 0
    assert st.mode == "bail" and st.bail_floor == 3
    # arriving at the rest site hands pathing back to the net
    assert st.choose((0, 4), 20, 80, {(5, 5): 0, (6, 5): 1}, 4) is None
    assert st.mode == "free"


def test_plan_steer_frees_the_net_at_a_one_exit_rest_seen_only_by_observe():
    # (0,4) has a single exit: the env plays that move itself, so no map
    # decision ever arrives AT the rest site; only `observe` (called at every
    # decision, e.g. the rest/smith choice there) can see the bail land.
    nodes = pb.node_map(FM)
    st = pb.PlanSteer([(0, 1), (1, 2), (2, 3), (2, 4)], nodes)
    assert st.choose((2, 3), 20, 80, {(0, 4): 0, (2, 4): 1}, 3) == 0
    assert st.mode == "bail"
    st.observe((2, 3))
    assert st.mode == "bail"
    st.observe((0, 4))
    assert st.mode == "free"
    assert st.choose((5, 5), 20, 80, {(5, 6): 0, (6, 6): 1}, 5) is None


def test_plan_steer_bail_tie_takes_the_nets_pick():
    nodes = pb.node_map(FM)
    st = pb.PlanSteer([(0, 1), (1, 2), (0, 3), (0, 4)], nodes)
    # from (1,2) both children reach a rest in 1 step: the net's pick (option 1) wins the tie
    assert st.choose((1, 2), 10, 80, {(0, 3): 0, (2, 3): 1}, 2, lambda: 1) == 1
    assert st.mode == "bail"


def test_plan_steer_off_plan_and_single_option_give_the_net_the_move():
    nodes = pb.node_map(FM)
    st = pb.PlanSteer([(0, 1), (1, 2), (0, 3), (0, 4)], nodes)
    assert st.choose(None, 80, 80, {(0, 1): 0}, 0) is None  # one option: nothing to steer
    assert st.choose((1, 2), 80, 80, {(4, 3): 0, (5, 3): 1}, 2) is None  # plan room not offered
    assert st.mode == "free"
    assert pb.PlanSteer(None, nodes).choose(None, 80, 80, {(0, 1): 0, (2, 1): 1}, 0) is None


def test_fit_logistic_recovers_planted_parameters():
    rng = random.Random(1)
    v = [rng.uniform(-1, 2) for _ in range(4000)]
    won = [float(rng.random() < pb.sigmoid(-1.0 + 2.5 * x)) for x in v]
    a, b = pb.fit_logistic(v, won)
    assert a == pytest.approx(-1.0, abs=0.25)
    assert b == pytest.approx(2.5, abs=0.3)


def test_rollout_score_is_zero_for_an_act1_death():
    assert pb.rollout_score({"v": None, "won": False}, (0.0, 1.0)) == pytest.approx(0.0)
    assert pb.rollout_score({"v": 0.0}, (0.0, 1.0)) == pytest.approx(0.5)


def test_paired_scores_rank_and_pairing():
    mat = [[1, 1, 0, 1], [0, 1, 0, 1], [0, 0, 0, 0]]
    sc = pb.paired_scores(mat)
    assert [s["rank"] for s in sc] == [1, 2, 3]
    assert sc[0]["d_best"] == 0 and sc[0]["se_best"] == 0
    assert sc[1]["d_best"] == pytest.approx(-0.25)
    assert sc[2]["d_best"] == pytest.approx(-0.75)


def _feats(**kw):
    base = dict.fromkeys(pb.FEAT_ORDER, 0)
    return {**base, **kw}


def test_pick3_needs_clearly_separated_paths():
    tied = [{"rank": i + 1, "d_best": 0.0, "se_best": 0.05} for i in range(6)]
    assert pb.pick3(tied, [_feats()] * 6) is None
    sc = [
        {"rank": 1, "d_best": 0.0, "se_best": 0.0},
        {
            "rank": 2,
            "d_best": -0.01,
            "se_best": 0.05,
        },  # within noise: a co-best, never a wrong answer
        {"rank": 3, "d_best": -0.2, "se_best": 0.05},  # clear near miss in the top quarter
        {"rank": 4, "d_best": -0.3, "se_best": 0.05},
        {"rank": 5, "d_best": -0.4, "se_best": 0.05},
        {"rank": 6, "d_best": -0.5, "se_best": 0.05},
        {"rank": 7, "d_best": -0.6, "se_best": 0.05},
        {"rank": 8, "d_best": -0.6, "se_best": 0.05},
    ]
    feats = [_feats() for _ in sc]
    feats[5] = _feats(elites=3, rest_before_elite=0)  # the tempting trap
    assert (
        pb.pick3(sc, feats) is None
    )  # 8 paths: the top quarter (rank <= 2) has no clear near miss
    assert pb.pick3(sc, feats, n_total=12) == [0, 2, 5]


def test_shortlist_keeps_the_top_the_ties_and_the_traps():
    rng = random.Random(3)
    n = 60
    a = [[rng.random() < 0.3 for _ in range(8)] for _ in range(n)]
    a = [[float(x) for x in r] for r in a]
    feats = [_feats() for _ in range(n)]
    feats[59] = _feats(elites=4)
    keep = pb.shortlist(a, feats)
    sc = pb.paired_scores(a)
    top = sorted(range(n), key=lambda i: sc[i]["rank"])[: pb.SHORTLIST_TOP]
    assert set(top) <= set(keep)
    assert 59 in keep
    assert len(keep) <= pb.SHORTLIST_CAP + pb.SHORTLIST_TRAPS


def test_level_scores_uses_fresh_stage_b_for_the_best():
    # path 0 leads stage A by luck; on stage B it is no better than path 1
    a = {0: [1.0] * 8, 1: [0.5] * 8, 2: [0.0] * 8}
    b = {0: [0.5, 0.5, 0.5, 0.5], 1: [0.5, 0.5, 0.5, 0.5]}
    sc = pb.level_scores(a, b, 3)
    assert sc[0]["rank"] == 1 and sc[0]["mean"] == pytest.approx(
        0.5
    )  # stage-B mean, not the inflated 1.0
    assert sc[1]["paired"] and sc[1]["d_best"] == pytest.approx(0.0)
    assert not sc[2]["paired"]
    assert sc[2]["d_best"] == pytest.approx(-1.0)  # the CRN-paired stage-A gap
    assert sc[2]["se_best"] == pytest.approx(0.0)
    assert sc[2]["mean"] == pytest.approx(0.0)  # 0.5 - 1.0, clamped
    # the leader's stage-A mean overstates it by 0.5: the pooled correction
    assert pb.leader_inflation(a, b, 3) == pytest.approx(0.5)
    sc2 = pb.level_scores(a, b, 3, inflation=0.5)
    assert sc2[2]["d_best"] == pytest.approx(-0.5)
    assert sc2[1]["d_best"] == sc[1]["d_best"]  # shortlisted paths are paired on B, untouched
    assert pb.level_scores(a, b, 3, inflation=5.0)[2]["d_best"] == pytest.approx(0.0)  # capped
    assert pb.within_noise(sc[1])
    with pytest.raises(ValueError):
        pb.level_scores(a, {1: [0.5] * 4}, 3)


def test_level_scores_off_shortlist_se_is_paired_not_unpaired():
    # a big shared re-deal effect per rollout, a steady 20pp gap: unpaired SEs
    # would call path 2 "within noise" of the best; the paired SE must not
    rng = random.Random(3)
    shared = [rng.gauss(0, 0.3) for _ in range(8)]
    a = {0: [0.6 + x for x in shared], 1: [0.55 + x for x in shared], 2: [0.4 + x for x in shared]}
    sb = [rng.gauss(0, 0.3) for _ in range(12)]
    b = {0: [0.6 + x for x in sb], 1: [0.55 + x for x in sb]}
    sc = pb.level_scores(a, b, 3)
    assert not sc[2]["paired"]
    assert sc[2]["se_best"] < 0.01
    assert sc[2]["d_best"] == pytest.approx(-0.2)
    assert not pb.within_noise(sc[2])


def test_clean_cells_drop_a_rollout_with_a_failed_path():
    ok = {"v": 0.0, "bail": None}
    rows = [
        {"seed": 1, "r": 0, "eps": 0.0, "stage": "A", "idx": [0, 1], "res": [ok, ok]},
        {
            "seed": 1,
            "r": 1,
            "eps": 0.0,
            "stage": "A",
            "idx": [0, 1],
            "res": [ok, {"v": None, "err": "capped"}],
        },
        {"seed": 1, "r": 2, "eps": 0.0, "stage": "A", "idx": [0, 1], "res": [ok, ok]},
    ]
    assert [c["r"] for c in pb.clean_cells(rows, 1, 0.0, "A")] == [0, 2]
    m = pb.stage_matrix(rows, 1, 0.0, "A", (0.0, 1.0))
    assert len(m[0]) == len(m[1]) == 2


def test_build_bank_needs_the_header_and_skips_a_level_it_cannot_score(capsys):
    with pytest.raises(ValueError, match="meta lacks"):
        pb.build_bank([], [], [], {"version": 1})
    nodes = pb.node_map(FM)
    paths = pb.enumerate_paths(nodes, pb.start_coords(nodes, None))
    feats = [pb.features(pb.room_types(nodes, p)) for p in paths]
    m = {
        "seed": 7,
        "floor": 0,
        "hp": 80,
        "max_hp": 80,
        "gold": 99,
        "deck": [],
        "relics": [],
        "potions": [],
        "map": FM,
        "paths": paths,
        "feats": feats,
    }
    n = len(paths)
    rows = [
        {
            "seed": 7,
            "r": r,
            "eps": 0.0,
            "stage": "A",
            "idx": list(range(n)),
            "res": [{"v": 0.1 * i, "bail": None} for i in range(n)],
        }
        for r in range(4)
    ]
    # stage B from a different shortlist: it lacks the stage-A leader (path n-1)
    rows += [
        {
            "seed": 7,
            "r": 1000,
            "eps": 0.0,
            "stage": "B",
            "idx": [0, 1],
            "res": [{"v": 0.0, "bail": None}] * 2,
        }
    ]
    meta = {"game_version": "v", "character": "c", "ascension": 10, "checkpoint": "k"}
    bank = pb.build_bank([m], [("pro", 0.0, (0.0, 1.0))], rows, meta)
    assert bank["maps"][0]["levels"] == {}
    assert "skip map 7 pro" in capsys.readouterr().err


def test_room_values_recover_a_planted_elite_value():
    rng = random.Random(5)
    maps = []
    for _ in range(30):
        fs = [_feats(elites=rng.randint(0, 4), rests=rng.randint(0, 4)) for _ in range(12)]
        ys = [0.3 + 0.06 * f["elites"] + 0.04 * f["rests"] + rng.gauss(0, 0.01) for f in fs]
        maps.append((ys, fs))
    rv = pb.room_values(maps)
    assert rv["elites"] == pytest.approx(0.06, abs=0.01)
    assert rv["rests"] == pytest.approx(0.04, abs=0.01)
    assert rv["shops"] == pytest.approx(0.0, abs=0.01)  # a constant column stays 0


def test_build_bank_end_to_end_on_synthetic_rollouts():
    nodes = pb.node_map(FM)
    paths = pb.enumerate_paths(nodes, pb.start_coords(nodes, None))
    feats = [pb.features(pb.room_types(nodes, p)) for p in paths]
    m = {
        "seed": 7,
        "floor": 0,
        "hp": 80,
        "max_hp": 80,
        "gold": 99,
        "deck": [["StrikeIronclad", False]],
        "relics": ["RELIC.BURNING_BLOOD"],
        "potions": [],
        "map": FM,
        "paths": paths,
        "feats": feats,
    }
    n = len(paths)
    # path value: elites good; path 0..n-1 deterministic so the ranking is fixed
    true = [0.2 + 0.1 * f["elites"] + 0.01 * i for i, f in enumerate(feats)]
    rng = random.Random(9)
    rows = []
    for r in range(8):
        res = [
            {"v": math.log(true[i] / (1 - true[i])) + rng.gauss(0, 0.01), "bail": None}
            for i in range(n)
        ]
        rows.append(
            {"seed": 7, "r": r, "eps": 0.0, "stage": "A", "idx": list(range(n)), "res": res}
        )
    short = list(range(n))
    for r in range(6):
        res = [
            {"v": math.log(true[i] / (1 - true[i])), "bail": 3 if i == 0 else None} for i in short
        ]
        rows.append({"seed": 7, "r": 1000 + r, "eps": 0.0, "stage": "B", "idx": short, "res": res})
    meta = {
        "game_version": "v0.111.0",
        "character": "Ironclad",
        "ascension": 10,
        "checkpoint": "ck",
    }
    bank = pb.build_bank([m], [("pro", 0.0, (0.0, 1.0))], rows, meta, {"pro": 0.5612})
    assert bank["version"] == 1 and bank["feat_order"] == list(pb.FEAT_ORDER)
    assert bank["ascension"] == 10 and len(bank["generated"]) == 10
    (lv0,) = bank["levels"]
    assert {k: lv0[k] for k in ("id", "eps", "cal", "wr")} == {
        "id": "pro",
        "eps": 0.0,
        "cal": [0.0, 1.0],
        "wr": 0.5612,
    }
    assert lv0["inflation"] == pytest.approx(0.0, abs=0.01)  # stage A had no winner's curse here
    lv = bank["maps"][0]["levels"]["pro"]
    best = max(range(n), key=lambda i: true[i])
    assert lv["rank"][best] == 1
    assert lv["mean"][best] == pytest.approx(true[best], abs=0.01)
    assert len(lv["mean"]) == len(lv["d_best"]) == len(lv["rank"]) == n
    assert all(len(row) == len(pb.FEAT_ORDER) for row in bank["maps"][0]["feats"])


def test_level_win_rate_reads_the_free_arm(tmp_path):
    p = tmp_path / "probe.jsonl"
    rows = [
        {"arm": "free", "won": True},
        {"arm": "free", "won": False},
        {"arm": "free", "won": True},
        {"arm": "max_elites", "won": False},
    ]
    p.write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    assert pb.level_win_rate(str(p)) == pytest.approx(2 / 3)
    q = tmp_path / "empty.jsonl"
    q.write_text("", encoding="utf-8")
    assert pb.level_win_rate(str(q)) is None


# ── flowchart drill ──────────────────────────────────────────────────────────


def test_plan_steer_without_bail_keeps_to_the_line_at_low_hp():
    nodes = pb.node_map(FM)
    st = pb.PlanSteer([(0, 1), (1, 2), (2, 3), (2, 4)], nodes, bail=False)
    assert st.choose((2, 3), 20, 80, {(0, 4): 0, (2, 4): 1}, 3) == 1  # the elite, not the rest
    assert st.mode == "plan" and st.bail_floor is None


def test_flow_choose_takes_the_best_scoring_max_elite_path():
    mean = [0.50, 0.40, 0.45, 0.30]
    rank = [1, 3, 2, 4]
    elites = [2, 3, 1, 3]
    assert pb.flow_choose(mean, rank, elites) == (0, 1)


def test_flow_verdict_three_calls_and_close_calls():
    assert pb.flow_verdict(-0.01, 0.005, -0.005, 0.005) == ("safe", [])
    assert pb.flow_verdict(-0.10, 0.01, -0.01, 0.005) == ("bailable", [])
    assert pb.flow_verdict(-0.10, 0.01, -0.08, 0.01) == ("risky", [])
    # 1 SE from the safe line: calling it bail-able is a close call, not a miss
    assert pb.flow_verdict(-0.025, 0.01, -0.01, 0.005) == ("safe", ["bailable"])
    assert pb.flow_verdict(-0.10, 0.01, -0.035, 0.01) == ("risky", ["bailable"])


def test_survival_upside_splits_the_score_into_safety_times_value():
    cal = (0.0, 1.0)
    res = [{"v": 0.0}, {"v": None, "outcome": "lost"}, {"v": 0.0}, {"v": None, "outcome": "lost"}]
    surv, up = pb.survival_upside(res, cal)
    assert surv == pytest.approx(0.5) and up == pytest.approx(0.5)
    scores = [pb.rollout_score(r, cal) for r in res]
    assert surv * up == pytest.approx(sum(scores) / len(scores))
    assert pb.survival_upside([{"v": None, "outcome": "lost"}], cal) == (0.0, None)


def _flow_row(r, v_best, v_maxe_on, v_maxe_off, bail=None):
    def res(v, b=None):
        return {"v": v, "bail": b} if v is not None else {"v": None, "outcome": "lost", "bail": b}

    return {
        "seed": 7,
        "r": 2000 + r,
        "eps": 0.0,
        "stage": "F",
        "idx": [4, 1, 1, 4],
        "bails": [1, 1, 0, 0],
        "res": [res(v_best), res(v_maxe_on, bail), res(v_maxe_off), res(v_best)],
    }


def test_flow_entry_pairs_both_arms_against_the_best_plan():
    cal = (0.0, 1.0)
    # best plan scores 0.5 every time; the max-elite path scores 0.5 with the bail
    # but dies in a quarter of its no-bail runs
    rows = [
        _flow_row(r, 0.0, 0.0, None if r % 4 == 0 else 0.0, bail=5 if r % 4 == 0 else None)
        for r in range(16)
    ]
    e = pb.flow_entry(pb.flow_cells(rows, 7, 0.0), cal, 3)
    assert e is not None
    assert (e["best"], e["maxe"], e["elites"], e["n"]) == (4, 1, 3, 16)
    assert e["d_on"] == pytest.approx(0.0)
    assert e["d_off"] == pytest.approx(-0.125)
    assert e["verdict"] == "bailable"
    assert e["arms"]["maxe_off"]["surv"] == pytest.approx(0.75)
    assert e["arms"]["maxe_on"]["bail"] == pytest.approx(0.25)
    assert pb.flow_entry(pb.flow_cells(rows[:5], 7, 0.0), cal, 3) is None  # too few rollouts


def test_flow_plan_lists_four_arms_per_map_and_level():
    bank = {
        "feat_order": ["elites"],
        "levels": [{"id": "pro", "eps": 0.0}],
        "maps": [
            {
                "seed": 7,
                "feats": [[1], [3], [3]],
                "levels": {"pro": {"mean": [0.6, 0.4, 0.5], "rank": [1, 3, 2]}},
            }
        ],
    }
    assert pb.flow_plan(bank) == [
        {"seed": 7, "eps": 0.0, "idx": [0, 2, 2, 0], "bails": [1, 1, 0, 0]}
    ]


def test_build_bank_adds_safety_value_and_the_flow_entry():
    nodes = pb.node_map(FM)
    paths = pb.enumerate_paths(nodes, pb.start_coords(nodes, None))
    feats = [pb.features(pb.room_types(nodes, p)) for p in paths]
    m = {
        "seed": 7,
        "floor": 0,
        "hp": 80,
        "max_hp": 80,
        "gold": 99,
        "deck": [],
        "relics": [],
        "potions": [],
        "map": FM,
        "paths": paths,
        "feats": feats,
    }
    n = len(paths)
    rows = []
    for r in range(8):
        res = [{"v": 0.1 * i, "bail": None} for i in range(n)]
        rows.append(
            {"seed": 7, "r": r, "eps": 0.0, "stage": "A", "idx": list(range(n)), "res": res}
        )
    for r in range(8):
        res = [
            {"v": None, "outcome": "lost", "bail": None}
            if (i == 0 and r < 2)
            else {"v": 0.1 * i, "bail": None}
            for i in range(n)
        ]
        rows.append(
            {"seed": 7, "r": 1000 + r, "eps": 0.0, "stage": "B", "idx": list(range(n)), "res": res}
        )
    rows += [_flow_row(r, 0.0, 0.0, 0.0) for r in range(10)]
    meta = {"game_version": "v", "character": "Ironclad", "ascension": 10, "checkpoint": "ck"}
    lv = pb.build_bank([m], [("pro", 0.0, (0.0, 1.0))], rows, meta)["maps"][0]["levels"]["pro"]
    assert lv["surv"][0] == pytest.approx(0.75) and lv["surv"][1] == pytest.approx(1.0)
    assert lv["up"][1] == pytest.approx(pb.sigmoid(0.1), abs=1e-4)
    assert lv["flow"]["verdict"] == "safe" and lv["flow"]["n"] == 10


def test_flow_exits_and_bail_rooms():
    # Two columns. Plan: (0,0) M -> (0,1) M -> (0,2) E -> (0,3) R.
    # From (0,0) and (0,1) the other column leads to a rest site at (1,2).
    def node(t, *kids):
        return {"type": t, "children": [{"col": c, "row": r} for c, r in kids]}

    nodes = {
        (0, 0): node("Monster", (0, 1), (1, 1)),
        (0, 1): node("Monster", (0, 2), (1, 2)),
        (1, 1): node("Monster", (1, 2)),
        (1, 2): node("RestSite", (0, 3)),
        (0, 2): node("Elite", (0, 3)),
        (0, 3): node("RestSite"),
    }
    plan = [(0, 0), (0, 1), (0, 2), (0, 3)]
    assert pb.flow_exits(nodes, plan) == [(0, 0), (0, 1)]
    # no elite before the next rest site -> no exits
    assert pb.flow_exits(nodes, [(0, 0), (1, 1), (1, 2), (0, 3)]) == []
    assert pb.flow_bail_rooms(plan, {"1": 0.25, "9": 0.1}) == [[0, 1, 0.25]]


def _sc(means, ranks, paired=None):
    return [
        {"mean": m, "d_best": m - means[ranks.index(1)], "se_best": 0.01, "rank": r, "paired": p}
        for m, r, p in zip(means, ranks, paired or [True] * len(means), strict=True)
    ]


def _g_row(r, idx, vs):
    return {"seed": 7, "r": r, "eps": 0.0, "stage": "G", "idx": idx, "res": [{"v": v} for v in vs]}


def test_promote_best_grades_against_the_stronger_path_on_fresh_redeals():
    cal = (0.0, 1.0)  # rollout score = sigmoid(v): v = 0 -> 0.5
    # leader is path 0 (rank 1); path 2 has the highest stage-B mean
    sc = _sc([0.50, 0.45, 0.54], [1, 3, 2])
    v_up = math.log(0.6 / 0.4)  # 0.6
    rows = [_g_row(r, [0, 2], [0.0, v_up]) for r in range(10)]
    cells = pb.clean_cells(rows, 7, 0.0, "G")
    out, ref = pb.promote_best(sc, cells, cal)
    assert (ref["best"], ref["lead"]) == (2, 0)
    assert ref["g"] == pytest.approx(0.1)
    assert [s["rank"] for s in out] == [2, 3, 1]
    assert out[2]["d_best"] == pytest.approx(0.0) and out[2]["mean"] == pytest.approx(0.60)
    assert out[0]["d_best"] == pytest.approx(-0.1)
    assert out[1]["d_best"] == pytest.approx(-0.05 - 0.1)
    assert out[1]["se_best"] == pytest.approx(0.01)  # se_g is 0 here: hypot(0.01, 0)
    # the leader wins the fresh re-deals, too few of them, or no stage G: unchanged
    lose = [_g_row(r, [0, 2], [v_up, 0.0]) for r in range(10)]
    assert pb.promote_best(sc, pb.clean_cells(lose, 7, 0.0, "G"), cal) is None
    assert pb.promote_best(sc, cells[:5], cal) is None
    assert pb.promote_best(sc, [], cal) is None
    # the top path off the shortlist (unpaired) never replaces the leader
    assert pb.promote_best(_sc([0.50, 0.45, 0.54], [1, 3, 2], [1, 1, 0]), cells, cal) is None


def test_flow_entry_with_a_promoted_best_shifts_the_gaps():
    cal = (0.0, 1.0)
    rows = [_flow_row(r, 0.0, 0.0, 0.0) for r in range(16)]  # leader 4, max-elite 1: all tie
    ref = {"best": 2, "lead": 4, "g": 0.05, "se_g": 0.01, "surv": 0.9, "up": 0.6, "bail": 0.1}
    e = pb.flow_entry(pb.flow_cells(rows, 7, 0.0), cal, 3, ref)
    assert e["best"] == 2
    assert e["d_on"] == pytest.approx(-0.05) and e["se_on"] == pytest.approx(0.01)
    assert e["arms"]["best_on"]["mean"] == pytest.approx(0.55)
    assert e["arms"]["best_on"]["surv"] == pytest.approx(0.9)
    # the promoted path is the max-elite path itself: paired against it, gap 0
    e = pb.flow_entry(pb.flow_cells(rows, 7, 0.0), cal, 3, {**ref, "best": 1})
    assert e["best"] == 1 and e["d_on"] == pytest.approx(0.0) and e["se_on"] == pytest.approx(0.0)


def _line_nodes(types):
    rows = [[_node(0, k + 1, t, [(0, k + 2)])] for k, t in enumerate(types)]
    return pb.node_map({"rows": rows}), [(0, k + 1) for k in range(len(types))]


def test_count_points_matches_the_drills_rule():
    # same case as web/src/pathing/__tests__/count.test.ts
    nodes, path = _line_nodes(
        [
            "Monster",
            "Shop",
            "Unknown",
            "Monster",
            "Monster",
            "Elite",
            "Elite",
            "RestSite",
            "Elite",
            "RestSite",
        ]
    )
    assert pb.count_points(nodes, path) == 15 + 3 + 3 + 2 - 3 - 2
    nodes, path = _line_nodes(["Monster"] * 6 + ["Elite", "RestSite", "Elite", "RestSite"])
    assert pb.count_points(nodes, path) == 13


def test_count_entry_pairs_the_counts_pick_with_the_best_on_stage_g():
    cal = (0.0, 1.0)
    nodes = pb.node_map(FM)
    paths = pb.enumerate_paths(nodes, pb.start_coords(nodes, None))
    pts = [pb.count_points(nodes, p) for p in paths]
    pick = pts.index(max(pts))
    other = next(i for i in range(len(paths)) if i != pick)
    v = math.log(0.6 / 0.4)
    rows = [
        _g_row(r, sorted([pick, other]), [v if i == pick else 0.0 for i in sorted([pick, other])])
        for r in range(10)
    ]
    e = pb.count_entry(nodes, paths, other, pb.clean_cells(rows, 7, 0.0, "G"), cal)
    assert e["pick"] == pick and e["d"] == pytest.approx(0.1) and e["n"] == 10
    assert pb.count_entry(nodes, paths, pick, [], cal) == {
        "pick": pick,
        "d": 0.0,
        "se": 0.0,
        "n": 0,
    }
    assert pb.count_entry(nodes, paths, other, [], cal) is None


def test_count_entry_cross_fits_a_reference_chosen_among_rivals():
    cal = (0.0, 1.0)
    nodes = pb.node_map(FM)
    paths = pb.enumerate_paths(nodes, pb.start_coords(nodes, None))
    pts = [pb.count_points(nodes, p) for p in paths]
    pick = pts.index(max(pts))
    a, b = [i for i in range(len(paths)) if i != pick][:2]
    hi, lo = math.log(0.6 / 0.4), math.log(0.4 / 0.6)
    idx = sorted([pick, a, b])

    def row(r):
        v = {pick: 0.0, a: hi if r % 2 == 0 else lo, b: lo if r % 2 == 0 else hi}
        return _g_row(r, idx, [v[i] for i in idx])

    cells = pb.clean_cells([row(r) for r in range(12)], 7, 0.0, "G")
    # a wins the even re-deals, b the odd: each fold's choice loses on the other
    e = pb.count_entry(nodes, paths, a, cells, cal, [b])
    assert e["d"] == pytest.approx(0.1)
    assert pb.count_entry(nodes, paths, a, cells, cal)["d"] == pytest.approx(0.0)
