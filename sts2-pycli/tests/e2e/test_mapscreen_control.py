"""Cone+HP-only decoder control (map-encoding screen, Task 4 / Gate A)."""

from __future__ import annotations

import json

import numpy as np
import pytest
from ppo.e2e import contracts as C
from ppo.e2e.mapscreen import control as K
from ppo.e2e.mapscreen.oracle import HpModel


def _node(col: int, row: int, typ: str, kids: list[tuple[int, int]]) -> dict:
    return {
        "col": col,
        "row": row,
        "type": typ,
        "children": [{"col": c, "row": r} for c, r in kids],
    }


def _map(left_first: str, right_first: str) -> dict:
    """Start (1,0); left (0,1) and right (2,1) branches, each 2 rows deep."""
    other = {"RestSite": "Elite", "Elite": "RestSite"}
    return {
        "current_coord": {"col": 1, "row": 0},
        "rows": [
            [_node(1, 0, "Monster", [(0, 1), (2, 1)])],
            [_node(0, 1, left_first, [(0, 2)]), _node(2, 1, right_first, [(2, 2)])],
            [
                _node(0, 2, other.get(left_first, "Monster"), []),
                _node(2, 2, other.get(right_first, "Monster"), []),
            ],
        ],
    }


def _row(cones: list[list[float]], cols: list[int], junk: float = 0.0) -> dict:
    """A minimal stored row: STATE token, OPT_MOVE tokens, plus a MAPNODE token."""
    n = len(cols) + 2
    cat = np.zeros((n, C.N_CAT), np.int16)
    cont = np.full((n, C.N_CONT), junk, np.float16)
    sec = np.zeros(n, np.int8)
    for t, (col, cone) in enumerate(zip(cols, cones, strict=True), start=1):
        sec[t] = C.SEC["OPT_MOVE"]
        cat[t, C.XC["X_POS"]] = col + 1
        cat[t, C.XC["X_ROOM"]] = 3 + int(junk)
        for name, v in zip(K.CONE_NAMES, cone, strict=True):
            cont[t, C.XF[name]] = v
    sec[n - 1] = C.SEC["MAPNODE"]  # node token: must never reach the decoder
    cont[n - 1, C.XF["N_COL"]] = 0.9
    return {"cat": cat, "cont": cont, "sec": sec}


def _corpus() -> list[dict]:
    recs = []
    for g in range(12):
        for lf, rt, cl, cr in (
            ("RestSite", "Elite", [0, 1, 0, 1, 0, 0, 1, 0.1], [1, 1, 0, 0, 0, 0, 0, 0.1]),
            ("Elite", "RestSite", [1, 1, 0, 0, 0, 0, 0, 0.1], [0, 1, 0, 1, 0, 0, 1, 0.1]),
        ):
            fm = _map(lf, rt)
            rb = _row([cl, cr], [0, 2])
            recs.append(
                {
                    "group": f"g{g}",
                    "full_map": json.dumps(fm),
                    "cur": (1, 0),
                    "moves": [0, 2],
                    "max_hp": 80,
                    "cone": K.cone_features(rb, [0, 2]),
                }
            )
    return recs


def test_control_runs_and_scores() -> None:
    acc = K.cone_hp_accuracy(_corpus(), HpModel())
    assert 0.0 <= acc <= 1.0
    res = K.evaluate(_corpus(), HpModel())
    assert res["n_test"] > 0 and res["held_out_groups"]


def test_irrelevant_records_excluded() -> None:
    fm = _map("Monster", "Monster")  # no rest/elite contrast anywhere first
    rec = {
        "group": "x", "full_map": json.dumps(fm), "cur": (1, 0), "moves": [0, 2],
        "max_hp": 80, "cone": np.zeros((2, 8), np.float32),
    }  # fmt: skip
    with pytest.raises(ValueError):
        K.evaluate([rec], HpModel())


def test_control_cannot_cheat() -> None:
    # Declared inputs are exactly cone + HP.
    assert K.DECODER_INPUTS == K.CONE_NAMES + K.HP_NAMES
    assert len(K.CONE_NAMES) == 8 and all(n.startswith("M_") for n in K.CONE_NAMES)
    assert len(K.HP_NAMES) == 2
    # The scorer's input width is exactly that.
    assert K._scorer(8)[0].in_features == len(K.DECODER_INPUTS)
    # Everything else in the row (node tokens, X_ROOM, non-M_ cont) is invisible.
    cones = [[0, 1, 0, 1, 0, 0, 1, 0.1], [1, 1, 0, 0, 0, 0, 0, 0.1]]
    a = K.cone_features(_row(cones, [0, 2], junk=0.0), [0, 2])
    b = K.cone_features(_row(cones, [0, 2], junk=1.0), [0, 2])
    # junk fills every cont column of every token, so only M_* of OPT_MOVE may be read.
    assert a.shape == (2, 8)
    assert np.allclose(a, b)
    # alignment by X_POS: reversed column order returns reversed rows
    rev = K.cone_features(_row(cones, [0, 2]), [2, 0])
    assert np.allclose(rev, a[::-1])
    x = K.decoder_inputs(a, 40, 80)
    assert x.shape == (2, len(K.DECODER_INPUTS))
    assert np.allclose(x[:, 8], 0.4) and np.allclose(x[:, 9], 0.5)


def test_fit_sweep_reports_train_and_skips() -> None:
    res = K.evaluate(_corpus(), HpModel(), hiddens=(8, 16), seeds=2, steps=100)
    assert res["n_fits"] == 4
    assert 0.0 <= res["train_accuracy"] <= 1.0
    assert res["n_skipped"] == 0 and res["n_labelled"] > 0
    bad = _corpus()
    for r in bad:
        r["moves"] = [5, 6]  # columns the oracle never returns -> all skipped
    with pytest.raises(ValueError):
        K.evaluate(bad, HpModel())


def test_main_insufficient_data(tmp_path, monkeypatch) -> None:
    few = [r for r in _corpus() if r["group"] in ("g0", "g1", "g2")]  # 3 groups -> no held-out
    monkeypatch.setattr(K, "load_corpus", lambda _d: few)
    out = tmp_path / "g.json"
    K.main(["--corpus", "x", "--out", str(out)])
    res = json.loads(out.read_text(encoding="utf-8"))
    assert res["decision"] == "INSUFFICIENT_DATA" and "INVALID" in res
    monkeypatch.setattr(K, "load_corpus", lambda _d: _corpus())
    K.main(["--corpus", "x", "--out", str(out)])
    res = json.loads(out.read_text(encoding="utf-8"))
    assert res["decision"] != "INSUFFICIENT_DATA" and "INVALID" not in res
