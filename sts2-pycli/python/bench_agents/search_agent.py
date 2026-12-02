"""Our search agent (PPO run policy + MCTS fights) through the Spire Bench SDK.

    uv run python python/bench_agents/search_agent.py --url http://127.0.0.1:8640 \\
        --token <token> --character Ironclad --ascension 10 --episodes 4

``--instinct`` plays Instinct (the e2e student, no search) instead
(``bench_agents.instinct_policy``); the search and PPO answer only where it
cannot, and each such decision counts as a fallback.

Each episode is ``headless_eval.play_one_headless_session`` against a
:class:`RefereeGame`: the same decision stack as the headless rung, fed only
the referee's observation (``bench_agents.referee_game``).
"""

from __future__ import annotations

import argparse
import gzip
import json
import logging
import os
import random
import re
import shutil
import sys
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from game_modes import apply_game_modes
from headless_eval import play_one_headless_session
from realgame_mcts import DEFAULT_SIMS_BOSS, DEFAULT_SIMS_REGULAR
from realgame_ppo import PpoPolicyCache
from spire_bench.client import SpireBench
from sts2_hint.recommender import RecommendConfig

from bench_agents.instinct_policy import InstinctPolicy
from bench_agents.keyed_game import KeyedLocalGame
from bench_agents.referee_game import RefereeGame


def _start_row_dump(root: str | None, i: int) -> Path | None:
    """Point the Rust row dump at a fresh file for episode ``i`` of this process."""
    if root is None:
        return None
    part = Path(root) / f"part.{os.getpid()}.{i}.jsonl"
    part.parent.mkdir(parents=True, exist_ok=True)
    part.write_text("", encoding="utf-8")
    os.environ["STS2_E2E_ROW_DUMP"] = str(part)
    return part


def _finish_row_dump(part: Path | None, root: str | None, row: dict[str, Any]) -> None:
    """Gzip the episode's rows under ``<root>/<arm>/<episode_id>.jsonl.gz``."""
    if part is None or root is None:
        return
    os.environ.pop("STS2_E2E_ROW_DUMP", None)
    # The referee chooses the episode id; keep it to one plain file name.
    name = (
        re.sub(r"[^A-Za-z0-9_.-]", "_", str(row["episode_id"] or f"seed-{row['seed']}")).lstrip(".")
        or "episode"
    )
    out = Path(root) / row["arm"] / f"{name}.jsonl.gz"
    out.parent.mkdir(parents=True, exist_ok=True)
    with part.open("rb") as src, gzip.open(out, "wb") as dst:
        shutil.copyfileobj(src, dst)
    part.unlink()


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--url", default="http://127.0.0.1:8640")
    ap.add_argument("--token", default="")
    ap.add_argument("--character", default="Ironclad")
    ap.add_argument("--ascension", type=int, default=0)
    ap.add_argument("--episodes", type=int, default=1)
    ap.add_argument(
        "--row-dump-dir",
        default=None,
        help="dump every policy row the net is fed (STS2_E2E_ROW_DUMP) to "
        "<dir>/<arm>/<episode_id>.jsonl.gz, one file per episode",
    )
    ap.add_argument("--sims-regular", type=int, default=DEFAULT_SIMS_REGULAR)
    ap.add_argument("--sims-boss", type=int, default=DEFAULT_SIMS_BOSS)
    ap.add_argument("--model", default=None)
    ap.add_argument("--max-run-seconds", type=float, default=3600.0)
    ap.add_argument("--out", type=Path, default=None, help="JSONL of outcomes and receipts")
    ap.add_argument(
        "--local",
        action="store_true",
        help="the control arm: the same agent on a plain headless host, which "
        "shows the full state (world RNG, enemy move state, draw order)",
    )
    ap.add_argument("--seed-base", type=int, default=0, help="--local seeds")
    ap.add_argument(
        "--paired-season-key",
        default=None,
        help="--local only: play the referee episodes' dice (a dev season's key, hex) "
        "on a keyed host with the full view, episode --seed-base + i of --paired-agent",
    )
    ap.add_argument("--paired-agent", default=None, help="the referee arm's agent id")
    ap.add_argument("--instinct", action="store_true", help="play Instinct, not the search")
    ap.add_argument(
        "--instinct-weights",
        type=Path,
        help="an Instinct net (.e2ew) other than the committed one, e.g. a later milestone",
    )
    args = ap.parse_args(argv)
    if args.paired_season_key and not (args.local and args.paired_agent):
        ap.error("--paired-season-key needs --local and --paired-agent")
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s: %(message)s")
    # The referee keeps its dice: the mirror cannot carry the world's RNG, so a
    # random roll it predicts differently is expected, not a bug. OBSERVE
    # re-seeds the fight from the observation instead of aborting the run.
    os.environ.setdefault("STS2_MIRROR_OBSERVE", "1")
    # Every arm plays the game's decisions: a keyed host has the game modes on
    # regardless, an unkeyed --local one gets them here, and the mirror reads
    # the turn-start one (GH #1998).
    apply_game_modes()

    mcts_cfg = RecommendConfig(
        character=args.character, hidden_info="beliefdraw", c_puct=2.5, draw_widening_c=2.0
    )
    ppo = PpoPolicyCache(args.model)
    bench = None if args.local else SpireBench(args.url, args.token)
    version = os.environ.get("STS2_GAME_VERSION", "v0.111.0")
    instinct = (
        InstinctPolicy(args.character, args.ascension, version, weights=args.instinct_weights)
        if args.instinct
        else None
    )
    for i in range(args.episodes):
        seed = args.seed_base + i
        if bench is not None:
            game: Any = RefereeGame(bench)
        elif args.paired_season_key:
            game = KeyedLocalGame(
                bytes.fromhex(args.paired_season_key), args.paired_agent, args.seed_base + i
            )
        else:
            game = None
        if instinct is not None:
            instinct.new_run()
        part = _start_row_dump(args.row_dump_dir, i)
        outcome = play_one_headless_session(
            random.Random(seed),
            run_index=i,
            character=args.character,
            seed=seed,
            mcts_cfg=mcts_cfg,
            ppo_policies=ppo,
            sims_regular=args.sims_regular,
            sims_boss=args.sims_boss,
            max_run_seconds=args.max_run_seconds,
            ascension=args.ascension,
            game=game,
            instinct=instinct,
        )
        row = {
            "arm": "referee" if bench is not None else "local",
            "agent": "instinct" if instinct is not None else "search",
            "episode_id": None if game is None else game.episode_id,
            "seed": seed if game is None else None,
            "status": getattr(game, "status", None),
            "result": outcome.result,
            "act": outcome.act,
            "floor": outcome.floor,
            "decisions": outcome.decisions,
            "fallbacks": outcome.fallback_count,
            "error": outcome.error,
            "receipt": getattr(game, "fingerprint", None),
            "mirror": {
                k: (outcome.mirror_stats or {}).get(k) for k in ("reconciles", "desyncs", "tainted")
            },
            "seconds": round(outcome.duration_s, 1),
            "instinct_misses": dict(instinct.unavailable) if instinct is not None else None,
        }
        _finish_row_dump(part, args.row_dump_dir, row)
        print(json.dumps(row), flush=True)
        if args.out:
            with open(args.out, "a", encoding="utf-8") as fh:
                fh.write(json.dumps(row) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
