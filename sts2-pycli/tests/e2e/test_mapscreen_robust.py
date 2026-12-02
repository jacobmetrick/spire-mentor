"""Robustness pass of the map-encoding screen: knobs, bootstrap CIs, flip subset, cone depth."""

from __future__ import annotations

import json
import pathlib

import numpy as np
import pytest
from ppo.e2e.mapscreen import compare as CMP
from ppo.e2e.mapscreen import conedepth as CD
from ppo.e2e.mapscreen import train as T
from ppo.e2e.mapscreen.net import make_net
from ppo.e2e.mapscreen.oracle import MAX_MAPNODES
from test_mapscreen_train import _corpus, _map, _node


def _n_params(net) -> int:
    return sum(p.numel() for p in net.parameters())


# --- 1. knobs ---------------------------------------------------------------------------


def test_gnn_rounds_and_dim_change_the_net() -> None:
    base = make_net("gnn", dim=16, layers=2, heads=2)
    assert len(base.upd) == 2  # default: rounds == layers (existing results reproduce)
    more = make_net("gnn", dim=16, layers=2, heads=2, rounds=6)
    assert len(more.upd) == 6 and _n_params(more) > _n_params(base)
    wide = make_net("gnn", dim=64, layers=2, heads=2)
    assert _n_params(wide) > _n_params(base)
    # rounds only affects the gnn; transformer arms ignore it
    a, b = make_net("baseline", 16, 1, 2), make_net("baseline", 16, 1, 2, rounds=9)
    assert _n_params(a) == _n_params(b)


def test_dim_layers_heads_change_transformer() -> None:
    assert _n_params(make_net("baseline", 64, 1, 4)) > _n_params(make_net("baseline", 16, 1, 4))
    assert _n_params(make_net("baseline", 16, 3, 2)) > _n_params(make_net("baseline", 16, 1, 2))


def test_cli_exposes_knobs() -> None:
    a = T.build_parser().parse_args(
        [
            "--corpus",
            "c",
            "--out",
            "o",
            "--dim",
            "96",
            "--layers",
            "3",
            "--heads",
            "8",
            "--rounds",
            "7",
        ]
    )
    assert (a.dim, a.layers, a.heads, a.rounds) == (96, 3, 8, 7)
    d = T.build_parser().parse_args(["--corpus", "c", "--out", "o"])
    assert (d.dim, d.layers, d.heads, d.rounds) == (32, 2, 4, None)


# --- 3. paired group bootstrap ------------------------------------------------------------


def test_bootstrap_known_delta_zero_variance() -> None:
    # 10 groups x 20 examples; the arm fixes exactly 2 of the 20 baseline misses in EVERY group
    groups = [f"g{g}" for g in range(10) for _ in range(20)]
    base = np.tile(np.arange(20) < 10, 10)  # 50%
    arm = np.tile(np.arange(20) < 12, 10)  # 60%
    r = CMP.paired_bootstrap_ci({"baseline": base, "a": arm}, groups, n_boot=500)
    assert set(r) == {"a"}
    assert r["a"]["delta"] == pytest.approx(0.1)
    assert r["a"]["lo"] == pytest.approx(0.1) and r["a"]["hi"] == pytest.approx(0.1)


def test_bootstrap_resamples_groups_not_examples() -> None:
    # Delta is +1 in half the groups and -1 in the other half (mean 0). Resampling
    # EXAMPLES would give a razor-thin CI; resampling GROUPS must give a wide one.
    groups = [f"g{g}" for g in range(10) for _ in range(30)]
    base = np.array([g % 2 == 0 for g in range(10) for _ in range(30)])
    arm = ~base
    r = CMP.paired_bootstrap_ci({"baseline": base, "a": arm}, groups, n_boot=2000)["a"]
    assert r["delta"] == pytest.approx(0.0)
    assert r["lo"] < -0.3 and r["hi"] > 0.3


def test_bootstrap_ci_contains_null_and_is_deterministic() -> None:
    rng = np.random.default_rng(1)
    groups = [f"g{g}" for g in range(40) for _ in range(10)]
    base = rng.random(400) < 0.6
    arm = rng.random(400) < 0.6
    a = CMP.paired_bootstrap_ci({"baseline": base, "x": arm}, groups, n_boot=1000)["x"]
    b = CMP.paired_bootstrap_ci({"baseline": base, "x": arm}, groups, n_boot=1000)["x"]
    assert a == b and a["lo"] < 0 < a["hi"]


def test_bootstrap_rejects_misaligned() -> None:
    with pytest.raises(ValueError):
        CMP.paired_bootstrap_ci({"baseline": [True, False], "a": [True]}, ["g", "g"])


# --- 4. HP-flip subset ---------------------------------------------------------------------


def test_flip_selection_on_known_flipping_record() -> None:
    from ppo.e2e.mapscreen.control import HP_SWEEP  # noqa: F401  (sweep the labels span)
    from ppo.e2e.mapscreen.oracle import HpModel

    recs = _corpus(2)
    skipped = [0]
    ex = T._label_examples(recs, HpModel(), skipped)
    # Rest->Elite vs Elite->Rest at 80 max HP: low HP must take the rest, full HP the
    # elite-first branch (it heals after the fight), so the label flips across the sweep.
    labels_by_rec: dict[int, set[int]] = {}
    for ri, _hp, _m, lab in ex:
        labels_by_rec.setdefault(ri, set()).add(lab)
    assert all(len(v) == 2 for v in labels_by_rec.values())
    assert T.flip_records(ex) == set(labels_by_rec)


def test_flip_selection_excludes_constant_label() -> None:
    ex = [(0, 10, 80, 1), (0, 40, 80, 1), (1, 10, 80, 0), (1, 70, 80, 1)]
    assert T.flip_records(ex) == {1}


@pytest.mark.slow
def test_train_arm_reports_flip_and_aligned_examples() -> None:
    cfg = T.TrainConfig(dim=16, layers=1, heads=2, epochs=30, batch=64, seeds=1)
    a = T.train_arm("baseline", _corpus(), cfg)
    g = T.train_arm(
        "gnn",
        _corpus(),
        T.TrainConfig(dim=16, layers=1, heads=2, epochs=30, batch=64, seeds=1, rounds=3),
    )
    assert a.n_flip > 0 and 0.0 <= a.flip_accuracy <= 1.0
    ka = [e[:3] for e in a.held_out_examples]
    kg = [e[:3] for e in g.held_out_examples]
    assert ka == kg and len(ka) == a.n_test  # same split, same order
    assert "held_out_examples" not in a.to_dict()


@pytest.mark.slow
def test_compare_emits_json(tmp_path: pathlib.Path) -> None:
    cfg = T.TrainConfig(dim=16, layers=1, heads=2, epochs=20, batch=64, seeds=1)
    out = CMP.compare(["baseline", "gnn"], _corpus(), cfg, n_boot=100)
    assert out["config"]["dim"] == 16
    base, gnn = out["arms"]["baseline"], out["arms"]["gnn"]
    for k in ("accuracy", "train_accuracy", "accuracy_eighth", "flip_accuracy", "n_flip"):
        assert k in base and k in gnn
    assert "ci_vs_baseline" not in base
    assert set(gnn["ci_vs_baseline"]) == {"delta", "lo", "hi"}
    json.dumps(out)


# --- 2. cone depth ---------------------------------------------------------------------------


def _chain_map(rows: int, width: int) -> dict:
    """``width`` parallel columns, ``rows`` rows deep, from a single start node at row 0."""
    nodes = [_node(0, 0, "Monster", [(c, 1) for c in range(width)])]
    for r in range(1, rows + 1):
        for c in range(width):
            nodes.append(_node(c, r, "Monster", [(c, r + 1)] if r < rows else []))
    fm: dict = {"current_coord": {"col": 0, "row": 0}, "rows": []}
    for r in range(rows + 1):
        fm["rows"].append([n for n in nodes if n["row"] == r])
    return fm


def test_conedepth_uncapped_and_capped() -> None:
    small = _chain_map(rows=5, width=2)  # 10 cone nodes: not truncated, depth 5
    big = _chain_map(rows=20, width=4)  # 80 > 40: truncated at row 10 (40/4), depth 10
    s = CD.cone_depth_stats([small, small, big])
    assert s["n"] == 3 and s["n_cap_hit"] == 1
    assert s["cap_hit_frac"] == pytest.approx(1 / 3)
    assert s["depth_hist"] == {5: 2, 10: 1}
    assert s["depth_max"] == 10
    assert s["depth_capped_hist"] == {10: 1}
    assert MAX_MAPNODES == 40


def test_conedepth_fork_map() -> None:
    s = CD.cone_depth_stats([_map("RestSite", "Elite")])
    assert s["n_cap_hit"] == 0 and s["depth_hist"] == {2: 1}


def test_conedepth_cli_reads_corpus(tmp_path: pathlib.Path) -> None:
    fm = _map("RestSite", "Elite")
    recs = _corpus(1)
    np.savez(
        tmp_path / "1.npz",
        full_map=np.array([recs[0]["full_map"]]),
    )
    out = tmp_path / "o.json"
    CD.main(["--corpus", str(tmp_path), "--out", str(out)])
    assert json.loads(out.read_text())["n"] == 1
    assert fm  # keep helper used


def test_bootstrap_accepts_soft_seed_averaged_correctness() -> None:
    groups = [f"g{g}" for g in range(5) for _ in range(4)]
    base = np.full(20, 0.5)
    arm = np.full(20, 0.75)
    r = CMP.paired_bootstrap_ci({"baseline": base, "a": arm}, groups, n_boot=100)["a"]
    assert r["delta"] == pytest.approx(0.25) and r["lo"] == pytest.approx(0.25)


@pytest.mark.slow
def test_accuracy_is_mean_over_seeds_not_max() -> None:
    cfg = T.TrainConfig(dim=16, layers=1, heads=2, epochs=15, batch=64, seeds=3)
    r = T.train_arm("baseline", _corpus(), cfg)
    corr = np.array([e[3] for e in r.held_out_examples])
    assert r.accuracy == pytest.approx(corr.mean())
    assert ((corr * 3).round() == corr * 3).all()  # multiples of 1/seeds


@pytest.mark.slow
def test_compare_flags_in_sample_set() -> None:
    cfg = T.TrainConfig(dim=16, layers=1, heads=2, epochs=5, batch=64, seeds=1)
    out = CMP.compare(["baseline", "gnn"], _corpus(2), cfg, n_boot=10)
    assert out["decision"] == "INSUFFICIENT_DATA" and "INVALID" in out
    assert "ci_vs_baseline" not in out["arms"]["gnn"]
