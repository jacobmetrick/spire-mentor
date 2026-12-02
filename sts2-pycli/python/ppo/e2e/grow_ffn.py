"""Widen the SwiGLU feed-forward of every block of a learner state: `python -m ppo.e2e.grow_ffn`.

    PYTHONPATH=<pin>:python <python> -m ppo.e2e.grow_ffn STATE OUT --ffn 1408

The capacity screen's wide arm (it resumes a lane from a grown state, as `grow_value`
does for a deeper critic). `NetConfig.ffn` is one size for every `net.Block`, the
trunk's and the value module's, so all of them widen:

- **Net.** Each block's `w1` and `v` gain `ffn_new - ffn_old` output rows, drawn from a
  fresh `E2ENet`'s init (the rows a net of the new size starts with), and `w2` gains as
  many input columns, all zero. A new hidden unit's output is multiplied by a zero
  column, so the grown net gives the old values and logits (up to float rounding: the
  matmuls sum over more, all-zero, terms). Every other tensor is copied. The new units
  learn from the first update: `w2`'s new columns get a gradient at once, and the new
  `w1` / `v` rows get one once those columns are off zero.
- **Optimizer.** Parameter names and their order do not change, so every AdamW entry
  stays where it is; the widened tensors' moments are padded. `exp_avg` is padded with
  zero. `exp_avg_sq` is padded with the mean of that tensor's own saved `exp_avg_sq`,
  not zero: with the step count at the lane's (bias correction ~1), a zero second
  moment would make the new entries' first steps about 3x the lr (`(1 - b1) / sqrt(1 - b2)`).
- **EMA.** Every shadow gets the same padding as the net (fp32), so the shadows start
  at the grown net's function too.

The algorithm state, the held rows, the learner counters and the stamps are kept.
"""

from __future__ import annotations

import argparse
import copy
import sys
from collections.abc import Mapping
from typing import Any

import torch

from . import algo as A
from .net import E2ENet, NetConfig

#: As `update.VALUE_PREFIXES`; the learner's states have no "input" group.
VALUE_PREFIXES = ("value.",)

#: The per-block weights the FFN width shapes, and the axis it is.
_FFN_AXIS = {"w1.weight": 0, "v.weight": 0, "w2.weight": 1}


def _ffn_keys(sd: Mapping[str, torch.Tensor]) -> dict[str, int]:
    """State-dict keys of every block's FFN weights -> the FFN axis."""
    out = {}
    for k in sd:
        for suffix, axis in _FFN_AXIS.items():
            if k.endswith("." + suffix) and ("." + k).count(".blocks.") == 1:
                out[k] = axis
    return out


def _pad(old: torch.Tensor, new: torch.Tensor, axis: int) -> torch.Tensor:
    """`new` (the grown shape) with `old` written into its leading slice on `axis`."""
    out = new.detach().clone().to(dtype=old.dtype, device=old.device)
    out.narrow(axis, 0, old.shape[axis]).copy_(old)
    return out


def grow_state(st: Mapping[str, Any], ffn: int, *, seed: int = 0) -> dict[str, Any]:
    """A copy of learner state `st` whose net's blocks have FFN width `ffn`."""
    out = copy.copy(dict(st))
    net_ck = copy.copy(dict(st["net"]))
    cfg = copy.deepcopy(net_ck["cfg"])
    old_nc = NetConfig.from_dict(cfg["net"])
    if ffn <= old_nc.ffn:
        raise ValueError(f"ffn {ffn} <= the state's {old_nc.ffn}")
    new_d = {**cfg["net"], "ffn": int(ffn)}
    new_nc = NetConfig.from_dict(new_d)
    old_net = E2ENet(old_nc, seed=seed)
    new_net = E2ENet(new_nc, seed=seed)
    fresh = new_net.state_dict()

    sd = dict(net_ck["state_dict"])
    keys = _ffn_keys(sd)
    if set(keys) != set(_ffn_keys(fresh)):
        raise ValueError("the state's blocks differ from a net of its own cfg")
    grown: dict[str, torch.Tensor] = {}  # key -> the grown tensor's new slice values
    for k, axis in keys.items():
        old = sd[k]
        if old.shape[axis] != old_nc.ffn:
            raise ValueError(f"{k} has {old.shape[axis]} FFN units, the cfg says {old_nc.ffn}")
        init = fresh[k].clone()
        if k.endswith(".w2.weight"):
            init.zero_()  # new hidden units start with no output
        grown[k] = init
        sd[k] = _pad(old, init, axis)
    want = {k: tuple(v.shape) for k, v in fresh.items()}
    if {k: tuple(v.shape) for k, v in sd.items()} != want:
        bad = sorted(k for k in want if k not in sd or tuple(sd[k].shape) != want[k])
        raise ValueError(f"grown state dict differs from the net: {bad[:3]}")
    cfg["net"] = new_d
    net_ck["cfg"], net_ck["state_dict"] = cfg, sd
    out["net"] = net_ck

    opt = st.get("opt")
    if opt is not None:
        out["opt"] = _grow_opt(opt, old_net, new_net, keys)

    ema = st.get("ema")
    if ema is not None:
        shadows = {}
        for name, sh in ema["shadows"].items():
            s2 = dict(sh)
            for k, axis in keys.items():
                s2[k] = _pad(sh[k], grown[k].to(dtype=sh[k].dtype), axis)
            shadows[name] = s2
        out["ema"] = {**ema, "shadows": shadows}
    return out


def _grow_opt(
    opt: Mapping[str, Any], old_net: E2ENet, new_net: E2ENet, keys: Mapping[str, int]
) -> dict[str, Any]:
    """`opt` (an AdamW state dict of `old_net`) with the FFN tensors' moments padded."""
    name_of = {id(p): n for n, p in old_net.named_parameters()}
    groups = A.param_groups(old_net, VALUE_PREFIXES)
    new_groups = A.param_groups(new_net, VALUE_PREFIXES)
    new_names = {id(p): n for n, p in new_net.named_parameters()}
    if [[name_of[id(p)] for p in g["params"]] for g in groups] != [
        [new_names[id(p)] for p in g["params"]] for g in new_groups
    ]:
        raise ValueError("the grown net's parameter order differs")  # cannot happen today
    pos: dict[int, str] = {}
    saved = opt["param_groups"]
    if [g["name"] for g in saved] != [g["name"] for g in groups]:
        raise ValueError(f"saved groups {[g['name'] for g in saved]} differ from the net's")
    for g_saved, g in zip(saved, groups, strict=True):
        if len(g_saved["params"]) != len(g["params"]):
            raise ValueError(
                f"saved group {g['name']!r} has {len(g_saved['params'])} parameters,"
                f" the net {len(g['params'])}"
            )
        for j, p in zip(g_saved["params"], g["params"], strict=True):
            pos[j] = name_of[id(p)]
    shapes = dict(new_net.state_dict())
    state: dict[int, Any] = {}
    for j, s in opt["state"].items():
        n = pos[j]
        if n not in keys:
            state[j] = s
            continue
        axis = keys[n]
        s2 = dict(s)
        tgt = shapes[n]
        for m in ("exp_avg", "exp_avg_sq"):
            old = s[m]
            fill = torch.zeros(()) if m == "exp_avg" else old.float().mean()
            new = torch.full(tgt.shape, float(fill), dtype=old.dtype, device=old.device)
            s2[m] = _pad(old, new, axis)
        state[j] = s2
    return {"state": state, "param_groups": [dict(g) for g in saved]}


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(
        prog="python -m ppo.e2e.grow_ffn", description=(__doc__ or "").split("\n")[0]
    )
    p.add_argument("state")
    p.add_argument("out")
    p.add_argument("--ffn", type=int, required=True, help="the new FFN width (all blocks)")
    p.add_argument("--seed", type=int, default=0, help="init seed of the new units")
    a = p.parse_args(argv)
    st = torch.load(a.state, map_location="cpu", weights_only=True)
    grown = grow_state(st, a.ffn, seed=a.seed)
    torch.save(grown, a.out)
    old = st["net"]["cfg"]["net"]["ffn"]
    n_old = sum(v.numel() for v in st["net"]["state_dict"].values())
    n_new = sum(v.numel() for v in grown["net"]["state_dict"].values())
    print(
        f"grow_ffn: {a.state} ffn {old} -> {a.ffn} ({n_old:,} -> {n_new:,} numbers): wrote {a.out}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
