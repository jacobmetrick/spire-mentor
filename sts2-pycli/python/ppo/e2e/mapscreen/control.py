"""Cone+HP-only decoder control (Gate A, the cone-hardness certificate).

Asks: can a decoder that sees ONLY the eight move-level cone scalars
(``M_*`` on the OPT_MOVE tokens) plus the entry HP already solve HP-survival
routing on the structural HP-relevant subset? If yes the target is not
cone-hard and the map-encoding screen stops.

Alignment: the oracle labels a move by COLUMN. Each OPT_MOVE token of a stored
row is matched to a column of the record's ``moves`` list through ``X_POS``
(``col + 1``); the net's ``chosen`` action class is never used.

The decoder input is exactly ``DECODER_INPUTS``: no node token, edge, X_ROOM or
other per-node feature ever reaches it (``cone_features`` reads only the M_*
columns of OPT_MOVE tokens).
"""

from __future__ import annotations

import argparse
import json
import pathlib
from collections.abc import Sequence
from typing import Any

import numpy as np

from .oracle import HpModel, parse_dag, survival_move
from .subset import is_hp_relevant

CONE_NAMES: tuple[str, ...] = (
    "M_ELITE_MIN",
    "M_ELITE_MAX",
    "M_REST_MIN",
    "M_REST_MAX",
    "M_SHOP_MAX",
    "M_UNKNOWN_MAX",
    "M_FIGHTS_TO_REST",
    "M_ROWS_LEFT",
)
HP_NAMES: tuple[str, ...] = ("HP_ABS", "HP_FRAC")  # hp / 100, hp / max_hp
DECODER_INPUTS: tuple[str, ...] = CONE_NAMES + HP_NAMES
#: Fewer groups than this => no trustworthy held-out split (accuracy is in-sample).
MIN_GROUPS = 4
HP_SWEEP: tuple[float, ...] = tuple(np.linspace(0.1, 1.0, 10))  # entry HP / max_hp


def cone_features(rb: dict[str, np.ndarray], moves: Sequence[int]) -> np.ndarray:
    """``[len(moves), 8]`` cone scalars aligned to ``moves`` (columns) via X_POS.

    Reads only the M_* columns of OPT_MOVE tokens and X_POS to align them.
    """
    from .. import contracts as C

    sec, cat, cont = rb["sec"], rb["cat"], rb["cont"]
    idx = [C.XF[n] for n in CONE_NAMES]
    by_col: dict[int, np.ndarray] = {}
    for t in np.nonzero(sec == C.SEC["OPT_MOVE"])[0]:
        by_col[int(cat[t, C.XC["X_POS"]]) - 1] = cont[t, idx].astype(np.float32)
    return np.stack([by_col[int(c)] for c in moves])


def hp_features(hp: float, max_hp: float) -> np.ndarray:
    mhp = max(float(max_hp), 1.0)
    return np.asarray([hp / 100.0, hp / mhp], np.float32)


def decoder_inputs(cone: np.ndarray, hp: float, max_hp: float) -> np.ndarray:
    """``[n_moves, len(DECODER_INPUTS)]``: cone scalars + (shared) HP features."""
    h = np.broadcast_to(hp_features(hp, max_hp), (len(cone), len(HP_NAMES)))
    return np.concatenate([cone.astype(np.float32), h], axis=1)


def load_corpus(corpus_dir: str | pathlib.Path) -> list[dict[str, Any]]:
    """Records of every ``<seed>.npz``: ``group, full_map, cur, moves, max_hp, cone``."""
    from .collect import load_row

    recs: list[dict[str, Any]] = []
    for f in sorted(pathlib.Path(corpus_dir).glob("*.npz")):
        z = np.load(f, allow_pickle=False)
        for i in range(len(z["floor"])):
            moves = [int(c) for c in z["moves"][i] if c >= 0]
            if not moves:
                continue
            recs.append(
                {
                    "group": f.stem,
                    "full_map": str(z["full_map"][i]),
                    "cur": tuple(int(v) for v in z["cur"][i]),
                    "moves": moves,
                    "max_hp": int(z["max_hp"][i]),
                    "cone": cone_features(load_row(z, i), moves),
                }
            )
    return recs


def _examples(
    records: Sequence[dict[str, Any]], cost: HpModel, skipped: list[int] | None = None
) -> list[tuple[str, np.ndarray, int]]:
    """``(group, inputs[k, D], label_index)`` per HP-relevant record x swept HP."""
    out: list[tuple[str, np.ndarray, int]] = []
    for r in records:
        fm = json.loads(r["full_map"]) if isinstance(r["full_map"], str) else r["full_map"]
        dag = parse_dag(fm)
        cur = None if tuple(r["cur"]) == (-1, -1) else (int(r["cur"][0]), int(r["cur"][1]))
        if not is_hp_relevant(dag, cur):
            continue
        mhp = int(r["max_hp"])
        for f in HP_SWEEP:
            hp = max(1, round(f * mhp))
            col = survival_move(dag, cur, hp, mhp, cost)
            if col is None or col not in r["moves"]:
                if skipped is not None:
                    skipped[0] += 1
                continue
            out.append((str(r["group"]), decoder_inputs(r["cone"], hp, mhp), r["moves"].index(col)))
    return out


def _pack(ex: Sequence[tuple[str, np.ndarray, int]]) -> tuple[Any, Any, Any]:
    import torch

    k = max(len(x[1]) for x in ex)
    d = len(DECODER_INPUTS)
    X = np.zeros((len(ex), k, d), np.float32)
    M = np.zeros((len(ex), k), bool)
    for i, (_g, a, _y) in enumerate(ex):
        X[i, : len(a)] = a
        M[i, : len(a)] = True
    y = np.asarray([x[2] for x in ex], np.int64)
    return torch.from_numpy(X), torch.from_numpy(M), torch.from_numpy(y)


def _scorer(hidden: int) -> Any:
    import torch.nn as nn

    return nn.Sequential(
        nn.Linear(len(DECODER_INPUTS), hidden), nn.ReLU(), nn.Linear(hidden, hidden),
        nn.ReLU(), nn.Linear(hidden, 1),
    )  # fmt: skip


def _acc(net: Any, X: Any, M: Any, y: Any) -> float:
    import torch

    with torch.no_grad():
        s = net(X).squeeze(-1).masked_fill(~M, float("-inf"))
        return float((s.argmax(1) == y).float().mean())


def split_groups(groups: Sequence[str], test_frac: float, seed: int) -> tuple[set[str], bool]:
    """``(test_groups, held_out)``: the group-held-out split shared by Gate A and B."""
    rng = np.random.default_rng(seed)
    test_g = set(rng.permutation(sorted(groups))[: round(len(groups) * test_frac)])
    return test_g, len(groups) >= MIN_GROUPS and 0 < len(test_g) < len(groups)


def evaluate(
    records: Sequence[dict[str, Any]],
    cost: HpModel,
    *,
    hiddens: Sequence[int] = (16, 64),
    seeds: int = 3,
    steps: int = 400,
    test_frac: float = 0.3,
    seed: int = 0,
) -> dict[str, Any]:
    """Fit on a group-held-out split; report accuracy and baselines (HP-relevant subset)."""
    import torch

    skipped = [0]
    ex = _examples(records, cost, skipped)
    if not ex:
        raise ValueError("no HP-relevant records")
    groups = sorted({g for g, _a, _y in ex})
    test_g, held_out = split_groups(groups, test_frac, seed)
    tr = [e for e in ex if (e[0] not in test_g if held_out else True)]
    te = [e for e in ex if (e[0] in test_g if held_out else True)]
    Xt, Mt, yt = _pack(tr)
    Xe, Me, ye = _pack(te)
    best: tuple[float, float, int, int] | None = None  # (test, train, hidden, seed)
    for h in hiddens:
        for sd in range(seeds):
            torch.manual_seed(seed + sd)
            net = _scorer(h)
            opt = torch.optim.Adam(net.parameters(), lr=1e-2)
            for _ in range(steps):
                opt.zero_grad()
                sc = net(Xt).squeeze(-1).masked_fill(~Mt, float("-inf"))
                torch.nn.functional.cross_entropy(sc, yt).backward()
                opt.step()
            cand = (_acc(net, Xe, Me, ye), _acc(net, Xt, Mt, yt), h, sd)
            if best is None or cand[0] > best[0]:
                best = cand
    assert best is not None
    acc, train_acc = best[0], best[1]
    chance = float(np.mean([1.0 / len(e[1]) for e in te]))
    return {
        "accuracy": acc,  # MAX held-out over the hidden-size x seed sweep
        "train_accuracy": train_acc,
        "best_hidden": best[2],
        "best_seed": best[3],
        "n_fits": len(hiddens) * seeds,
        "n_skipped": skipped[0],
        "n_labelled": len(ex),
        "oracle_ceiling": 1.0,  # the oracle agrees with itself
        "ratio_to_oracle": acc,
        "chance": chance,
        "n_train": len(tr),
        "n_test": len(te),
        "n_groups": len(groups),
        "held_out_groups": held_out,
        "inputs": list(DECODER_INPUTS),
    }


def cone_hp_accuracy(records: Sequence[dict[str, Any]], cost: HpModel, **kw: Any) -> float:
    """Routing accuracy of a cone+HP-only decoder on the HP-relevant subset."""
    return float(evaluate(records, cost, **kw)["accuracy"])


def main(argv: Sequence[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description="Gate A: cone+HP-only decoder control")
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--threshold", type=float, default=0.95)
    a = ap.parse_args(argv)
    res = evaluate(load_corpus(a.corpus), HpModel())
    res["threshold"] = a.threshold
    if not res["held_out_groups"]:
        res["INVALID"] = "accuracy is in-sample (too few groups); collect more seeds"
        res["decision"] = "INSUFFICIENT_DATA"
    else:
        res["decision"] = (
            "STOP: not cone-hard" if res["ratio_to_oracle"] >= a.threshold else "PROCEED: cone-hard"
        )
    p = pathlib.Path(a.out)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(res, indent=2), encoding="utf-8")
    print(json.dumps(res, indent=2))


if __name__ == "__main__":
    main()
