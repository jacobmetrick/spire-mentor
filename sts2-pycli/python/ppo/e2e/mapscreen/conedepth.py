"""Cone-cap / reachable-depth measurement for the map-encoding screen.

How often does the 40-node cone cap bind (a decision whose reachable set was
truncated), and how many ROWS lie between the current node and the cone's clean
horizon? The deepest clean row bounds what any arm can see, and so the
message-passing rounds a GNN needs to carry information from the horizon back to
the decision. ``python -m ppo.e2e.mapscreen.conedepth --corpus <dir>``.
"""

from __future__ import annotations

import argparse
import json
import pathlib
from collections import Counter
from collections.abc import Iterable, Sequence
from typing import Any

import numpy as np

from .oracle import parse_dag


def _depth(dag: Any) -> tuple[bool, int]:
    """``(cap_hit, rows from the current node to the clean horizon)``."""
    rows = [k[1] for k in dag.cone]
    if not rows:
        return False, 0
    cur_row = dag.start[1] if dag.start is not None else min(rows) - 1
    capped = dag.horizon is not None
    last = dag.horizon if capped else max(rows)
    return capped, max(int(last) - int(cur_row), 0)


def cone_depth_stats(full_maps: Iterable[dict | str]) -> dict[str, Any]:
    hist: Counter[int] = Counter()
    capped_hist: Counter[int] = Counter()
    n = 0
    for fm in full_maps:
        dag = parse_dag(json.loads(fm) if isinstance(fm, str) else fm)
        capped, d = _depth(dag)
        n += 1
        hist[d] += 1
        if capped:
            capped_hist[d] += 1
    depths = np.repeat(list(hist), list(hist.values())) if hist else np.zeros(0)
    n_cap = sum(capped_hist.values())
    return {
        "n": n,
        "n_cap_hit": n_cap,
        "cap_hit_frac": n_cap / n if n else 0.0,
        "depth_hist": dict(sorted(hist.items())),
        "depth_capped_hist": dict(sorted(capped_hist.items())),
        "depth_max": int(depths.max()) if n else 0,
        "depth_mean": float(depths.mean()) if n else 0.0,
        "depth_p50": float(np.percentile(depths, 50)) if n else 0.0,
        "depth_p95": float(np.percentile(depths, 95)) if n else 0.0,
    }


def load_full_maps(corpus_dir: str | pathlib.Path) -> list[str]:
    """``full_map`` of every decision in ``<seed>.npz`` (rows with no moves skipped as in train)."""
    out: list[str] = []
    for f in sorted(pathlib.Path(corpus_dir).glob("*.npz")):
        z = np.load(f, allow_pickle=False)
        has_moves = z["moves"] if "moves" in z.files else None
        for i, fm in enumerate(z["full_map"]):
            if has_moves is not None and not any(int(c) >= 0 for c in has_moves[i]):
                continue
            out.append(str(fm))
    return out


def main(argv: Sequence[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description="Cone cap-hit and reachable-depth over a corpus")
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--out")
    a = ap.parse_args(argv)
    res = cone_depth_stats(load_full_maps(a.corpus))
    text = json.dumps(res, indent=2)
    if a.out:
        pathlib.Path(a.out).write_text(text, encoding="utf-8")
    print(text)


if __name__ == "__main__":
    main()
