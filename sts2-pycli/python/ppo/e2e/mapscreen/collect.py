"""Map-decision corpus dump for the map-encoding screen.

Wraps ``ppo.e2e.probe``'s greedy-run machinery (same CPU fp32 student, same
``tokens.encode(priv=True)`` rows) and, at every MAP decision, stores what the
downstream arms need: the ``full_map`` JSON, the current coord, the move
columns, the chosen class, and the tokenized one-row batch itself.

HP is NOT bucketed or embedded: RUNCTX (token 0) carries ``R_HP = hp / 100``,
``R_MAXHP = max_hp / 100`` and ``R_HP_FRAC = hp / max_hp`` as plain float
continuous features at ``contracts.XF[...]`` columns of ``cont`` (float16,
``[n_tok, N_CONT]``; token 0 is the STATE token). So Tasks 4-5 sweep HP by
editing those scalars in the stored row (``edit_hp``) and re-forwarding
(``reforward``); no env re-tokenization is needed.

Output: one ``<seed>.npz`` per run. Per-record arrays (length n_map): ``floor``,
``act``, ``hp``, ``max_hp``, ``chosen``, ``full_map`` (JSON str), ``cur``
(int [n, 2] col,row; -1,-1 when none), ``moves`` (object-free: int [n, k] cols,
-1 padded). Row ``i``'s row batch is stored as ``r{i}/<field>``. Scalars:
``hp_idx``, ``hp_frac_idx``, ``maxhp_idx`` (columns of ``r{i}/cont``), ``seed``.
"""

from __future__ import annotations

import json
import pathlib
from collections.abc import Sequence
from typing import Any

import numpy as np

from .oracle import parse_dag

_POLS: dict[str, Any] = {}


def _policy(ckpt: str) -> Any:
    if ckpt not in _POLS:
        from .. import net as N

        _POLS[ckpt] = N.make_student(ckpt, device="cpu")
    return _POLS[ckpt]


def play_map_run(pol: Any, seed: int) -> dict[str, Any]:
    """One greedy run; the map-decision records of it."""
    import torch

    from .. import contracts as C
    from .. import tokens
    from ..env import E2EDecision, E2EEnv
    from ..probe import _forward, _hp

    pol.begin_run(seed)
    env = E2EEnv(seed)
    d = env.reset()
    recs: list[dict[str, Any]] = []
    with torch.no_grad():
        while isinstance(d, E2EDecision):
            tk = tokens.encode(d, priv=True)
            rb = tokens.row_batch([tk], run_uid=[d.run_uid], t=[d.row])
            logits, _h, _vc, _vr = _forward(pol.net, rb)
            chosen = int(np.argmax(logits[: d.n_classes]))
            if d.dtype == C.DT["MAP"]:
                fm = d.rm.full_map()
                cur = fm.get("current_coord")
                dag = parse_dag(fm)
                hp, mhp = _hp(d)
                recs.append(
                    {
                        "rb": rb,
                        "full_map": json.dumps(fm),
                        "cur": (int(cur["col"]), int(cur["row"])) if cur else (-1, -1),
                        "moves": [c for c, _r in dag.start_children],
                        "floor": int(d.floor),
                        "act": int(d.act),
                        "hp": hp,
                        "max_hp": mhp,
                        "chosen": chosen,
                    }
                )
            d = env.step(chosen)
    return {"seed": seed, "recs": recs}


def _save(path: pathlib.Path, run: dict[str, Any]) -> None:
    from .. import contracts as C

    recs = run["recs"]
    k = max((len(r["moves"]) for r in recs), default=1)
    out: dict[str, Any] = {
        "seed": np.asarray(run["seed"]),
        "hp_idx": np.asarray(C.XF["R_HP"]),
        "hp_frac_idx": np.asarray(C.XF["R_HP_FRAC"]),
        "maxhp_idx": np.asarray(C.XF["R_MAXHP"]),
        "floor": np.asarray([r["floor"] for r in recs], np.int32),
        "act": np.asarray([r["act"] for r in recs], np.int32),
        "hp": np.asarray([r["hp"] for r in recs], np.int32),
        "max_hp": np.asarray([r["max_hp"] for r in recs], np.int32),
        "chosen": np.asarray([r["chosen"] for r in recs], np.int32),
        "full_map": np.asarray([r["full_map"] for r in recs], dtype=str),
        "cur": np.asarray([r["cur"] for r in recs], np.int32).reshape(-1, 2),
        "moves": np.asarray(
            [r["moves"] + [-1] * (k - len(r["moves"])) for r in recs], np.int32
        ).reshape(len(recs), k),
    }
    for i, r in enumerate(recs):
        for name, a in r["rb"].items():
            out[f"r{i}/{name}"] = np.asarray(a)
    tmp = path.with_name(f".{path.stem}.tmp.npz")
    np.savez_compressed(tmp, **out)
    tmp.replace(path)


def dump_map_decisions(ckpt: str, out_dir: str, seeds: Sequence[int]) -> None:
    """Play greedy runs of ``ckpt`` and write ``<seed>.npz`` per seed (resumable)."""
    od = pathlib.Path(out_dir)
    od.mkdir(parents=True, exist_ok=True)
    pol = _policy(ckpt)
    for s in seeds:
        path = od / f"{s}.npz"
        if not path.exists():
            _save(path, play_map_run(pol, int(s)))


def load_row(z: Any, i: int) -> dict[str, np.ndarray]:
    """Record ``i``'s one-row batch (a copy; safe to edit)."""
    p = f"r{i}/"
    return {k[len(p) :]: np.array(z[k]) for k in z.files if k.startswith(p)}


def edit_hp(rb: dict[str, np.ndarray], hp: float, max_hp: float | None = None) -> None:
    """Set the STATE token's HP scalars in place (``R_HP``, ``R_HP_FRAC``)."""
    from .. import contracts as C

    cont = rb["cont"]
    mhp = max_hp if max_hp is not None else float(cont[0, C.XF["R_MAXHP"]]) * 100.0
    mhp = max(mhp, 1.0)
    cont[0, C.XF["R_HP"]] = hp / 100.0
    cont[0, C.XF["R_MAXHP"]] = mhp / 100.0
    cont[0, C.XF["R_HP_FRAC"]] = hp / mhp


def reforward(ckpt: str, rb: dict[str, np.ndarray]) -> tuple[np.ndarray, np.ndarray]:
    """``(logits, h_STATE)`` of a stored (possibly HP-edited) row batch."""
    from ..probe import _forward

    lg, h, _vc, _vr = _forward(_policy(ckpt).net, rb)
    return lg, h
