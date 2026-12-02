"""`ppo.e2e.grow_ffn`: a widened net keeps the values, the logits, the moments and the EMA."""

from __future__ import annotations

import pytest
import torch
from ppo.e2e import algo as A
from ppo.e2e import grow_ffn as G
from ppo.e2e import net as N

OLD, NEW = 704, 1024


def _state(seed: int = 0) -> tuple[dict, N.E2ENet]:
    """A learner-like state: a net with live value heads, AdamW moments, EMA shadows."""
    net = N.E2ENet(N.NetConfig(n_layers=2, value_layers=2), seed=seed)
    g = torch.Generator().manual_seed(seed)
    with torch.no_grad():
        for head in (net.value.v_combat, net.value.v_run):
            head.weight.copy_(torch.randn(head.weight.shape, generator=g) * 0.1)
            head.bias.fill_(0.3)
    opt = A.make_optimizer(net, G.VALUE_PREFIXES)
    for i in range(2):
        out = net(N.to_batch(N.synthetic_row_batch(6, seed + i)))
        (out.v_combat.sum() + out.v_run.sum() + out.logp[out.logp > -1e30].sum()).backward()
        opt.step()
        opt.zero_grad()
    ema = A.Ema(net.state_dict(), (0.996, 0.999))
    st = {
        "net": N.net_state(net),
        "opt": opt.state_dict(),
        "ema": ema.state_dict(),
        "algo": {"kept": 1},
    }
    return st, net


def test_grown_net_gives_the_same_values_and_logits() -> None:
    st, net = _state()
    grown = G.grow_state(st, NEW)
    assert grown["net"]["cfg"]["net"]["ffn"] == NEW
    assert grown["algo"] == {"kept": 1}
    big = N.net_from_state(grown["net"])
    for blk in [*big.blocks, *big.value.blocks]:
        assert blk.w1.weight.shape[0] == NEW and blk.w2.weight.shape[1] == NEW
        assert blk.w1.weight[OLD:].abs().max() > 0  # the new units are live on the input side
        assert not blk.w2.weight[:, OLD:].any()
    rb = N.synthetic_row_batch(12, 3)
    net.eval()
    big.eval()
    with torch.no_grad():
        a = net(N.to_batch(rb))
        b = big(N.to_batch(rb))
        pa = net.forward_packed(N.to_packed(rb))
        pb = big.forward_packed(N.to_packed(rb))
    assert float(a.v_run.abs().max()) > 0.01  # the heads are live, so equality means something
    torch.testing.assert_close(b.v_combat, a.v_combat, rtol=1e-5, atol=1e-5)
    torch.testing.assert_close(b.v_run, a.v_run, rtol=1e-5, atol=1e-5)
    torch.testing.assert_close(b.logp, a.logp, rtol=1e-5, atol=1e-5)
    torch.testing.assert_close(pb.v_run, pa.v_run, rtol=1e-5, atol=1e-5)
    torch.testing.assert_close(pb.logp, pa.logp, rtol=1e-5, atol=1e-5)


def test_grown_optimizer_keeps_and_pads_moments_and_trains() -> None:
    st, net = _state(1)
    grown = G.grow_state(st, NEW)
    big = N.net_from_state(grown["net"])
    opt = A.make_optimizer(big, G.VALUE_PREFIXES)
    A.load_opt_state(opt, grown["opt"], big, G.VALUE_PREFIXES)
    old_opt = A.make_optimizer(net, G.VALUE_PREFIXES)
    old_opt.load_state_dict(st["opt"])
    old_m = {n: old_opt.state[p] for n, p in net.named_parameters() if p in old_opt.state}
    new_m = {n: opt.state[p] for n, p in big.named_parameters() if p in opt.state}
    assert set(new_m) == set(old_m)
    w1, w2 = "blocks.0.w1.weight", "blocks.0.w2.weight"
    for n, s in old_m.items():
        if n not in (w1, w2) and s["exp_avg"].shape == new_m[n]["exp_avg"].shape:
            torch.testing.assert_close(new_m[n]["exp_avg"], s["exp_avg"])
    for n, axis in ((w1, 0), (w2, 1)):
        old, new = old_m[n], new_m[n]
        torch.testing.assert_close(new["exp_avg"].narrow(axis, 0, OLD), old["exp_avg"])
        torch.testing.assert_close(new["exp_avg_sq"].narrow(axis, 0, OLD), old["exp_avg_sq"])
        assert not new["exp_avg"].narrow(axis, OLD, NEW - OLD).any()
        pad = new["exp_avg_sq"].narrow(axis, OLD, NEW - OLD)
        torch.testing.assert_close(pad, torch.full_like(pad, float(old["exp_avg_sq"].mean())))
        assert int(new["step"]) == int(old["step"])
    # it trains: one step moves the new units' output columns off zero
    out = big(N.to_batch(N.synthetic_row_batch(6, 9)))
    (out.v_run.sum() + out.v_combat.sum() + out.logp[out.logp > -1e30].sum()).backward()
    opt.step()
    assert float(big.blocks[0].w2.weight.detach()[:, OLD:].abs().max()) > 0


def test_grown_ema_matches_the_net() -> None:
    st, _ = _state(2)
    grown = G.grow_state(st, NEW)
    big = N.net_from_state(grown["net"])
    want = {k: v.shape for k, v in big.state_dict().items()}
    for name, sh in grown["ema"]["shadows"].items():
        assert {k: v.shape for k, v in sh.items()} == want
        torch.testing.assert_close(
            sh["blocks.1.w1.weight"][OLD:], big.blocks[1].w1.weight.detach()[OLD:].float()
        )
        assert not sh["value.blocks.0.w2.weight"][:, OLD:].any()
        old = st["ema"]["shadows"][name]["blocks.1.w1.weight"]
        torch.testing.assert_close(sh["blocks.1.w1.weight"][:OLD], old)
    ema = A.Ema(big.state_dict(), (0.996, 0.999))
    ema.load_state_dict(grown["ema"])
    ema.update(big.state_dict())  # same keys and shapes


def test_grow_refuses_to_shrink() -> None:
    st, _ = _state()
    with pytest.raises(ValueError, match="ffn 704 <="):
        G.grow_state(st, OLD)
