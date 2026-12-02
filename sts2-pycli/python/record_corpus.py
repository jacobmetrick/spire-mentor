"""Record a corpus of real-DLL runs for offline replay (see :mod:`host_record`).

Instinct plays each game seed on the headless host, as the seed-match
comparison's real side does (``docs/experiments/2026-11-21-spire-bench-paired/
seed_match/real_trace.py``), and every host command and reply goes to
``<out>/<seed>.jsonl.gz``. The runs are split over ``--workers`` processes,
each its own host; a seed whose file exists is skipped, so a stopped
recording resumes where it stopped. Each worker appends one outcome line per
run to ``<out>/outcomes.<worker>.jsonl`` and logs to ``<out>/logs/``.

Usage::

    STS2_GAME_VERSION=v0.111.0 PYTHONPATH=python .venv/bin/python \\
        python/record_corpus.py --out <dir> --start 180000000 --n 1000 --workers 16
"""

from __future__ import annotations

import argparse
import json
import logging
import os
import random
import subprocess
import sys
import time
from pathlib import Path

from game_modes import apply_game_modes

os.environ.setdefault("STS2_MIRROR_OBSERVE", "1")
# The host plays every decision as the game does; the replay applies the same.
apply_game_modes()


def _run_worker(args: argparse.Namespace) -> None:
    from bench_agents.instinct_policy import InstinctPolicy
    from headless_eval import play_one_headless_session
    from host_record import RecordingHost
    from realgame_ppo import PpoPolicyCache
    from sts2_hint.recommender import RecommendConfig

    out = Path(args.out)
    seeds = [
        s
        for s in range(args.start, args.start + args.n)
        if (s - args.start) % args.workers == args.worker
    ]
    instinct = InstinctPolicy(
        args.character, args.ascension, os.environ.get("STS2_GAME_VERSION", "v0.111.0")
    )
    cfg = RecommendConfig(
        character=args.character, hidden_info="beliefdraw", c_puct=2.5, draw_widening_c=2.0
    )
    ppo = PpoPolicyCache(None)
    meta_base = {"character": args.character, "ascension": args.ascension, "policy": "instinct"}
    with open(out / f"outcomes.{args.worker}.jsonl", "a", encoding="utf-8") as fh:
        for seed in seeds:
            path = out / f"{seed}.jsonl.gz"
            if path.exists():
                continue
            t0 = time.monotonic()
            instinct.new_run()
            game = RecordingHost(path, meta_base | {"seed": seed})
            o = play_one_headless_session(
                random.Random(seed),
                run_index=0,
                character=args.character,
                seed=seed,
                mcts_cfg=cfg,
                ppo_policies=ppo,
                ascension=args.ascension,
                game=game,
                instinct=instinct,
            )
            game.finish()
            fh.write(
                json.dumps(
                    {
                        "seed": seed,
                        "result": o.result,
                        "act": o.act,
                        "floor": o.floor,
                        "error": o.error,
                        "steps": game.step,
                        "secs": round(time.monotonic() - t0, 1),
                    }
                )
                + "\n"
            )
            fh.flush()


def _launch(args: argparse.Namespace) -> None:
    out = Path(args.out)
    (out / "logs").mkdir(parents=True, exist_ok=True)
    (out / "DONE").unlink(missing_ok=True)  # a resumed recording is not done yet
    procs = []
    for w in range(args.workers):
        cmd = [sys.executable, __file__, *sys.argv[1:], "--worker", str(w)]
        log = open(out / "logs" / f"worker{w}.log", "a", encoding="utf-8")
        nice = ["nice", "-n", str(args.nice)] if args.nice else []
        procs.append(subprocess.Popen(nice + cmd, stdout=log, stderr=subprocess.STDOUT))
    codes = [p.wait() for p in procs]
    (out / "DONE").write_text(json.dumps({"exit_codes": codes}) + "\n", encoding="utf-8")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--out", required=True)
    ap.add_argument("--start", type=int, required=True)
    ap.add_argument("--n", type=int, required=True)
    ap.add_argument("--workers", type=int, default=1)
    ap.add_argument("--character", default="Ironclad")
    ap.add_argument("--ascension", type=int, default=10)
    ap.add_argument("--nice", type=int, default=19)
    ap.add_argument("--worker", type=int, default=None, help=argparse.SUPPRESS)
    args = ap.parse_args()
    if args.worker is None:
        _launch(args)
    else:
        logging.basicConfig(level=logging.WARNING, format="%(asctime)s %(name)s %(message)s")
        _run_worker(args)


if __name__ == "__main__":
    main()
