"""Per-arm train/eval harness for the map-encoding screen (Gate B).

Same task and eval protocol as Gate A (``control``): label by COLUMN via
``survival_move``, predict which of the record's ``moves`` columns is
survival-optimal (OPT_MOVE tokens aligned to columns via ``X_POS``; the net's
action-class ``chosen`` is never used), on the structural HP-relevant subset,
group-held-out split, entry-HP sweep, max-over-seeds accuracy. The difference:
the arm net sees the MAPNODE tokens, not just the eight cone scalars.

Entry HP is swept by rewriting the STATE token's HP features (the same three
scalars ``collect.edit_hp`` rewrites) and re-encoding with the arm net: no
champion re-forward, no graft.
"""

from __future__ import annotations

import argparse
import json
import pathlib
from collections.abc import Sequence
from dataclasses import asdict, dataclass, field
from typing import Any

import numpy as np

from .control import CONE_NAMES, HP_SWEEP, split_groups
from .net import (
    EDGE_FEATURES,
    FEATURES,
    N_FEAT,
    R5B_FEATURES,
    T_MOVE,
    T_NODE,
    T_PAD,
    T_STATE,
    make_net,
)
from .oracle import HpModel, parse_dag, survival_move
from .r5b import check_alignment, node_aggregates
from .subset import is_hp_relevant

__all__ = ["CONE_NAMES", "FEATURES", "ArmResult", "TrainConfig", "train_arm"]

_FI = {n: i for i, n in enumerate(FEATURES)}


@dataclass
class TrainConfig:
    dim: int = 32
    layers: int = 2
    heads: int = 4
    rounds: int | None = None  # gnn message-passing rounds; None = ``layers``
    epochs: int = 40
    batch: int = 256
    lr: float = 3e-3
    seeds: int = 3
    test_frac: float = 0.3
    seed: int = 0
    eighth: int = 8  # sample-efficiency arm trains on 1/eighth of the train records


@dataclass
class ArmResult:
    arm: str
    accuracy: float  # held-out, MEAN over seeds
    train_accuracy: float
    accuracy_eighth: float | None  # held-out at 1/8 of the training records
    train_accuracy_eighth: float | None
    chance: float
    n_labelled: int
    n_skipped: int
    n_train: int
    n_train_eighth: int
    n_test: int
    n_groups: int
    held_out_groups: bool
    value_ev: float | None = None  # not measured by the baseline arm
    oracle_ceiling: float = 1.0
    # Held-out accuracy on decisions whose oracle move changes across the HP sweep.
    flip_accuracy: float | None = None
    n_flip: int = 0
    # Per held-out example ``(group, record_idx, hp, correct, is_flip)``; correct = fraction of seeds right,
    # in split order (identical across arms for the same corpus + config).
    held_out_examples: list[tuple[str, int, int, float, bool]] = field(
        default_factory=list, repr=False
    )

    def to_dict(self) -> dict[str, Any]:
        d = asdict(self)
        d.pop("held_out_examples")  # per-example dump is for analysis, not the JSON summary
        return d


def with_hp(x: np.ndarray, hp: float, max_hp: float) -> np.ndarray:
    """Copy of token features with the STATE token's HP scalars set (as ``edit_hp``)."""
    mhp = max(float(max_hp), 1.0)
    y = x.copy()
    y[0, _FI["HP_ABS"]] = hp / 100.0
    y[0, _FI["MAXHP"]] = mhp / 100.0
    y[0, _FI["HP_FRAC"]] = hp / mhp
    return y


def make_record(
    group: str, full_map: Any, rb: dict[str, np.ndarray], moves: Sequence[int], max_hp: int,
    cur: tuple[int, int] | None = None,
) -> dict[str, Any]:  # fmt: skip
    """Compact record from a stored row: STATE + MAPNODE + OPT_MOVE tokens only.

    ``move_tok[j]`` is the token of ``moves[j]``, aligned through ``X_POS``.
    """
    from .. import contracts as C

    sec, cat, cont = rb["sec"], rb["cat"], rb["cont"].astype(np.float32)
    state = np.nonzero(sec == C.SEC["RUNCTX"])[0]
    if len(state) == 0:
        raise ValueError("row has no STATE/RUNCTX token")
    keep = [int(state[0])]
    node_toks = [int(t) for t in np.nonzero(sec == C.SEC["MAPNODE"])[0]]
    keep += node_toks
    keep += [int(t) for t in np.nonzero(sec == C.SEC["OPT_MOVE"])[0]]
    x = np.zeros((len(keep), N_FEAT), np.float32)
    # R5b: per-node route aggregates, tokenizer cone order; alignment verified loudly.
    fm_d = json.loads(full_map) if isinstance(full_map, str) else full_map
    dag = parse_dag(fm_d)
    check_alignment(
        np.asarray([[cont[t, C.XF["N_COL"]], cont[t, C.XF["N_ROW_OFF"]]] for t in node_toks]
                   ).reshape(-1, 2),
        dag, dag.start[1] if dag.start is not None else -1)  # fmt: skip
    agg = node_aggregates(fm_d, dag)
    r_cols = [_FI[n] for n in R5B_FEATURES]
    edge_x, edges = edge_features(dag)
    e_cols = [_FI[n] for n in EDGE_FEATURES]
    dest = {k[0]: k for k in dag.start_children}
    room = np.zeros(len(keep), np.int64)
    ttype = np.zeros(len(keep), np.int64)
    by_col: dict[int, int] = {}
    for i, t in enumerate(keep):
        room[i] = int(cat[t, C.XC["X_ROOM"]])
        s = int(sec[t])
        if s == C.SEC["RUNCTX"]:
            ttype[i] = T_STATE
            for n, k in (("HP_ABS", "R_HP"), ("HP_FRAC", "R_HP_FRAC"), ("MAXHP", "R_MAXHP")):
                x[i, _FI[n]] = cont[t, C.XF[k]]
        elif s == C.SEC["MAPNODE"]:
            ttype[i] = T_NODE
            for n in ("N_ROW_OFF", "N_COL", "N_NEXT", "N_PATHS"):
                x[i, _FI[n]] = cont[t, C.XF[n]]
            x[i, r_cols] = agg[node_toks.index(t)]
            x[i, e_cols] = edge_x[node_toks.index(t)]
        else:
            ttype[i] = T_MOVE
            col = int(cat[t, C.XC["X_POS"]]) - 1
            by_col[col] = i
            x[i, _FI["N_COL"]] = col / 6.0  # same scale as a node's column
            for n in CONE_NAMES:
                x[i, _FI[n]] = cont[t, C.XF[n]]
    return {
        "group": str(group),
        "full_map": full_map if isinstance(full_map, str) else json.dumps(full_map),
        "cur": tuple(cur) if cur is not None else _cur(full_map),
        "moves": [int(c) for c in moves],
        "max_hp": int(max_hp),
        "x": x,
        "room": room,
        "ttype": ttype,
        # parent->child pairs of indices into x / ttype (STATE = 0, MAPNODE k = 1 + k).
        "edges": edges,
        "move_tok": np.asarray([by_col[int(c)] for c in moves], np.int64),
        # token of each move's DESTINATION node (first-row child at that column);
        # the move token itself when that node fell outside the cone. The move
        # tokens are not in ``edges``: the gnn arm scores a move by this node.
        "move_dest": np.asarray(
            [1 + dag.cone.index(dest[int(c)]) if int(c) in dest else by_col[int(c)] for c in moves],
            np.int64,
        ),
    }


MAX_CHILDREN = 3  # STS2 map nodes have at most 3 children (slots beyond are masked)


def edge_features(dag: Any) -> tuple[np.ndarray, np.ndarray]:
    """Per cone node ``[E_NCHILD, (dx, dy) x3]`` and the parent->child index pairs.

    Offsets are ``(child_col - col) / 6`` and ``(child_row - row) / 17`` (the
    N_COL / N_ROW_OFF scales), children (cone-only) sorted by column; a missing
    slot is 0/0 (a real child always has dy > 0). The pairs index the MAPNODE
    tokens as record positions ``1 + cone index`` (STATE is token 0).
    """
    pos = {k: i for i, k in enumerate(dag.cone)}
    feats = np.zeros((len(dag.cone), 1 + 2 * MAX_CHILDREN), np.float32)
    pairs: list[tuple[int, int]] = []
    for i, k in enumerate(dag.cone):
        kids = sorted(dag.children.get(k, []))
        if len(kids) > MAX_CHILDREN:
            raise ValueError(f"node {k} has {len(kids)} children > {MAX_CHILDREN}")
        feats[i, 0] = len(kids) / MAX_CHILDREN
        for j, c in enumerate(kids):
            feats[i, 1 + 2 * j] = (c[0] - k[0]) / 6.0
            feats[i, 2 + 2 * j] = (c[1] - k[1]) / 17.0
            pairs.append((1 + i, 1 + pos[c]))
    return feats, np.asarray(pairs, np.int64).reshape(-1, 2)


def _cur(full_map: Any) -> tuple[int, int]:
    fm = json.loads(full_map) if isinstance(full_map, str) else full_map
    c = fm.get("current_coord")
    return (int(c["col"]), int(c["row"])) if c else (-1, -1)


def load_corpus(corpus_dir: str | pathlib.Path) -> list[dict[str, Any]]:
    """Records of every ``<seed>.npz`` (same layout ``control.load_corpus`` reads)."""
    from .collect import load_row

    recs: list[dict[str, Any]] = []
    for f in sorted(pathlib.Path(corpus_dir).glob("*.npz")):
        z = np.load(f, allow_pickle=False)
        for i in range(len(z["floor"])):
            moves = [int(c) for c in z["moves"][i] if c >= 0]
            if not moves:
                continue
            fm = str(z["full_map"][i])
            recs.append(
                make_record(
                    f.stem,
                    fm,
                    load_row(z, i),
                    moves,
                    int(z["max_hp"][i]),
                    cur=tuple(int(v) for v in z["cur"][i]),
                )
            )
    return recs


def _label_examples(
    records: Sequence[dict[str, Any]], cost: HpModel, skipped: list[int]
) -> list[tuple[int, int, int, int]]:
    """``(record_idx, hp, max_hp, label_index)`` per HP-relevant record x swept HP."""
    out: list[tuple[int, int, int, int]] = []
    for ri, r in enumerate(records):
        dag = parse_dag(json.loads(r["full_map"]))
        cur = None if tuple(r["cur"]) == (-1, -1) else (int(r["cur"][0]), int(r["cur"][1]))
        if not is_hp_relevant(dag, cur):
            continue
        mhp = int(r["max_hp"])
        for f in HP_SWEEP:
            hp = max(1, round(f * mhp))
            col = survival_move(dag, cur, hp, mhp, cost)
            if col is None or col not in r["moves"]:
                skipped[0] += 1
                continue
            out.append((ri, hp, mhp, r["moves"].index(col)))
    return out


def flip_records(ex: Sequence[tuple[int, int, int, int]]) -> set[int]:
    """Record indices whose oracle label differs somewhere across the swept entry HPs.

    These are the decisions where HP-conditioning matters; labels are the oracle's
    deterministic ``survival_move`` column index, so no extra oracle calls are needed.
    """
    seen: dict[int, set[int]] = {}
    for ri, _hp, _mhp, lab in ex:
        seen.setdefault(ri, set()).add(lab)
    return {ri for ri, labs in seen.items() if len(labs) > 1}


def _pack(records: Sequence[dict[str, Any]], ex: Sequence[tuple[int, int, int, int]]) -> Any:
    import torch

    t = max(len(records[e[0]]["ttype"]) for e in ex)
    k = max(len(records[e[0]]["move_tok"]) for e in ex)
    X = np.zeros((len(ex), t, N_FEAT), np.float32)
    R = np.zeros((len(ex), t), np.int64)
    Tt = np.full((len(ex), t), T_PAD, np.int64)
    MT = np.full((len(ex), k), -1, np.int64)
    DT = np.zeros((len(ex), k), np.int64)
    A = np.zeros((len(ex), t, t), np.uint8)  # parent->child adjacency
    y = np.zeros(len(ex), np.int64)
    for i, (ri, hp, mhp, lab) in enumerate(ex):
        r = records[ri]
        n = len(r["ttype"])
        X[i, :n] = with_hp(r["x"], hp, mhp)
        R[i, :n] = r["room"]
        Tt[i, :n] = r["ttype"]
        MT[i, : len(r["move_tok"])] = r["move_tok"]
        DT[i, : len(r["move_dest"])] = r["move_dest"]
        if len(r["edges"]):
            A[i, r["edges"][:, 0], r["edges"][:, 1]] = 1
        y[i] = lab
    return tuple(torch.from_numpy(a) for a in (X, R, Tt, MT, A, DT, y))


def _scores(net: Any, X: Any, R: Any, Tt: Any, MT: Any, A: Any, DT: Any) -> Any:
    if getattr(net, "graph", False):
        s = net(X, R, Tt, A, MT.clamp(min=0), DT)
    else:
        s = net(X, R, Tt).gather(1, MT.clamp(min=0))
    return s.masked_fill(MT < 0, float("-inf"))


def _pick_device() -> Any:
    """CUDA when available (``MAPSCREEN_CPU=1`` forces CPU). Small nets; GPU is ~50x."""
    import os

    import torch

    if os.environ.get("MAPSCREEN_CPU") == "1" or not torch.cuda.is_available():
        return torch.device("cpu")
    return torch.device("cuda")


def _correct(net: Any, data: Any, bs: int = 2048) -> np.ndarray:
    import torch

    *feats, y = data
    net.eval()
    outs = []
    with torch.no_grad():
        for i in range(0, len(y), bs):
            sl = slice(i, i + bs)
            s = _scores(net, *(a[sl] for a in feats))
            outs.append((s.argmax(1) == y[sl]).cpu())
    return torch.cat(outs).numpy() if outs else np.zeros(0, bool)


def _acc(net: Any, data: Any) -> float:
    return float(_correct(net, data).mean())


def _fit(arm: str, data: Any, cfg: TrainConfig, seed: int) -> Any:
    import torch

    *batch, y = data
    dev = y.device
    torch.manual_seed(seed)
    net = make_net(arm, cfg.dim, cfg.layers, cfg.heads, cfg.rounds).to(dev)
    opt = torch.optim.AdamW(net.parameters(), lr=cfg.lr, weight_decay=1e-4)
    g = torch.Generator().manual_seed(seed)
    n = len(y)
    for _ in range(cfg.epochs):
        net.train()
        for b in torch.randperm(n, generator=g).split(cfg.batch):
            b = b.to(dev)
            opt.zero_grad()
            s = _scores(net, *(a[b] for a in batch))
            torch.nn.functional.cross_entropy(s, y[b]).backward()
            opt.step()
    return net


def _best(arm: str, tr: Any, te: Any, cfg: TrainConfig) -> tuple[float, float, np.ndarray]:
    """``(held-out acc, train acc, per-example held-out correctness)``, MEAN over seeds.

    No selection on the test set: per-example correctness is the fraction of the
    ``cfg.seeds`` nets that get it right (soft value in [0, 1]); accuracies are
    the means over seeds (name kept for callers; it is not a max any more).
    """
    dev = _pick_device()
    tr = tuple(t.to(dev) for t in tr)
    te = tuple(t.to(dev) for t in te)
    corrs, tr_accs = [], []
    for sd in range(cfg.seeds):
        net = _fit(arm, tr, cfg, cfg.seed + sd)
        corrs.append(_correct(net, te).astype(float))
        tr_accs.append(_acc(net, tr))
    corr = np.mean(corrs, axis=0)
    return float(corr.mean()), float(np.mean(tr_accs)), corr


def train_arm(
    arm: str, records: Sequence[dict[str, Any]], cfg: TrainConfig | None = None
) -> ArmResult:
    """Fit ``arm`` on a group-held-out split of the HP-relevant subset; report accuracy."""
    cfg = cfg or TrainConfig()
    from .net import arm_mask

    arm_mask(arm)  # validates the arm / raises for unbuilt ones before any work
    skipped = [0]
    ex = _label_examples(records, HpModel(), skipped)
    if not ex:
        raise ValueError("no HP-relevant records")
    groups = sorted({records[e[0]]["group"] for e in ex})
    test_g, held_out = split_groups(groups, cfg.test_frac, cfg.seed)
    tr = [e for e in ex if (records[e[0]]["group"] not in test_g if held_out else True)]
    te = [e for e in ex if (records[e[0]]["group"] in test_g if held_out else True)]
    # 1/8 data: a subset of the training RECORDS (all their swept HPs stay together).
    tr_recs = sorted({e[0] for e in tr})
    rng = np.random.default_rng(cfg.seed)
    pick = set(rng.permutation(tr_recs)[: max(1, len(tr_recs) // cfg.eighth)].tolist())
    tr8 = [e for e in tr if e[0] in pick]
    te_d = _pack(records, te)
    acc, tr_acc, corr = _best(arm, _pack(records, tr), te_d, cfg)
    acc8, tr_acc8, _ = _best(arm, _pack(records, tr8), te_d, cfg)
    flips = flip_records(ex)  # flips over the full sweep, whichever split a record is in
    is_flip = np.asarray([e[0] in flips for e in te], bool)
    flip_acc = float(corr[is_flip].mean()) if is_flip.any() else None
    return ArmResult(
        arm=arm, accuracy=acc, train_accuracy=tr_acc, accuracy_eighth=acc8,
        train_accuracy_eighth=tr_acc8,
        chance=float(np.mean([1.0 / len(records[e[0]]["moves"]) for e in te])),
        n_labelled=len(ex), n_skipped=skipped[0], n_train=len(tr), n_train_eighth=len(tr8),
        n_test=len(te), n_groups=len(groups), held_out_groups=held_out,
        flip_accuracy=flip_acc, n_flip=int(is_flip.sum()),
        held_out_examples=[
            (records[e[0]]["group"], e[0], e[1], float(c), bool(f))
            for e, c, f in zip(te, corr, is_flip, strict=True)
        ],
    )  # fmt: skip


def decision(res: dict[str, Any], ceiling_gap: float = 0.05, eighth_gap: float = 0.05) -> str:
    """Gate B verdict: STOP only when the baseline saturates with no sample-efficiency gap."""
    if not res.get("held_out_groups"):
        return "INSUFFICIENT_DATA"
    sat = res["accuracy"] >= res["oracle_ceiling"] - ceiling_gap
    eff = res["accuracy_eighth"] is not None and (
        res["accuracy"] - res["accuracy_eighth"] > eighth_gap
    )
    if sat and not eff:
        return "STOP: baseline saturates"
    return "PROCEED: baseline leaves headroom"


def add_config_args(ap: argparse.ArgumentParser) -> None:
    d = TrainConfig()
    ap.add_argument("--seeds", type=int, default=d.seeds)
    ap.add_argument("--epochs", type=int, default=d.epochs)
    ap.add_argument("--dim", type=int, default=d.dim, help="net width")
    ap.add_argument("--layers", type=int, default=d.layers)
    ap.add_argument("--heads", type=int, default=d.heads)
    ap.add_argument(
        "--rounds", type=int, default=d.rounds, help="gnn message-passing rounds (default: layers)"
    )
    ap.add_argument(
        "--eighth",
        type=int,
        default=d.eighth,
        help="sample-efficiency fit uses 1/N of train records",
    )


def config_from_args(a: argparse.Namespace) -> TrainConfig:
    return TrainConfig(
        dim=a.dim, layers=a.layers, heads=a.heads, rounds=a.rounds, seeds=a.seeds,
        epochs=a.epochs, eighth=a.eighth,
    )  # fmt: skip


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description="Gate B: train/eval one encoding arm")
    ap.add_argument("--arm", default="baseline")
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--out", required=True)
    add_config_args(ap)
    return ap


def main(argv: Sequence[str] | None = None) -> None:
    a = build_parser().parse_args(argv)
    recs = load_corpus(a.corpus) if pathlib.Path(a.corpus).is_dir() else []
    try:
        res = train_arm(a.arm, recs, config_from_args(a)).to_dict()
        if not res["held_out_groups"]:
            res["INVALID"] = "accuracy is in-sample (too few groups); collect more seeds"
    except ValueError as e:
        if "no HP-relevant" not in str(e):
            raise
        res = {"arm": a.arm, "held_out_groups": False, "INVALID": str(e)}
    res["decision"] = decision(res)
    p = pathlib.Path(a.out)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(res, indent=2), encoding="utf-8")
    print(json.dumps(res, indent=2))


if __name__ == "__main__":
    main()
