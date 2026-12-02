"""Play recorded real-DLL runs again with no game (see :mod:`host_record`).

Instinct plays each recording through the same pipeline as when it was
recorded, with :class:`host_record.ReplayHost` answering in place of the
host. A run replays whole when the player sends the recorded command at every
step; the first command it sends differently ends that run's replay, and the
step and the two commands are reported.

Usage::

    STS2_GAME_VERSION=v0.111.0 PYTHONPATH=python .venv/bin/python \\
        python/replay_corpus.py <corpus dir> [--out report.jsonl] [--limit N]
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import random
import time
from typing import Any

from game_modes import apply_game_modes

os.environ.setdefault("STS2_MIRROR_OBSERVE", "1")
# The recording's game modes: the mirror reads the turn-start one at
# construction, and a replay missing it stopped at the first Entropy pick
# yet read as clean (GH #1998).
apply_game_modes()


def replay_one(path: str, instinct: Any, ppo: Any) -> dict[str, Any]:
    from headless_eval import play_one_headless_session
    from host_record import ReplayDiverged, ReplayHost
    from sts2_hint.recommender import RecommendConfig

    game = ReplayHost(path)
    m = game.meta
    cfg = RecommendConfig(
        character=m["character"], hidden_info="beliefdraw", c_puct=2.5, draw_widening_c=2.0
    )
    instinct.new_run()
    t0 = time.monotonic()
    diverged: dict[str, Any] | None = None
    try:
        o = play_one_headless_session(
            random.Random(m["seed"]),
            run_index=0,
            character=m["character"],
            seed=m["seed"],
            mcts_cfg=cfg,
            ppo_policies=ppo,
            ascension=m["ascension"],
            game=game,
            instinct=instinct,
        )
        result, error = o.result, o.error
    except ReplayDiverged:
        result, error = "diverged", None
    if game.diverged is not None:
        d = game.diverged
        diverged = {"step": d.step, "recorded": d.recorded, "sent": d.sent}
    return {
        "seed": m["seed"],
        "result": result,
        "whole": game.exhausted and diverged is None,
        "error": error,
        "steps": game.step,
        "diverged": diverged,
        "secs": round(time.monotonic() - t0, 1),
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("corpus")
    ap.add_argument("--out")
    ap.add_argument("--limit", type=int)
    args = ap.parse_args()
    from bench_agents.instinct_policy import InstinctPolicy
    from realgame_ppo import PpoPolicyCache

    files = sorted(glob.glob(os.path.join(args.corpus, "*.jsonl.gz")))[: args.limit]
    ppo = PpoPolicyCache(None)
    instinct = None
    fh = open(args.out, "w", encoding="utf-8") if args.out else None
    for f in files:
        meta = json.loads(__import__("gzip").open(f, "rt", encoding="utf-8").readline())["meta"]
        if instinct is None:
            instinct = InstinctPolicy(meta["character"], meta["ascension"], meta["game_version"])
        rec = replay_one(f, instinct, ppo)
        print(json.dumps(rec), flush=True)
        if fh:
            fh.write(json.dumps(rec) + "\n")
    if fh:
        fh.close()


if __name__ == "__main__":
    main()
