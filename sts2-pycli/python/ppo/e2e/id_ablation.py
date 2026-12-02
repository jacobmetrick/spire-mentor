"""Card-identity ablation of an e2e net checkpoint (GH #1197).

Question: a net trained only on Ironclad wins some A10 runs with the other four
characters. Does that come from generic card features (the 48-column content
prior and the live tactical values, gathered per card) or from what the net
learned about specific foreign cards through the content-ID embedding
(`ids.weight`)? Ironclad meets other characters' cards through Kaleidoscope,
Prismatic Gem, Colorful Philosophers and Splash, so those rows can be trained.

`build` writes a copy of a WP4b checkpoint in which ONLY the `ids.weight` rows of
the chosen characters' pool cards change; every other tensor, and every per-card
feature, stays bit-identical. Fills:

* ``random``: each card row gets its own distinct never-used row (ids >=
  `vocab.n_used`, which no token ever emits, so they hold their random
  initialization shrunk by the same weight decay): what a never-seen card is.
* ``mean``: every row gets the mean of the Ironclad pool card rows.
* ``unk``: every row gets the `UNK_CARD` row.

`build --fill starter_copy` is the opposite intervention: each character's
`STRIKE_*` / `DEFEND_*` row takes Ironclad's. The starter decks share these
cards' rules but not their ids, and basic cards never appear in rewards, so
Ironclad training never trains the other characters' starter rows.

`summarize` pairs ablated eval arms with a baseline arm seed by seed (exact
McNemar, Newcombe paired CI) and writes the per-seed table.

    python -m ppo.e2e.id_ablation build --src NET.pt --out ABL.pt --fill random
    python -m ppo.e2e.id_ablation summarize --evals DIR --char Silent \\
        --baseline base_silent --arm random=abl_silent ...
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import sys
from collections.abc import Mapping, Sequence
from pathlib import Path

import torch

from . import content_prior as CP
from . import decomp
from . import vocab as V
from .stats import mcnemar_exact, newcombe_paired, wilson

#: character -> its decomp card-pool class.
POOLS: Mapping[str, str] = {
    "Ironclad": "IroncladCardPool",
    "Silent": "SilentCardPool",
    "Defect": "DefectCardPool",
    "Regent": "RegentCardPool",
    "Necrobinder": "NecrobinderCardPool",
}
NEW_CHARS: tuple[str, ...] = ("Silent", "Defect", "Regent", "Necrobinder")
FILLS: tuple[str, ...] = ("random", "mean", "unk")
EMBED_KEY = "ids.weight"
_CARD_REF = re.compile(r"ModelDb\.Card<(\w+)>\(\)")


def pool_card_ids(character: str, version: str = decomp.DECOMP_VERSION) -> list[int]:
    """Content ids of every card the decomp lists in `character`'s card pool, in
    listing order. Raises if the decomp is absent or a card has no id."""
    d = decomp.models_dir("CardPools", version)
    if d is None:
        raise FileNotFoundError(f"no decomp CardPools for {version}")
    src = (d / f"{POOLS[character]}.cs").read_text(encoding="utf-8")
    ids, missing = [], []
    for cls in _CARD_REF.findall(src):
        i = CP.class_id("card", cls)
        (ids.append(i) if i is not None else missing.append(cls))
    if missing:
        raise KeyError(f"{character}: cards without a content id: {missing}")
    return ids


def unused_rows(n_rows: int, n_used: int) -> list[int]:
    """Embedding rows no content id maps to (never emitted, never trained)."""
    return list(range(n_used, n_rows))


def ablate(
    w: torch.Tensor,
    rows: Sequence[int],
    fill: str,
    *,
    n_used: int,
    mean_rows: Sequence[int] = (),
    unk_row: int = 1,
    seed: int = 1197,
) -> tuple[torch.Tensor, dict]:
    """A copy of embedding `w` with `rows` replaced per `fill`; returns it and a
    record of what each row got (for the experiment log)."""
    rows = list(rows)
    if len(set(rows)) != len(rows):
        raise ValueError("duplicate rows")
    if any(r >= n_used or r < 2 for r in rows):
        raise ValueError("rows must be real content ids (2 <= id < n_used)")
    out = w.clone()
    rec: dict = {"fill": fill, "rows": rows}
    if fill == "random":
        pool = unused_rows(w.shape[0], n_used)
        if len(pool) < len(rows):
            raise ValueError(f"{len(rows)} rows but only {len(pool)} unused rows")
        g = torch.Generator().manual_seed(seed)
        src = [pool[i] for i in torch.randperm(len(pool), generator=g)[: len(rows)].tolist()]
        out[rows] = w[src]
        rec.update(seed=seed, source_rows=src)
    elif fill == "mean":
        if not mean_rows:
            raise ValueError("mean fill needs mean_rows")
        out[rows] = w[list(mean_rows)].mean(0)
        rec.update(mean_rows=list(mean_rows), mean_norm=float(w[list(mean_rows)].mean(0).norm()))
    elif fill == "unk":
        out[rows] = w[unk_row]
        rec.update(unk_row=unk_row, unk_norm=float(w[unk_row].norm()))
    else:
        raise ValueError(f"fill {fill!r} not in {FILLS}")
    return out, rec


#: (Ironclad starter card, its per-character twins): same card, separate ids.
STARTER_TWINS: Mapping[str, tuple[str, ...]] = {
    "STRIKE_IRONCLAD": tuple(f"STRIKE_{c.upper()}" for c in NEW_CHARS),
    "DEFEND_IRONCLAD": tuple(f"DEFEND_{c.upper()}" for c in NEW_CHARS),
}


def copy_starters(w: torch.Tensor, v: V.Vocab) -> tuple[torch.Tensor, dict]:
    """A copy of embedding `w` in which every character's Strike and Defend take
    Ironclad's row. Basic cards never appear in rewards, so Kaleidoscope-style
    exposure never trains the other characters' starter rows."""
    out = w.clone()
    pairs = {}
    for src, twins in STARTER_TWINS.items():
        si = v.id("card", src)
        for t in twins:
            ti = v.id("card", t)
            if not v.has("card", t) or not v.has("card", src):
                raise KeyError(f"{src} or {t} not in the vocabulary")
            out[ti] = w[si]
            pairs[t] = src
    return out, {"fill": "starter_copy", "pairs": pairs}


def _sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def build(src: Path, out: Path, fill: str, chars: Sequence[str], seed: int) -> dict:
    orig = torch.load(src, map_location="cpu", weights_only=True)["state_dict"]
    ck = torch.load(src, map_location="cpu", weights_only=True)
    sd = ck["state_dict"]
    v = V.load()
    per_char = {c: pool_card_ids(c) for c in chars}
    rows = sorted({i for ids in per_char.values() for i in ids})
    if fill == "starter_copy":
        new, rec = copy_starters(sd[EMBED_KEY], v)
        per_char = {}
    else:
        new, rec = ablate(
            sd[EMBED_KEY],
            rows,
            fill,
            n_used=v.n_used,
            mean_rows=pool_card_ids("Ironclad"),
            unk_row=v.id("card", "UNK_CARD"),
            seed=seed,
        )
    sd[EMBED_KEY] = new
    out.parent.mkdir(parents=True, exist_ok=True)
    torch.save(ck, out)
    chk = torch.load(out, map_location="cpu", weights_only=True)["state_dict"]
    changed = [k for k in orig if not torch.equal(chk[k], orig[k])]
    if changed != [EMBED_KEY]:
        raise AssertionError(f"tensors changed besides {EMBED_KEY}: {changed}")
    rec.update(
        src=str(src),
        src_sha256=_sha(src),
        out=str(out),
        out_sha256=_sha(out),
        vocab_sha256=v.sha256,
        n_used=v.n_used,
        per_char=per_char,
        rows_changed=int((chk[EMBED_KEY] != orig[EMBED_KEY]).any(1).sum()),
    )
    return rec


def load_arm(arm_dir: Path) -> dict[int, dict]:
    """seed -> eval row of one `ppo.e2e.evaluate` arm (retries replace errors)."""
    rows: dict[int, dict] = {}
    for sub in ("shards", "retry"):
        for f in sorted((arm_dir / sub).glob("*.jsonl")):
            for line in f.read_text(encoding="utf-8").splitlines():
                if line.strip():
                    r = json.loads(line)
                    if sub == "shards" or rows.get(r["seed"], {}).get("outcome") == "error":
                        rows[r["seed"]] = r
    return rows


def paired(base: Mapping[int, dict], arm: Mapping[int, dict]) -> dict:
    """Paired comparison on the seeds both arms finished without error."""
    seeds = sorted(
        s
        for s in base
        if s in arm and "error" not in (base[s].get("outcome"), arm[s].get("outcome"))
    )
    bw = [bool(base[s]["won"]) for s in seeds]
    aw = [bool(arm[s]["won"]) for s in seeds]
    both = sum(x and y for x, y in zip(bw, aw))
    only_base = sum(x and not y for x, y in zip(bw, aw))
    only_arm = sum(y and not x for x, y in zip(bw, aw))
    neither = len(seeds) - both - only_base - only_arm
    lo, hi = newcombe_paired(both, only_arm, only_base, neither)
    n = len(seeds)
    return {
        "n": n,
        "base_wins": sum(bw),
        "arm_wins": sum(aw),
        "base_ci": wilson(sum(bw), n),
        "arm_ci": wilson(sum(aw), n),
        "diff": (sum(aw) - sum(bw)) / max(1, n),
        "diff_ci": (lo, hi),
        "only_base": only_base,
        "only_arm": only_arm,
        "mcnemar_p": mcnemar_exact(only_arm, only_base),
        "base_floor": _mean_floor(base, seeds),
        "arm_floor": _mean_floor(arm, seeds),
    }


def _mean_floor(rows: Mapping[int, dict], seeds: Sequence[int]) -> float:
    """Mean total floor reached: how far a run gets, a finer signal than wins."""
    fl = [float(rows[s].get("final", {}).get("total_floor", 0)) for s in seeds]
    return sum(fl) / max(1, len(fl))


def summarize(
    evals: Path, char: str, baseline: str, arms: Mapping[str, str]
) -> tuple[list[dict], list[dict]]:
    """(one summary row per arm, per-seed rows) for one character."""
    base = load_arm(evals / baseline)
    loaded = {label: load_arm(evals / a) for label, a in arms.items()}
    summary = [
        {"character": char, "arm": label, **paired(base, rows)} for label, rows in loaded.items()
    ]
    per_seed = []
    for s in sorted(base):
        r = {"character": char, "seed": s, "baseline": int(bool(base[s].get("won")))}
        for label, rows in loaded.items():
            r[label] = int(bool(rows[s]["won"])) if s in rows else ""
        per_seed.append(r)
    return summary, per_seed


def main(argv: Sequence[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="python -m ppo.e2e.id_ablation", description=(__doc__ or "").split("\n\n")[0]
    )
    sub = ap.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build", help="write an ablated checkpoint")
    b.add_argument("--src", type=Path, required=True)
    b.add_argument("--out", type=Path, required=True)
    b.add_argument("--fill", choices=(*FILLS, "starter_copy"), required=True)
    b.add_argument("--chars", nargs="+", default=list(NEW_CHARS), choices=list(NEW_CHARS))
    b.add_argument("--seed", type=int, default=1197)
    b.add_argument("--record", type=Path, help="write the build record (JSON) here")
    s = sub.add_parser("summarize", help="pair ablated arms with a baseline arm")
    s.add_argument(
        "--evals", type=Path, required=True, help="the evaluate --evals panel dir (…/DEV)"
    )
    s.add_argument("--char", required=True)
    s.add_argument("--baseline", required=True)
    s.add_argument("--arm", action="append", default=[], help="LABEL=ARM_DIR_NAME")
    s.add_argument("--csv", type=Path, help="append per-seed rows here")
    a = ap.parse_args(argv)
    if a.cmd == "build":
        rec = build(a.src, a.out, a.fill, a.chars, a.seed)
        if a.record:
            a.record.write_text(json.dumps(rec, indent=1), encoding="utf-8")
        print(f"{a.fill}: {rec['rows_changed']} rows changed -> {a.out} ({rec['out_sha256'][:12]})")
        return 0
    arms = dict(x.split("=", 1) for x in a.arm)
    summary, per_seed = summarize(a.evals, a.char, a.baseline, arms)
    for r in summary:
        print(
            f"{r['character']:12s} {r['arm']:8s} {r['base_wins']}/{r['n']} -> {r['arm_wins']}/{r['n']} "
            f"diff {100 * r['diff']:+.1f}pp [{100 * r['diff_ci'][0]:+.1f}, {100 * r['diff_ci'][1]:+.1f}] "
            f"only-base {r['only_base']} only-arm {r['only_arm']} McNemar p {r['mcnemar_p']:.2g} "
            f"floor {r['base_floor']:.1f} -> {r['arm_floor']:.1f}"
        )
    if a.csv:
        new = not a.csv.exists()
        with a.csv.open("a", encoding="utf-8", newline="") as f:
            w = csv.DictWriter(f, fieldnames=list(per_seed[0]))
            if new:
                w.writeheader()
            w.writerows(per_seed)
    return 0


if __name__ == "__main__":
    sys.exit(main())
