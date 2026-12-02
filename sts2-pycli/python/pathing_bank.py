"""Drill bank for the workbench pathing trainer (`web/pathing.html`).

Design: `docs/superpowers/specs/2026-11-09-workbench-pathing-trainer-design.md`.

Every act-1 path of a map is a plan. A plan is played by Instinct (the e2e
Ironclad net) with one fixed bail-out rule, at three skill levels (combat
noise ε), over common-random-number (CRN) rollouts that re-deal the hidden
rooms. Rollouts stop at the start of act 2 and score the net's value there,
calibrated to a win probability per level (`fit_logistic`).

The pure functions here (paths, features, the bail rule, scoring, pick-3,
room values) need no engine and are unit-tested. The engine stages
(`maps`, `rollouts`) import `ppo.e2e` lazily and need a wheel with
`RunManager.redeal_hidden_rooms` (branch `exp/snapshot-pool-solver`):

    STS2_GAME_VERSION=v0.111.0 PYTHONPATH=<snappool>/sts2-pycli/python:<this>/sts2-pycli/python \\
        python -m pathing_bank maps --ckpt CKPT --seed-start 161000000 --n-maps 40 --out MAPS.jsonl
    ... -m pathing_bank rollouts --ckpt CKPT --maps MAPS.jsonl --rollouts 16 --eps 0.07 --out R.jsonl
    ... -m pathing_bank shortlist --maps MAPS.jsonl --rolls A.jsonl --level pro=0:CAL0.jsonl ... --out SHORT.jsonl
    ... -m pathing_bank build --maps MAPS.jsonl --rolls A.jsonl,B.jsonl --level pro=0:CAL0.jsonl ... \\
        --meta '{"game_version": ..., "character": ..., "ascension": ..., "checkpoint": ...}' --ckpt CKPT --out bank.json

`--level NAME=EPS:PROBE.jsonl` names a level, its combat noise, and the
full-run probe rows (`act_plan_probe.py`) its calibration is fitted on.
"""

from __future__ import annotations

import argparse
import hashlib
import itertools
import json
import math
import multiprocessing as mp
import os
import random
import sys
import time
from collections.abc import Callable, Iterable, Mapping, Sequence
from typing import Any

Coord = tuple[int, int]

BAIL_HP = 0.5
MAX_PATHS = 250
WEAK_HALLWAY = (
    3  # act 1's weak-pool hallway encounters (Overgrowth/Underdocks NumberOfWeakEncounters)
)
FAR = 10**6
LEVELS = (("beginner", 0.1), ("intermediate", 0.07), ("pro", 0.0))

# ── map helpers ──────────────────────────────────────────────────────────────


def node_map(fm: Mapping[str, Any]) -> dict[Coord, Mapping[str, Any]]:
    """`full_map()` rows as `{(col, row): node}`."""
    return {(int(n["col"]), int(n["row"])): n for r in fm.get("rows") or [] for n in r}


def kids(n: Mapping[str, Any]) -> list[Coord]:
    return [(int(c["col"]), int(c["row"])) for c in n.get("children") or []]


def start_coords(nodes: Mapping[Coord, Mapping[str, Any]], cur: Coord | None) -> list[Coord]:
    """The rooms the next move can reach: the current room's children, or the
    first row above the act's entrance when there is no current room."""
    if cur is not None and cur in nodes:
        return [k for k in kids(nodes[cur]) if k in nodes]
    row = (cur[1] if cur else 0) + 1
    return sorted(k for k in nodes if k[1] == row)


def enumerate_paths(
    nodes: Mapping[Coord, Mapping[str, Any]], starts: Iterable[Coord]
) -> list[list[Coord]]:
    """Every path from a start room to a room with no children (the row before the boss)."""
    out: list[list[Coord]] = []

    def go(k: Coord, acc: list[Coord]) -> None:
        acc = [*acc, k]
        nxt = [c for c in kids(nodes[k]) if c in nodes]
        if not nxt:
            out.append(acc)
            return
        for c in nxt:
            go(c, acc)

    for s in starts:
        if s in nodes:
            go(s, [])
    return out


def room_types(nodes: Mapping[Coord, Mapping[str, Any]], path: Sequence[Coord]) -> list[str]:
    return [str(nodes[k].get("type")) for k in path]


def features(types: Sequence[str]) -> dict[str, int]:
    """The path features the trainer's rule tags speak about."""
    el = [i for i, t in enumerate(types) if t == "Elite"]
    mon = [i for i, t in enumerate(types) if t == "Monster"]
    gaps = [sum(t == "RestSite" for t in types[a + 1 : b]) for a, b in itertools.pairwise(el)]
    return {
        "elites": len(el),
        "rests": sum(t == "RestSite" for t in types),
        "shops": sum(t == "Shop" for t in types),
        "unknowns": sum(t == "Unknown" for t in types),
        "monsters": len(mon),
        "hard_hallway": max(len(mon) - WEAK_HALLWAY, 0),
        "rest_before_elite": int(bool(el) and "RestSite" in types[: el[0]]),
        "elite_pairs_no_rest": sum(g == 0 for g in gaps),
    }


# The within-map regression's columns (a 4th-or-later hallway fight is the
# reference room; path length is fixed per act so the counts are not free).
VALUE_FEATS = ("elites", "rests", "shops", "unknowns", "rest_before_elite", "elite_pairs_no_rest")

# ── the bail-out rule ────────────────────────────────────────────────────────


def dist_to_rest(nodes: Mapping[Coord, Mapping[str, Any]], k: Coord, memo: dict[Coord, int]) -> int:
    """Rooms from `k` (counted from 0 at a rest site) to the nearest reachable rest site."""
    if k in memo:
        return memo[k]
    n = nodes.get(k)
    if n is None:
        return FAR
    if n.get("type") == "RestSite":
        memo[k] = 0
        return 0
    nxt = [c for c in kids(n) if c in nodes]
    memo[k] = 1 + min((dist_to_rest(nodes, c, memo) for c in nxt), default=FAR)
    return memo[k]


def must_bail(
    plan: Sequence[Coord], row: int, hp: int, max_hp: int, nodes: Mapping[Coord, Mapping[str, Any]]
) -> bool:
    """HP below the bar and the plan's next elite (from `row` on) comes before its next rest site."""
    if hp >= BAIL_HP * max_hp:
        return False
    for k in plan:
        if k[1] < row:
            continue
        t = nodes[k].get("type")
        if t == "RestSite":
            return False
        if t == "Elite":
            return True
    return False


class PlanSteer:
    """Steers act-1 map moves along a plan, with the bail-out rule.

    `choose` gets the current room, HP and the move options `{coord: idx}`;
    it returns the option index to take, or None to let the net choose.
    Modes: `plan` (follow the line), `bail` (head for the nearest rest site),
    `free` (the net paths the rest of the act).
    """

    def __init__(
        self,
        plan: Sequence[Coord] | None,
        nodes: Mapping[Coord, Mapping[str, Any]],
        bail: bool = True,
    ):
        self.plan = [tuple(k) for k in plan] if plan else None
        self.nodes = nodes
        self.bail = bail  # False: follow the line whatever the HP (flowchart drill's no-bail arm)
        self.pos = {k[1]: k for k in self.plan} if self.plan else {}
        self.mode = "free" if self.plan is None else "plan"
        self.bail_floor: int | None = None
        self._memo: dict[Coord, int] = {}

    def observe(self, cur: Coord | None) -> None:
        """Call at EVERY decision, not only at map moves: a rest site with one
        exit never shows up as a map decision (the env plays forced moves), so
        `choose` alone would never see the bail reach its rest site."""
        if (
            self.mode == "bail"
            and cur is not None
            and cur in self.nodes
            and self.nodes[cur].get("type") == "RestSite"
        ):
            self.mode = "free"

    def choose(
        self,
        cur: Coord | None,
        hp: int,
        max_hp: int,
        options: Mapping[Coord, int],
        floor: int,
        net_pick: Callable[[], int] | None = None,
    ) -> int | None:
        self.observe(cur)
        if self.mode == "free" or len(options) < 2:
            return None
        row = (cur[1] if cur else 0) + 1
        if (
            self.mode == "plan"
            and self.bail
            and must_bail(self.plan or [], row, hp, max_hp, self.nodes)
        ):
            self.mode, self.bail_floor = "bail", floor
        if self.mode == "plan":
            idx = options.get(self.pos.get(row, (-1, -1)))
            if idx is None:
                self.mode = "free"  # off the plan (a jump); the net takes over
            return idx
        dist = {k: dist_to_rest(self.nodes, k, self._memo) for k in options}
        best = min(dist.values())
        if best >= FAR:
            self.mode = "free"
            return None
        tied = [options[k] for k, v in dist.items() if v == best]
        if len(tied) > 1 and net_pick is not None:
            p = net_pick()
            if p in tied:
                return p
        return tied[0]


# ── scoring ──────────────────────────────────────────────────────────────────


def sigmoid(x: float) -> float:
    return 1.0 / (1.0 + math.exp(-x)) if x > -500 else 0.0


def fit_logistic(v: Sequence[float], won: Sequence[float], iters: int = 50) -> tuple[float, float]:
    """`P(win) = sigmoid(a + b*v)` by Newton's method (two parameters)."""
    a, b = 0.0, 1.0
    for _ in range(iters):
        ga = gb = haa = hab = hbb = 0.0
        for x, y in zip(v, won, strict=True):
            p = sigmoid(a + b * x)
            w = p * (1 - p)
            ga += y - p
            gb += (y - p) * x
            haa += w
            hab += w * x
            hbb += w * x * x
        det = haa * hbb - hab * hab + 1e-12
        da = (hbb * ga - hab * gb) / det
        db = (haa * gb - hab * ga) / det
        a, b = a + da, b + db
        if abs(da) + abs(db) < 1e-9:
            break
    return a, b


def rollout_score(row: Mapping[str, Any], cal: tuple[float, float]) -> float:
    """0 for a death in act 1, else the calibrated win chance at the act-2 start."""
    if row.get("v") is None:
        return 0.0
    return sigmoid(cal[0] + cal[1] * float(row["v"]))


def paired_scores(mat: Sequence[Sequence[float]]) -> list[dict[str, float]]:
    """Per path (rows of `mat`, one column per CRN rollout): mean, the paired
    difference to the best path and its SE, and the rank (1 = best)."""
    n_r = len(mat[0]) if mat else 0
    means = [sum(r) / n_r for r in mat]
    b = max(range(len(mat)), key=lambda i: means[i])
    out = []
    for i, r in enumerate(mat):
        d = [x - y for x, y in zip(r, mat[b], strict=True)]
        md = sum(d) / n_r
        var = sum((x - md) ** 2 for x in d) / (n_r - 1) if n_r > 1 else 0.0
        out.append({"mean": means[i], "d_best": md, "se_best": math.sqrt(var / n_r)})
    order = sorted(range(len(mat)), key=lambda i: -means[i])
    for rank, i in enumerate(order, 1):
        out[i]["rank"] = rank
    return out


def within_noise(s: Mapping[str, float], k: float = 2.0) -> bool:
    """A path whose paired gap to the best is within `k` SE counts as a best path."""
    return -s["d_best"] < k * max(s["se_best"], 1e-9)


def pick3(
    scores: Sequence[Mapping[str, float]],
    feats: Sequence[Mapping[str, int]],
    k: float = 2.0,
    n_total: int | None = None,
) -> list[int] | None:
    """[best, near miss, trap] path indices, or None when no triple is clearly separated.

    Near miss: the best-ranked path in the top quarter whose gap to the best is
    at least `k` paired SE. Trap: among clearly worse paths, the most tempting
    one — most elites with no rest before the first elite, else most hard
    hallway fights, else most unknowns. `n_total` is the map's path count when
    `scores` is a shortlist (ranks are over all paths).
    """
    n = len(scores)
    best = min(range(n), key=lambda i: scores[i]["rank"])
    worse = [i for i in range(n) if i != best and not within_noise(scores[i], k)]
    if len(worse) < 2:
        return None
    top_q = max(2, math.ceil((n_total or n) / 4))
    near = [i for i in worse if scores[i]["rank"] <= top_q]
    if not near:
        return None
    nm = min(near, key=lambda i: scores[i]["rank"])
    rest = [i for i in worse if i != nm]

    def tempt(i: int) -> tuple[int, int, int]:
        f = feats[i]
        return (f["elites"] * (1 - f["rest_before_elite"]), f["hard_hallway"], f["unknowns"])

    trap = max(rest, key=lambda i: (tempt(i), -scores[i]["rank"]))
    return [best, nm, trap]


def room_values(
    maps: Iterable[tuple[Sequence[float], Sequence[Mapping[str, int]]]],
) -> dict[str, float]:
    """Within-map least squares of path score on `VALUE_FEATS` (map-demeaned)."""
    rows_x: list[list[float]] = []
    rows_y: list[float] = []
    for ys, fs in maps:
        if len(ys) < 2:
            continue
        my = sum(ys) / len(ys)
        mx = [sum(f[c] for f in fs) / len(fs) for c in VALUE_FEATS]
        for y, f in zip(ys, fs, strict=True):
            rows_x.append([f[c] - m for c, m in zip(VALUE_FEATS, mx, strict=True)])
            rows_y.append(y - my)
    k = len(VALUE_FEATS)
    xtx = [[sum(r[i] * r[j] for r in rows_x) for j in range(k)] for i in range(k)]
    xty = [sum(r[i] * y for r, y in zip(rows_x, rows_y, strict=True)) for i in range(k)]
    beta = _solve(xtx, xty)
    return {c: round(b, 4) for c, b in zip(VALUE_FEATS, beta, strict=True)}


def _solve(a: list[list[float]], b: list[float]) -> list[float]:
    """Gaussian elimination with a tiny ridge (columns may be constant)."""
    n = len(b)
    m = [[*row, rhs] for row, rhs in zip(a, b, strict=True)]
    for i in range(n):
        m[i][i] += 1e-9
    for c in range(n):
        p = max(range(c, n), key=lambda r: abs(m[r][c]))
        m[c], m[p] = m[p], m[c]
        if abs(m[c][c]) < 1e-12:
            continue
        for r in range(n):
            if r != c:
                f = m[r][c] / m[c][c]
                m[r] = [x - f * y for x, y in zip(m[r], m[c], strict=True)]
    return [m[i][n] / m[i][i] if abs(m[i][i]) > 1e-12 else 0.0 for i in range(n)]


# ── engine stages ────────────────────────────────────────────────────────────

_POL = None


def _policy(ckpt: str) -> Any:
    global _POL
    if _POL is None:
        import torch

        torch.set_num_threads(1)
        from ppo.e2e import net as N

        _POL = N.make_student(ckpt)
    return _POL


def _to_choice(seed: int, pol: Any) -> tuple[Any, Any]:
    """Greedy play to the first map decision with two or more moves."""
    from ppo.e2e import contracts as C
    from ppo.e2e.env import E2EDecision, E2EEnv

    pol.begin_run(seed)
    env = E2EEnv(seed)
    d = env.reset()
    while isinstance(d, E2EDecision):
        if d.dtype == C.DT["MAP"] and len(d.members) >= 2:
            return env, d
        (c,) = pol.act_decisions([d])
        d = env.step(c)
    return env, None


def map_task(args: tuple[int, str]) -> dict[str, Any]:
    seed, ckpt = args
    pol = _policy(ckpt)
    env, d = _to_choice(seed, pol)
    if d is None or int(env.rm.act_index) != 1:
        return {"seed": seed, "skip": "no_act1_map_choice"}
    rm = env.rm
    if not hasattr(rm, "redeal_hidden_rooms"):
        raise RuntimeError(
            "this wheel lacks RunManager.redeal_hidden_rooms (exp/snapshot-pool-solver)"
        )
    fm = rm.full_map()
    nodes = node_map(fm)
    cur = rm.map_coord()
    paths = enumerate_paths(nodes, start_coords(nodes, tuple(cur) if cur else None))
    if len(paths) > MAX_PATHS:
        return {"seed": seed, "skip": f"{len(paths)}_paths"}
    return {
        "seed": seed,
        "floor": int(d.floor),
        "hp": int(rm.current_hp),
        "max_hp": int(rm.max_hp),
        "gold": int(rm.gold),
        "deck": [[str(c), bool(u)] for c, u in rm.master_deck_detailed()],
        "relics": [str(x) for x in rm.relics()],
        "potions": [str(x) for x in rm.potions()],
        "map": fm,
        "paths": paths,
        "feats": [features(room_types(nodes, p)) for p in paths],
    }


def _value(pol: Any, d: Any) -> float:
    import torch
    from ppo.e2e import net as N

    with torch.no_grad():
        return float(pol.net(N.to_batch(pol.row(d), "cpu")).value[0])


def _play_act1(
    env: Any, d: Any, pol: Any, steer: PlanSteer, eps: float, rng: random.Random
) -> dict[str, Any]:
    """Play until the first act-2 decision (value there) or the run's end."""
    from ppo.e2e import contracts as C
    from ppo.e2e.env import E2EDecision

    while isinstance(d, E2EDecision) and not d.bootstrap:
        rm = env.rm
        if int(rm.act_index) >= 2:
            return {"v": _value(pol, d), "hp": int(rm.current_hp), "bail": steer.bail_floor}
        here = rm.map_coord()
        steer.observe((int(here[0]), int(here[1])) if here else None)
        choice = None
        if d.dtype == C.DT["MAP"] and len(d.members) >= 2:
            cur = rm.map_coord()
            cur = (int(cur[0]), int(cur[1])) if cur else None
            row = (cur[1] if cur else 0) + 1
            opts: dict[Coord, int] = {}
            for i, mem in enumerate(d.members):
                a = d.actions[mem[0]]
                if a.get("action") == "move" and "col" in a:
                    opts.setdefault((int(a["col"]), row), i)
            choice = steer.choose(
                cur,
                int(rm.current_hp),
                int(rm.max_hp),
                opts,
                int(d.floor),
                lambda d=d: pol.act_decisions([d])[0],
            )
        if choice is None:
            if eps and d.dtype in C.COMBAT_DTYPES and rng.random() < eps:
                choice = rng.randrange(len(d.members))
            else:
                (choice,) = pol.act_decisions([d])
        d = env.step(choice)
    t = env.terminal
    if t is None or t.outcome != "lost":
        # capped, an engine error, a segment bootstrap: not a death. Flagged so
        # `stage_matrix` drops the whole rollout (every path) and keeps the pairing.
        return {
            "v": None,
            "err": t.outcome if t is not None else "bootstrap",
            "bail": steer.bail_floor,
        }
    return {"v": None, "won": False, "outcome": "lost", "bail": steer.bail_floor}


STAGE_B_OFFSET = 1000  # stage-B rollouts use fresh re-deals: r + this offset
STAGE_F_OFFSET = (
    2000  # flowchart-drill rollouts: fresh again (the max-elite pick is in-sample on A/B)
)
STAGE_G_OFFSET = 4000  # rule-study rollouts (experiments/pathing-trainer/rules): fresh again
# Stage F arms, in order: (which path, bail rule on).
FLOW_ARMS = (("best", True), ("maxe", True), ("maxe", False), ("best", False))
SHORTLIST_TOP = 16
SHORTLIST_CAP = 24
SHORTLIST_TRAPS = 4


def roll_task(args: tuple[Any, ...]) -> dict[str, Any]:
    """One CRN re-deal of one map at one level: every listed path plays the same re-deal.

    `args` is (seed, r, ckpt, paths, idx, eps, stage[, bails]): `bails`, one
    flag per entry of `idx`, turns the bail rule off for that arm (stage F
    plays the same path with and without it)."""
    seed, r, ckpt, paths, idx, eps, stage = args[:7]
    bails = args[7] if len(args) > 7 else [True] * len(idx)
    from ppo.e2e.env import E2EEnv

    pol = _policy(ckpt)
    env, _d = _to_choice(seed, pol)
    snap = env.rm.clone()
    nodes = node_map(snap.full_map())
    s = (seed * 7919 + r * 104729 + 1) & 0x7FFFFFFF
    out = []
    for i, bail in zip(idx, bails, strict=True):
        rm = snap.clone()
        rm.reseed_run(s)
        rm.redeal_hidden_rooms()
        pol.begin_run(seed)
        e2 = E2EEnv(seed, rm=rm)
        steer = PlanSteer([tuple(k) for k in paths[i]], nodes, bail=bool(bail))
        try:
            res = _play_act1(e2, e2.reset(), pol, steer, eps, random.Random(s * 31 + 7))
        except Exception as ex:  # one bad rollout must not kill the bank
            res = {"v": None, "err": f"{type(ex).__name__}:{ex}"[:200]}
        out.append(res)
    row = {"seed": seed, "r": r, "eps": eps, "stage": stage, "idx": idx, "res": out}
    if len(args) > 7:
        row["bails"] = [int(b) for b in bails]
    return row


def _pool(fn: Any, jobs: list[Any], procs: int, out_path: str, every: int) -> None:
    t0 = time.time()
    with mp.get_context("spawn").Pool(procs) as pool, open(out_path, "a", encoding="utf-8") as f:
        for i, row in enumerate(pool.imap_unordered(fn, jobs), 1):
            f.write(json.dumps(row) + "\n")
            f.flush()
            if i % every == 0 or i == len(jobs):
                print(f"{i}/{len(jobs)} tasks, {time.time() - t0:.0f}s", flush=True)


def _read_jsonl(path: str) -> list[dict[str, Any]]:
    with open(path, encoding="utf-8") as f:
        return [json.loads(x) for x in f if x.strip()]


# ── build ────────────────────────────────────────────────────────────────────


def calibration_from_probe(path: str) -> tuple[float, float]:
    """Fit P(win | value at the act-2 start) on full-run probe rows (`act_plan_probe.py`)."""
    v, won = [], []
    for row in _read_jsonl(path):
        a2 = row.get("act2") or {}
        if row.get("won") is None or a2.get("v") is None:
            continue
        v.append(float(a2["v"]))
        won.append(float(row["won"]))
    return fit_logistic(v, won)


def level_win_rate(path: str) -> float | None:
    """The level's full-run win rate: the probe's `free` arm (the net pathing
    on its own at that level's combat noise)."""
    won = [
        float(r["won"])
        for r in _read_jsonl(path)
        if r.get("arm") == "free" and r.get("won") is not None
    ]
    return sum(won) / len(won) if won else None


def _failed(res: Mapping[str, Any]) -> bool:
    return bool(res.get("err") or res.get("error"))


def clean_cells(
    rows: Iterable[Mapping[str, Any]], seed: int, eps: float, stage: str
) -> list[Mapping[str, Any]]:
    """The rollouts (cells) of one map, level and stage, in r order: only those
    covering the first cell's path set, and none with a failed path (a capped
    or errored playout is not a death, and dropping the whole rollout keeps
    the CRN pairing across paths)."""
    cells = sorted(
        (
            x
            for x in rows
            if x["seed"] == seed and x["stage"] == stage and abs(x["eps"] - eps) < 1e-9
        ),
        key=lambda x: x["r"],
    )
    if not cells:
        return []
    want = set(cells[0]["idx"])
    return [c for c in cells if set(c["idx"]) == want and not any(_failed(r) for r in c["res"])]


def stage_matrix(
    rows: Iterable[Mapping[str, Any]], seed: int, eps: float, stage: str, cal: tuple[float, float]
) -> dict[int, list[float]]:
    """Per path index, the scores of its rollouts in `stage` (r order; complete cells only)."""
    cells = clean_cells(rows, seed, eps, stage)
    if not cells:
        return {}
    out: dict[int, list[float]] = {i: [] for i in cells[0]["idx"]}
    for c in cells:
        for i, res in zip(c["idx"], c["res"], strict=True):
            out[i].append(rollout_score(res, cal))
    return out


def _mean_se(xs: Sequence[float]) -> tuple[float, float]:
    n = len(xs)
    m = sum(xs) / n
    v = sum((x - m) ** 2 for x in xs) / (n - 1) if n > 1 else 0.0
    return m, math.sqrt(v / n)


def shortlist(a_scores: Sequence[Sequence[float]], feats: Sequence[Mapping[str, int]]) -> list[int]:
    """Stage-B candidates from stage-A scores: the top paths, every path within
    2 SE of the stage-A leader (capped), and the most tempting worse paths."""
    sc = paired_scores(a_scores)
    order = sorted(range(len(sc)), key=lambda i: sc[i]["rank"])
    keep = order[:SHORTLIST_TOP]
    for i in order[SHORTLIST_TOP:]:
        if len(keep) >= SHORTLIST_CAP:
            break
        if within_noise(sc[i]):
            keep.append(i)
    rest = [i for i in order if i not in keep]

    def tempt(i: int) -> tuple[int, int, int]:
        f = feats[i]
        return (f["elites"] * (1 - f["rest_before_elite"]), f["hard_hallway"], f["unknowns"])

    keep += sorted(rest, key=lambda i: tempt(i), reverse=True)[:SHORTLIST_TRAPS]
    return sorted(keep)


def leader_inflation(
    a: Mapping[int, Sequence[float]], b: Mapping[int, Sequence[float]], n_paths: int
) -> float | None:
    """How much the stage-A leader's stage-A mean overstates it: its stage-A
    mean minus its stage-B mean (the winner's curse of picking the best of
    ~100 noisy estimates). None if stage B lacks the leader."""
    sa = paired_scores([list(a[i]) for i in range(n_paths)])
    best = min(range(n_paths), key=lambda i: sa[i]["rank"])
    if not b.get(best):
        return None
    return _mean_se(a[best])[0] - _mean_se(b[best])[0]


def level_scores(
    a: Mapping[int, Sequence[float]],
    b: Mapping[int, Sequence[float]],
    n_paths: int,
    inflation: float = 0.0,
) -> list[dict[str, float]]:
    """Every path's honest score at one level.

    The best path b* is the stage-A leader (`promote_best` may then replace
    it with a stronger one); its reference value is its stage-B
    mean (fresh re-deals, so no winner's curse). A shortlisted path's gap to b*
    is CRN-paired on stage B. Any other path's gap is its CRN-paired stage-A
    gap to b*, with that gap's SE, plus `inflation` (capped at 0), and its
    mean is b*'s stage-B mean plus the gap (clamped to [0, 1]). The stage-A
    gap alone is too large by b*'s winner's curse (5-13pp in bank v1), so the
    caller passes that curse pooled over the level's maps
    (`leader_inflation`); a per-map correction would bring back the re-deal
    noise the pairing removes (stage-A mean minus stage-B mean, unpaired).
    Rank is by stage-A mean."""
    mat = [list(a[i]) for i in range(n_paths)]
    sa = paired_scores(mat)
    best = min(range(n_paths), key=lambda i: sa[i]["rank"])
    out = []
    if best not in b or not b[best]:
        raise ValueError("stage B lacks the stage-A leader")
    bm = _mean_se(b[best])[0]
    for i in range(n_paths):
        if b.get(i):
            d = [x - y for x, y in zip(b[i], b[best], strict=True)]
            md, sed = _mean_se(d)
            mean = _mean_se(b[i])[0]
            paired = True
        else:
            md, sed = min(0.0, sa[i]["d_best"] + inflation), sa[i]["se_best"]
            mean = min(1.0, max(0.0, bm + md))
            paired = False
        out.append(
            {"mean": mean, "d_best": md, "se_best": sed, "rank": sa[i]["rank"], "paired": paired}
        )
    return out


def promote_best(
    sc: Sequence[Mapping[str, Any]],
    cells: Sequence[Mapping[str, Any]],
    cal: tuple[float, float],
    min_n: int = 8,
) -> tuple[list[dict[str, Any]], dict[str, Any]] | None:
    """Grade against the strongest known path instead of the stage-A leader.

    The stage-A leader is the top of ~100 noisy estimates, so it is often not
    the best path: on fresh re-deals (stage G) the shortlisted path with the
    highest stage-B mean beat it by 1.3pp on average, and a points rule a
    player can run in their head beat it by 1.7pp. When stage G played both on
    the same re-deals and the top path won there (`g` > 0, its paired lead
    over the leader), it becomes the best path: every gap is shifted by `g`
    (SEs combined), its mean is the leader's plus `g`, and it takes rank 1.
    Where the leader won stage G it stays: promoting regardless would show a
    "best plan" scoring below the leader. Picking the better of the two on the
    rollouts that score it inflates the reference by at most the mean of
    max(g, 0) minus the mean of g: 0.5 / 0.6 / 1.3pp at Beginner /
    Intermediate / Pro in bank v1 (an upper bound: part of it is real).

    Returns (scores, ref) or None when nothing changes. `ref` carries the
    stage-G safety and value of the new best path for the flowchart."""
    n = len(sc)
    lead = min(range(n), key=lambda i: sc[i]["rank"])
    top = max((i for i in range(n) if sc[i]["paired"]), key=lambda i: sc[i]["mean"], default=lead)
    if top == lead or len(cells) < min_n or not {lead, top} <= set(cells[0]["idx"]):
        return None
    jt, jl = cells[0]["idx"].index(top), cells[0]["idx"].index(lead)
    g, se_g = _mean_se(
        [rollout_score(c["res"][jt], cal) - rollout_score(c["res"][jl], cal) for c in cells]
    )
    if g <= 0:
        return None
    order = [top, *sorted((i for i in range(n) if i != top), key=lambda i: sc[i]["rank"])]
    rank = {i: k + 1 for k, i in enumerate(order)}
    out: list[dict[str, Any]] = []
    for i, s in enumerate(sc):
        if i == top:
            mean = min(1.0, sc[lead]["mean"] + g)
            out.append({**s, "mean": mean, "d_best": 0.0, "se_best": 0.0, "rank": 1})
        else:
            se = math.hypot(s["se_best"], se_g)
            out.append({**s, "d_best": s["d_best"] - g, "se_best": se, "rank": rank[i]})
    res = [c["res"][jt] for c in cells]
    surv, up = survival_upside(res, cal)
    bail = sum(r.get("bail") is not None for r in res) / len(res)
    ref = {"best": top, "lead": lead, "g": g, "se_g": se_g, "surv": surv, "up": up, "bail": bail}
    return out, ref


COUNT_POINTS = {"Elite": 5, "RestSite": 3, "Shop": 3, "Unknown": 2}
COUNT_EARLY_FLOOR = 6  # an elite on this row or earlier costs 3
COUNT_EARLY, COUNT_CHAIN = 3, 2


def count_points(nodes: Mapping[Coord, Mapping[str, Any]], path: Sequence[Coord]) -> int:
    """The Count-it drill's rule (mirrors `web/src/pathing/count.ts`): elite 5,
    rest site 3, shop 3, ? room 2; -3 per elite on row 6 or earlier; -2 per
    elite with no rest site since the elite before it. The pre-boss rest site
    (on every path) is not counted."""
    path = [tuple(k) for k in path]
    types = room_types(nodes, path)
    if types and types[-1] == "RestSite":
        types, path = types[:-1], path[:-1]
    total, rested = 0, True
    for t, k in zip(types, path, strict=True):
        total += COUNT_POINTS.get(t, 0)
        if t == "Elite":
            total -= COUNT_EARLY * (k[1] <= COUNT_EARLY_FLOOR) + COUNT_CHAIN * (not rested)
            rested = False
        elif t == "RestSite":
            rested = True
    return total


def count_entry(
    nodes: Mapping[Coord, Mapping[str, Any]],
    paths: Sequence[Sequence[Coord]],
    best: int,
    cells: Sequence[Mapping[str, Any]],
    cal: tuple[float, float],
    rivals: Sequence[int] = (),
    min_n: int = 8,
) -> dict[str, Any] | None:
    """The count's pick (highest count, ties: lowest index) and its gap to the
    best plan, CRN-paired on stage G's fresh re-deals, which played it. The
    bank's own gap for that path is a stage-A/B estimate, too noisy to tell
    the pick's few real misses from its many ties.

    When the best plan was chosen among `best` and `rivals` on these same
    re-deals (`promote_best`), the reference is cross-fitted: chosen on the
    even re-deals and scored on the odd ones, and the other way round, so the
    choice does not flatter it (0.4-0.7pp on average in bank v1). None when
    stage G lacks the paths."""
    pts = [count_points(nodes, p) for p in paths]
    pick = pts.index(max(pts))
    refs = sorted({best, *rivals})
    if refs == [pick]:
        return {"pick": pick, "d": 0.0, "se": 0.0, "n": len(cells)}
    if len(cells) < min_n or not {pick, *refs} <= set(cells[0]["idx"]):
        return None
    col = {
        i: [rollout_score(c["res"][cells[0]["idx"].index(i)], cal) for c in cells]
        for i in {pick, *refs}
    }
    diffs: list[float] = []
    for fit, score in ((0, 1), (1, 0)):
        ref = max(refs, key=lambda i: sum(col[i][fit::2]))
        diffs += [x - y for x, y in zip(col[pick][score::2], col[ref][score::2], strict=True)]
    d, se = _mean_se(diffs)
    return {"pick": pick, "d": round(d, 4), "se": round(se, 4), "n": len(cells)}


def build_bank(
    maps: list[dict[str, Any]],
    levels: list[tuple[str, float, tuple[float, float]]],
    rows: list[dict[str, Any]],
    meta: Mapping[str, Any],
    wr: Mapping[str, float | None] | None = None,
) -> dict[str, Any]:
    """The bank JSON: per map and level, every path's score, and the pick-3 triple."""
    missing = [k for k in BANK_META_KEYS if k not in meta]
    if missing:
        raise ValueError(f"bank meta lacks {missing} (the page's header shows them)")
    maps = [m for m in maps if "paths" in m]
    mats: dict[tuple[int, str], tuple[dict[int, list[float]], dict[int, list[float]]]] = {}
    infl: dict[str, float] = {}
    for name, eps, cal in levels:
        seen = []
        for m in maps:
            a = stage_matrix(rows, m["seed"], eps, "A", cal)
            b = stage_matrix(rows, m["seed"], eps, "B", cal)
            mats[m["seed"], name] = (a, b)
            n = len(m["paths"])
            if len(a) == n and b and (x := leader_inflation(a, b, n)) is not None:
                seen.append(x)
        infl[name] = sum(seen) / len(seen) if seen else 0.0
    out_maps = []
    value_rows = []
    promoted: dict[str, int] = {}
    for m in maps:
        n = len(m["paths"])
        entry: dict[str, Any] = {
            k: m[k]
            for k in ("seed", "floor", "hp", "max_hp", "gold", "deck", "relics", "potions", "map")
        }
        entry["paths"] = [[list(c) for c in p] for p in m["paths"]]
        entry["feats"] = [[f[c] for c in FEAT_ORDER] for f in m["feats"]]
        entry["levels"] = {}
        for name, eps, cal in levels:
            a, b = mats[m["seed"], name]
            if len(a) != n or min(len(v) for v in a.values()) < 4 or not b:
                continue
            try:
                sc = level_scores(a, b, n, infl[name])
            except ValueError as ex:  # e.g. shortlist built from other stage-A rows
                print(f"skip map {m['seed']} {name}: {ex}", file=sys.stderr, flush=True)
                continue
            ref = None
            gcells = clean_cells(rows, m["seed"], eps, "G")
            if promo := promote_best(sc, gcells, cal):
                sc, ref = promo
                promoted[name] = promoted.get(name, 0) + 1
            cells = clean_cells(rows, m["seed"], eps, "A")
            hits = [0] * n
            for c in cells:
                for i, res in zip(c["idx"], c["res"], strict=True):
                    hits[i] += res.get("bail") is not None
            bail = [h / max(len(cells), 1) for h in hits]
            short = sorted(b)
            p3 = pick3([sc[i] for i in short], [m["feats"][i] for i in short], n_total=n)
            surv: list[float | None] = [None] * n
            up: list[float | None] = [None] * n
            bcells = clean_cells(rows, m["seed"], eps, "B")
            if bcells:
                for j, i in enumerate(bcells[0]["idx"]):
                    su, u = survival_upside([c["res"][j] for c in bcells], cal)
                    surv[i], up[i] = round(su, 4), (round(u, 4) if u is not None else None)
            flow = flow_entry(
                flow_cells(rows, m["seed"], eps), cal, max(f["elites"] for f in m["feats"]), ref
            )
            entry["levels"][name] = {
                "n_a": min(len(v) for v in a.values()),
                "n_b": min(len(v) for v in b.values()),
                "mean": [round(s["mean"], 4) for s in sc],
                "d_best": [round(s["d_best"], 4) for s in sc],
                "se_best": [round(s["se_best"], 4) for s in sc],
                "paired": [int(s["paired"]) for s in sc],
                "rank": [int(s["rank"]) for s in sc],
                "bail": [round(x, 3) for x in bail],
                "pick3": [short[j] for j in p3] if p3 else None,
                "surv": surv,
                "up": up,
            }
            nodes = node_map(m["map"])
            best_i = min(range(n), key=lambda i: sc[i]["rank"])
            # promote_best weighed the top path against the leader on stage G
            # (whichever won is the best plan): both are rivals for the
            # count's reference, when stage G played both.
            top = max(
                (i for i in range(n) if sc[i]["paired"]),
                key=lambda i: sc[i]["mean"],
                default=best_i,
            )
            played = set(gcells[0]["idx"]) if gcells else set()
            rivals = [ref["lead"]] if ref else [top] if top in played else []
            if cnt := count_entry(nodes, m["paths"], best_i, gcells, cal, rivals):
                entry["levels"][name]["count"] = cnt
            if flow:
                plan = [tuple(c) for c in m["paths"][flow["maxe"]]]
                flow["exits"] = [list(c) for c in flow_exits(nodes, plan)]
                flow["bail_at"] = flow_bail_rooms(plan, flow.pop("bail_floors"))
                entry["levels"][name]["flow"] = flow
            if name == "pro":
                value_rows.append(([s["mean"] for s in sc], m["feats"]))
        out_maps.append(entry)
    for name, k in promoted.items():
        print(f"{name}: best path promoted from the stage-A leader on {k} maps", file=sys.stderr)
    return {
        "version": 1,
        **meta,
        "generated": time.strftime("%Y-%m-%d", time.gmtime()),
        "feat_order": list(FEAT_ORDER),
        "levels": [
            {
                "id": nm,
                "eps": e,
                "cal": [round(c[0], 5), round(c[1], 5)],
                "inflation": round(infl[nm], 4),
                **({"wr": round(w, 4)} if (w := (wr or {}).get(nm)) is not None else {}),
            }
            for nm, e, c in levels
        ],
        "room_values": room_values(value_rows) if value_rows else {},
        "maps": out_maps,
    }


# ── flowchart drill ──────────────────────────────────────────────────────────
#
# A coach's method (Panacea, Discord 2026-11-09): find the max-elite path, then
# judge it safe (fine without ever bailing), bail-able (fine only with the
# bail to a rest site) or too risky (clearly worse either way). Stage F plays,
# on fresh re-deals, the level's best plan and its best max-elite path, each
# with and without the bail rule (`FLOW_ARMS`), so both of the max-elite
# path's gaps are CRN-paired against the best plan.

FLOW_TIE = 0.03  # the page's TIE: plans within 3 points count as as good
FLOW_VERDICTS = ("safe", "bailable", "risky")
FLOW_ARM_KEYS = ("best_on", "maxe_on", "maxe_off", "best_off")


def flow_choose(
    mean: Sequence[float], rank: Sequence[int], elites: Sequence[int]
) -> tuple[int, int]:
    """(best, maxe) at one level: the best plan (rank 1) and the highest-scoring
    path among those with the most elites."""
    best = list(rank).index(1)
    mx = max(elites)
    maxe = max((i for i, e in enumerate(elites) if e == mx), key=lambda i: (mean[i], -rank[i]))
    return best, maxe


def flow_plan(bank: Mapping[str, Any]) -> list[dict[str, Any]]:
    """The stage-F arms of every map and level of a built bank."""
    eps_of = {lv["id"]: lv["eps"] for lv in bank["levels"]}
    ej = bank["feat_order"].index("elites")
    out = []
    for m in bank["maps"]:
        for name, ls in m["levels"].items():
            best, maxe = flow_choose(ls["mean"], ls["rank"], [x[ej] for x in m["feats"]])
            out.append(
                {
                    "seed": m["seed"],
                    "eps": eps_of[name],
                    "idx": [best if k == "best" else maxe for k, _ in FLOW_ARMS],
                    "bails": [int(on) for _, on in FLOW_ARMS],
                }
            )
    return out


def _verdict(d_off: float, d_on: float, tie: float) -> str:
    if d_off >= -tie:
        return "safe"
    if d_on >= -tie:
        return "bailable"
    return "risky"


def flow_verdict(
    d_off: float, se_off: float, d_on: float, se_on: float, tie: float = FLOW_TIE
) -> tuple[str, list[str]]:
    """The call, and the other calls within 1 SE of it (close calls, not misses).

    `d_off` / `d_on`: the max-elite path's paired gap to the best plan (which
    plays with the bail rule) when it never bails / when it may bail."""
    v = _verdict(d_off, d_on, tie)
    near = {
        _verdict(d_off + a * se_off, d_on + b * se_on, tie) for a in (-1, 0, 1) for b in (-1, 0, 1)
    }
    return v, [x for x in FLOW_VERDICTS if x in near and x != v]


def survival_upside(
    res: Sequence[Mapping[str, Any]], cal: tuple[float, float]
) -> tuple[float, float | None]:
    """(safety, value) of one path's rollouts: the share that survive act 1,
    and the mean score of those that do. Their product is the path's score."""
    alive = [rollout_score(r, cal) for r in res if r.get("v") is not None]
    surv = len(alive) / len(res) if res else 0.0
    return surv, (sum(alive) / len(alive) if alive else None)


def flow_exits(nodes: Mapping[Coord, Mapping[str, Any]], plan: Sequence[Coord]) -> list[Coord]:
    """The rooms on `plan` where the bail rule could turn off: an elite comes
    before the plan's next rest site, and another exit leads to a rest site.
    (Every bail in the stage-F runs left from one of these rooms.)"""
    plan = [tuple(k) for k in plan]
    memo: dict[Coord, int] = {}
    out = []
    for k, nxt in itertools.pairwise(plan):
        if not must_bail(plan, k[1] + 1, 0, 1, nodes):
            continue
        alt = [c for c in kids(nodes[k]) if c in nodes and c != nxt]
        if any(dist_to_rest(nodes, c, memo) < FAR for c in alt):
            out.append(k)
    return out


def flow_bail_rooms(plan: Sequence[Coord], floors: Mapping[str, float]) -> list[list[float]]:
    """`[col, row, share]` per room the max-elite path's bails left from (a
    bail at floor f turns off from the plan's room on row f)."""
    pos = {k[1]: k for k in plan}
    return [[*pos[int(f)], sh] for f, sh in floors.items() if int(f) in pos]


def flow_cells(rows: Iterable[Mapping[str, Any]], seed: int, eps: float) -> list[Mapping[str, Any]]:
    """One map's stage-F rollouts at one level, in r order."""
    return sorted(
        (x for x in rows if x["seed"] == seed and x["stage"] == "F" and abs(x["eps"] - eps) < 1e-9),
        key=lambda x: x["r"],
    )


def flow_entry(
    cells: Sequence[Mapping[str, Any]],
    cal: tuple[float, float],
    elites: int,
    ref: Mapping[str, Any] | None = None,
) -> dict[str, Any] | None:
    """The flowchart drill at one map and level, from its stage-F cells; None
    with fewer than 8 clean rollouts.

    Stage F's best arm is the stage-A leader. With `ref` (`promote_best`), the
    best path is the promoted one: gaps are shifted by its stage-G lead over
    the leader (SEs combined), or, when it is the max-elite path itself,
    paired against the max-elite path with the bail."""
    good = [
        c
        for c in cells
        if len(c["res"]) == len(FLOW_ARMS) and not any(_failed(r) for r in c["res"])
    ]
    if len(good) < 8:
        return None
    best, maxe = good[0]["idx"][0], good[0]["idx"][1]
    good = [c for c in good if c["idx"][0] == best and c["idx"][1] == maxe]
    arm = {k: [c["res"][j] for c in good] for j, k in enumerate(FLOW_ARM_KEYS)}
    sc = {k: [rollout_score(r, cal) for r in v] for k, v in arm.items()}

    base, shift, se_x = "best_on", 0.0, 0.0
    if ref is not None and ref["lead"] == best:
        if ref["best"] == maxe:
            base = "maxe_on"
        else:
            shift, se_x = ref["g"], ref["se_g"]

    def gap(k: str) -> tuple[float, float]:
        d, se = _mean_se([x - y for x, y in zip(sc[k], sc[base], strict=True)])
        return d - shift, math.hypot(se, se_x)

    d_on, se_on = gap("maxe_on")
    d_off, se_off = gap("maxe_off")
    d_bo, se_bo = gap("best_off")
    v, near = flow_verdict(d_off, se_off, d_on, se_on)
    stats = {}
    for k, res in arm.items():
        su, up = survival_upside(res, cal)
        stats[k] = {
            "mean": round(_mean_se(sc[k])[0], 4),
            "surv": round(su, 4),
            "up": round(up, 4) if up is not None else None,
            "bail": round(sum(r.get("bail") is not None for r in res) / len(res), 3),
        }
    if ref is not None and ref["lead"] == best:
        # The best plan's row: its mean consistent with the gaps shown, its
        # safety and value from its own stage-G rollouts.
        best = ref["best"]
        stats["best_on"] = {
            "mean": round(stats["maxe_on"]["mean"] - d_on, 4),
            "surv": round(ref["surv"], 4),
            "up": round(ref["up"], 4) if ref["up"] is not None else None,
            "bail": round(ref["bail"], 3),
        }
    floors = [r["bail"] for r in arm["maxe_on"] if r.get("bail") is not None]
    return {
        "n": len(good),
        "bail_floors": {str(f): round(floors.count(f) / len(good), 3) for f in sorted(set(floors))},
        "best": best,
        "maxe": maxe,
        "elites": elites,
        "d_on": round(d_on, 4),
        "se_on": round(se_on, 4),
        "d_off": round(d_off, 4),
        "se_off": round(se_off, 4),
        "d_best_off": round(d_bo, 4),
        "se_best_off": round(se_bo, 4),
        "verdict": v,
        "near": near,
        "arms": stats,
    }


BANK_META_KEYS = ("game_version", "character", "ascension", "checkpoint")

FEAT_ORDER = (
    "elites",
    "rests",
    "shops",
    "unknowns",
    "monsters",
    "hard_hallway",
    "rest_before_elite",
    "elite_pairs_no_rest",
)


def _levels_arg(specs: Sequence[str]) -> list[tuple[str, float, tuple[float, float]]]:
    """`NAME=EPS:CALIBRATION_PROBE.jsonl` (full-run probe rows that record act2.v)."""
    out = []
    for spec in specs:
        name, rest = spec.split("=", 1)
        eps, cal = rest.split(":", 1)
        out.append((name, float(eps), calibration_from_probe(cal)))
    return out


def main(argv: Sequence[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="pathing_bank")
    sub = ap.add_subparsers(dest="cmd", required=True)
    a_maps = sub.add_parser("maps")
    a_maps.add_argument("--ckpt", required=True)
    a_maps.add_argument("--seed-start", type=int, default=161000000)
    a_maps.add_argument("--n-maps", type=int, default=40)
    a_maps.add_argument("--max-seeds", type=int, default=200)
    a_maps.add_argument("--procs", type=int, default=8)
    a_maps.add_argument("--out", required=True)
    a_roll = sub.add_parser("rollouts")
    a_roll.add_argument("--ckpt", required=True)
    a_roll.add_argument("--maps", required=True)
    a_roll.add_argument("--rollouts", type=int, default=12)
    a_roll.add_argument("--eps", default="0.1,0.07,0", help="comma list, one per level")
    a_roll.add_argument("--stage", choices=["A", "B", "F", "G"], default="A")
    a_roll.add_argument(
        "--shortlist",
        help="stage B: the shortlist file (`shortlist` output); stage F: the `flowplan` output; "
        "stage G: any {seed, eps, idx[, bails]} rows",
    )
    a_flow = sub.add_parser("flowplan", help="stage-F arms per map and level, from a built bank")
    a_flow.add_argument("--bank", required=True)
    a_flow.add_argument("--out", required=True)
    a_roll.add_argument("--procs", type=int, default=8)
    a_roll.add_argument("--out", required=True)
    a_short = sub.add_parser("shortlist")
    a_short.add_argument("--maps", required=True)
    a_short.add_argument("--rolls", required=True)
    a_short.add_argument(
        "--level", action="append", required=True, help="NAME=EPS:CALIBRATION_PROBE.jsonl"
    )
    a_short.add_argument("--out", required=True)
    a_build = sub.add_parser("build")
    a_build.add_argument("--maps", required=True)
    a_build.add_argument(
        "--rolls", required=True, help="stage A and B rollout rows (one or more files, comma list)"
    )
    a_build.add_argument(
        "--level", action="append", required=True, help="NAME=EPS:CALIBRATION_PROBE.jsonl"
    )
    a_build.add_argument(
        "--meta",
        default="{}",
        help="JSON object merged into the bank header; needs " + ", ".join(BANK_META_KEYS),
    )
    a_build.add_argument("--ckpt", help="the checkpoint file, to record its sha256 in the header")
    a_build.add_argument("--out", required=True)
    a = ap.parse_args(argv)

    if a.cmd == "maps":
        have = _read_jsonl(a.out) if os.path.exists(a.out) else []
        done = {m["seed"] for m in have}
        kept = sum("paths" in m for m in have)
        seeds = [s for s in range(a.seed_start, a.seed_start + a.max_seeds) if s not in done]
        with mp.get_context("spawn").Pool(a.procs) as pool, open(a.out, "a", encoding="utf-8") as f:
            for row in pool.imap(map_task, [(s, a.ckpt) for s in seeds]):
                if kept >= a.n_maps:
                    break
                f.write(json.dumps(row) + "\n")
                f.flush()
                kept += "paths" in row
        print(f"{kept} maps", flush=True)
        return 0
    if a.cmd == "flowplan":
        with open(a.bank, encoding="utf-8") as bf:
            bank = json.load(bf)
        with open(a.out, "w", encoding="utf-8") as f:
            for row in flow_plan(bank):
                f.write(json.dumps(row) + "\n")
        return 0
    if a.cmd == "rollouts":
        maps = [m for m in _read_jsonl(a.maps) if "paths" in m]
        epss = [float(x) for x in a.eps.split(",")]
        idx: dict[tuple[int, float], list[int]] = {}
        bails: dict[tuple[int, float], list[int]] = {}
        if a.stage in ("B", "F", "G"):
            if not a.shortlist:
                ap.error(f"stage {a.stage} needs --shortlist")
            plan = _read_jsonl(a.shortlist)
            idx = {(x["seed"], float(x["eps"])): x["idx"] for x in plan}
            bails = {(x["seed"], float(x["eps"])): x["bails"] for x in plan if "bails" in x}
        done = set()
        if os.path.exists(a.out):
            done = {(x["seed"], x["r"], x["eps"]) for x in _read_jsonl(a.out)}
        off = {"A": 0, "B": STAGE_B_OFFSET, "F": STAGE_F_OFFSET, "G": STAGE_G_OFFSET}[a.stage]
        jobs: list[tuple[Any, ...]] = []
        for r in range(a.rollouts):
            for m in maps:
                for e in epss:
                    key = (m["seed"], e)
                    ii = idx.get(key) if a.stage != "A" else list(range(len(m["paths"])))
                    if ii and (m["seed"], r + off, e) not in done:
                        job: tuple[Any, ...] = (
                            m["seed"],
                            r + off,
                            a.ckpt,
                            m["paths"],
                            ii,
                            e,
                            a.stage,
                        )
                        jobs.append((*job, bails[key]) if key in bails else job)
        _pool(roll_task, jobs, a.procs, a.out, 10)
        return 0
    maps = [m for m in _read_jsonl(a.maps) if "paths" in m]
    levels = _levels_arg(a.level)
    rows = [x for f in a.rolls.split(",") for x in _read_jsonl(f)]
    if a.cmd == "shortlist":
        with open(a.out, "w", encoding="utf-8") as f:
            for m in maps:
                for _name, eps, cal in levels:
                    am = stage_matrix(rows, m["seed"], eps, "A", cal)
                    if len(am) != len(m["paths"]) or min(len(v) for v in am.values()) < 4:
                        continue
                    keep = shortlist([am[i] for i in range(len(m["paths"]))], m["feats"])
                    f.write(json.dumps({"seed": m["seed"], "eps": eps, "idx": keep}) + "\n")
        return 0
    wr = {spec.split("=", 1)[0]: level_win_rate(spec.split(":", 1)[1]) for spec in a.level}
    meta = json.loads(a.meta)
    if a.ckpt:
        with open(a.ckpt, "rb") as cf:
            meta["checkpoint_sha256"] = hashlib.sha256(cf.read()).hexdigest()
    failed = sum(any(_failed(r) for r in x["res"]) for x in rows)
    if failed:
        print(f"dropped {failed} of {len(rows)} rollouts with a capped/errored path", flush=True)
    bank = build_bank(maps, levels, rows, meta, wr)
    with open(a.out, "w", encoding="utf-8") as f:
        json.dump(bank, f, separators=(",", ":"))
    print(f"{len(bank['maps'])} maps -> {a.out}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
