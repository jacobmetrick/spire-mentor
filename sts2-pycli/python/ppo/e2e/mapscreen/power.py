"""Near-free power pre-check for the map-encoding screen.

The oracle is computable, so labels are noiseless: the only noise in an arm
comparison is finite-decision sampling. Given the HP-relevant subset's group /
label counts, report how many held-out decisions are needed to separate two
arms at ``margin`` accuracy (two-sided alpha, one-sided power, unpaired -- a
conservative bound for a paired comparison) and whether the held-out split has
them. Decisions of one run (group) are correlated, so the requirement is
inflated by a design effect ``1 + (m - 1) * rho``.
"""

from __future__ import annotations

import math
from statistics import NormalDist
from typing import Any

#: Gate A corpus (sanity anchor): groups and labelled (decision x HP) examples.
ANCHOR = {"groups": 68, "labelled": 9460}
SWEEP_LEN = 10  # entry-HP points per decision (control.HP_SWEEP)


def power_check(
    n_groups: int,
    n_labelled: int,
    *,
    sweep_len: int = SWEEP_LEN,
    test_frac: float = 0.3,
    margin: float = 0.05,
    p: float = 0.8,
    rho: float = 0.1,
    alpha: float = 0.05,
    power: float = 0.8,
) -> dict[str, Any]:
    """Required vs available held-out decisions to detect an accuracy gap ``margin``."""
    z = NormalDist().inv_cdf
    base = 2.0 * (z(1 - alpha / 2) + z(power)) ** 2 * p * (1 - p) / margin**2
    n_decisions = n_labelled / sweep_len  # distinct decisions, not (decision x HP) rows
    per_group = n_decisions / max(n_groups, 1)
    deff = 1.0 + (per_group - 1.0) * rho
    required = math.ceil(base * deff)
    n_test = n_decisions * test_frac
    return {
        "n_groups": n_groups,
        "n_labelled": n_labelled,
        "n_decisions": n_decisions,
        "n_test_decisions": n_test,
        "n_test_groups": round(n_groups * test_frac),
        "design_effect": deff,
        "margin": margin,
        "required_n": required,  # held-out decisions needed
        "sufficient": n_test >= required,
        "min_detectable_margin": margin * math.sqrt(required / max(n_test, 1e-9)),
        "anchor": dict(ANCHOR),
        "action": "ok" if n_test >= required else "widen seeds (more groups) or raise margin",
    }


def main(argv: list[str] | None = None) -> None:
    import argparse
    import json

    from .oracle import HpModel
    from .train import _label_examples, load_corpus

    ap = argparse.ArgumentParser(description="Power check on a corpus")
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--margin", type=float, default=0.05)
    a = ap.parse_args(argv)
    recs = load_corpus(a.corpus)
    sk = [0]
    ex = _label_examples(recs, HpModel(), sk)
    g = len({recs[e[0]]["group"] for e in ex})
    print(json.dumps(power_check(g, len(ex), margin=a.margin), indent=2))


if __name__ == "__main__":
    main()
