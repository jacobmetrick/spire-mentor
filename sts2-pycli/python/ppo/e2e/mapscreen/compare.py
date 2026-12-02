"""Four-arm comparison with paired group-bootstrap CIs (map-encoding screen robustness pass).

``python -m ppo.e2e.mapscreen.compare --corpus <dir> --arms baseline,r5b,edges,gnn --out x.json``
trains each arm on the SAME group-held-out split and emits, per arm: held-out
accuracy, train accuracy, 1/8-data accuracy, HP-flip-subset accuracy (+ size) and
the held-out accuracy delta vs baseline with a 95% group-bootstrap CI.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import sys
import time
from collections.abc import Mapping, Sequence
from typing import Any

import numpy as np

from .train import TrainConfig, add_config_args, config_from_args, load_corpus, train_arm


def paired_bootstrap_ci(
    correct_by_arm: Mapping[str, Sequence[bool]],
    groups: Sequence[str],
    base: str = "baseline",
    n_boot: int = 2000,
    seed: int = 0,
) -> dict[str, dict[str, float]]:
    """Per non-base arm: mean held-out accuracy delta vs ``base`` and a 95% CI.

    Resamples GROUPS (runs) with replacement: examples within a run are correlated,
    so resampling examples would understate the variance. Each replicate's delta is
    the example-weighted accuracy difference over the resampled groups.
    """
    g = np.asarray(groups)
    arrs = {a: np.asarray(c, float) for a, c in correct_by_arm.items()}
    if base not in arrs:
        raise ValueError(f"base arm {base!r} missing from {sorted(arrs)}")
    if any(len(v) != len(g) for v in arrs.values()):
        raise ValueError("per-arm correctness vectors and groups must be the same length")
    uniq, inv = np.unique(g, return_inverse=True)
    cnt = np.bincount(inv, minlength=len(uniq)).astype(float)
    rng = np.random.default_rng(seed)
    draw = rng.integers(0, len(uniq), size=(n_boot, len(uniq)))
    out: dict[str, dict[str, float]] = {}
    for arm, c in arrs.items():
        if arm == base:
            continue
        diff = c.astype(float) - arrs[base].astype(float)
        gsum = np.bincount(inv, weights=diff, minlength=len(uniq))
        boot = gsum[draw].sum(1) / cnt[draw].sum(1)
        lo, hi = np.percentile(boot, [2.5, 97.5])
        out[arm] = {"delta": float(diff.mean()), "lo": float(lo), "hi": float(hi)}
    return out


def compare(
    arms: Sequence[str],
    records: Sequence[dict[str, Any]],
    cfg: TrainConfig,
    n_boot: int = 2000,
    base: str = "baseline",
) -> dict[str, Any]:
    results = {}
    for a in arms:
        t0 = time.time()
        print(f"[compare] training arm={a} ...", flush=True, file=sys.stderr)
        r = results[a] = train_arm(a, records, cfg)
        flip = "n/a" if r.flip_accuracy is None else f"{r.flip_accuracy:.4f}"
        print(
            f"[compare] arm={a} done in {time.time() - t0:.0f}s held_out={r.accuracy:.4f} "
            f"train={r.train_accuracy:.4f} flip={flip}",
            flush=True,
            file=sys.stderr,
        )
    out: dict[str, Any] = {"config": {**cfg.__dict__, "n_boot": n_boot}, "arms": {}}
    for a, r in results.items():
        out["arms"][a] = {
            k: getattr(r, k)
            for k in ("accuracy", "train_accuracy", "accuracy_eighth", "flip_accuracy", "n_flip",
                      "chance", "n_test", "n_groups", "held_out_groups")
        }  # fmt: skip
    if not all(r.held_out_groups for r in results.values()):
        out["INVALID"] = "accuracy is in-sample (too few groups); no CIs emitted"
        out["decision"] = "INSUFFICIENT_DATA"
        return out
    if base in results:
        ref = [e[:3] for e in results[base].held_out_examples]
        for a, r in results.items():
            if [e[:3] for e in r.held_out_examples] != ref:
                raise RuntimeError(f"arm {a} evaluated a different split than {base}")
        groups = [e[0] for e in results[base].held_out_examples]
        cis = paired_bootstrap_ci(
            {a: [e[3] for e in r.held_out_examples] for a, r in results.items()},
            groups, base=base, n_boot=n_boot,
        )  # fmt: skip
        for a, ci in cis.items():
            out["arms"][a]["ci_vs_baseline"] = ci
    return out


def main(argv: Sequence[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description="Compare map-encoding arms with bootstrap CIs")
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--arms", default="baseline,r5b,edges,gnn")
    ap.add_argument("--n-boot", type=int, default=2000)
    add_config_args(ap)
    a = ap.parse_args(argv)
    recs = load_corpus(a.corpus)
    res = compare(a.arms.split(","), recs, config_from_args(a), n_boot=a.n_boot)
    p = pathlib.Path(a.out)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(res, indent=2), encoding="utf-8")
    print(json.dumps(res, indent=2))


if __name__ == "__main__":
    main()
