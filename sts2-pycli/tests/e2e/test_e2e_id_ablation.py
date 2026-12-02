"""`ppo.e2e.id_ablation`: the card-identity ablation of GH #1197."""

import json
from pathlib import Path

import pytest
import torch
from ppo.e2e import id_ablation as IA
from ppo.e2e import vocab as V

N_ROWS, N_USED, D = 64, 40, 8


def _w() -> torch.Tensor:
    return torch.randn(N_ROWS, D, generator=torch.Generator().manual_seed(0))


def test_random_fill_uses_distinct_unused_rows_and_touches_nothing_else() -> None:
    w = _w()
    rows = [5, 9, 12]
    out, rec = IA.ablate(w, rows, "random", n_used=N_USED, seed=3)
    src = rec["source_rows"]
    assert len(set(src)) == 3 and all(N_USED <= s < N_ROWS for s in src)
    assert torch.equal(out[rows], w[src])
    keep = [i for i in range(N_ROWS) if i not in rows]
    assert torch.equal(out[keep], w[keep])
    again, _ = IA.ablate(w, rows, "random", n_used=N_USED, seed=3)
    assert torch.equal(out, again)


def test_mean_and_unk_fills() -> None:
    w = _w()
    out, rec = IA.ablate(w, [5, 6], "mean", n_used=N_USED, mean_rows=[10, 11, 12])
    assert torch.allclose(out[5], w[10:13].mean(0)) and torch.equal(out[5], out[6])
    assert rec["mean_norm"] == pytest.approx(float(w[10:13].mean(0).norm()))
    out, _ = IA.ablate(w, [5, 6], "unk", n_used=N_USED, unk_row=1)
    assert torch.equal(out[5], w[1]) and torch.equal(out[6], w[1])


@pytest.mark.parametrize("rows", [[5, 5], [0], [1], [N_USED]])
def test_rejects_non_content_or_duplicate_rows(rows: list[int]) -> None:
    with pytest.raises(ValueError):
        IA.ablate(_w(), rows, "unk", n_used=N_USED)


def test_unused_rows_start_at_n_used() -> None:
    # 2026-11-16: ids 1931..1947 are move/encounter ids; "unused" starts at n_used.
    v = V.load()
    assert IA.unused_rows(4096, v.n_used)[0] == v.n_used == max(r.id for r in v.rows) + 1


def test_pool_card_ids_resolve_every_card() -> None:
    pools = {c: IA.pool_card_ids(c) for c in IA.POOLS}
    for c, ids in pools.items():
        assert len(ids) == len(set(ids)) > 80, c
    seen: set[int] = set()
    for c in IA.NEW_CHARS:
        assert not seen & set(pools[c]), c
        seen |= set(pools[c])
    assert not seen & set(pools["Ironclad"])


def _arm(root: Path, name: str, wins: dict[int, bool]) -> None:
    (root / name / "shards").mkdir(parents=True)
    lines = [
        json.dumps({"seed": s, "won": w, "outcome": "won" if w else "lost"})
        for s, w in wins.items()
    ]
    (root / name / "shards" / "s0.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")


def test_summarize_pairs_seeds(tmp_path: Path) -> None:
    _arm(tmp_path, "base", {1: True, 2: True, 3: False, 4: True})
    _arm(tmp_path, "abl", {1: False, 2: True, 3: True, 4: False})
    summary, per_seed = IA.summarize(tmp_path, "Silent", "base", {"random": "abl"})
    (r,) = summary
    assert (r["n"], r["base_wins"], r["arm_wins"], r["only_base"], r["only_arm"]) == (4, 3, 2, 2, 1)
    assert per_seed[0] == {"character": "Silent", "seed": 1, "baseline": 1, "random": 0}


def test_copy_starters_copies_only_the_eight_twin_rows() -> None:
    v = V.load()
    w = torch.randn(4096, D, generator=torch.Generator().manual_seed(1))
    out, rec = IA.copy_starters(w, v)
    twins = {v.id("card", t): v.id("card", s) for s, ts in IA.STARTER_TWINS.items() for t in ts}
    assert len(twins) == 8 and len(rec["pairs"]) == 8
    for t, s in twins.items():
        assert torch.equal(out[t], w[s])
    keep = [i for i in range(4096) if i not in twins]
    assert torch.equal(out[keep], w[keep])
