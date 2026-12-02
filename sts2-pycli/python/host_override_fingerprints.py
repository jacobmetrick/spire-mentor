"""Reviewed fingerprints of every game method the headless host overrides (GH #1299).

The host skips some game methods and runs something else instead: a Harmony
prefix that returns ``bool`` (a copy of the rules, or a no-op on the claim that
the method is presentation-only). Such an override keeps the rules of the build
it was written against. ``data/host_overrides.json`` records, per game version,
a hash of each overridden original as it was when someone last checked the
override still holds. ``tests/test_host_override_fingerprints.py`` fails when a
hash moves, or when a method joins or leaves the set.

When that test fails, for each listed method:

1. Read the new original in ``sts2-wiki/decompiled/<version>/`` and the host's
   override (grep ``RunSimulator.cs`` for the prefix the test names).
2. If the override no longer matches the game, fix or delete it. A copy of the
   rules should usually go: run the original if it now runs headless (GH #1285).
3. Then refresh the table::

       uv run python python/host_override_fingerprints.py --write --version v0.111.0

Overrides are hashed from the IL the host loads (``override_fingerprints`` host
command). The vendored ``lib/<version>/sts2.dll`` is the game's own, unmodified
DLL, so the Harmony overrides are the whole set. (The retired IL patcher stubbed
``CombatManager.WaitUntilQueueIsEmptyOrWaitingOnNonPlayerDrivenAction``; only
the unmaintained v0.107.1 copy still carries that stub.)
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

PYCLI = Path(__file__).resolve().parent.parent
TABLE = PYCLI / "data" / "host_overrides.json"


def load_table() -> dict[str, Any]:
    return json.loads(TABLE.read_text(encoding="utf-8"))


def harmony_fingerprints(game: Any) -> dict[str, dict[str, Any]]:
    """``{method: {hash, prefixes}}`` from a live host; patches install at run start."""
    game.start(character="Ironclad", seed="FINGERPRINT")
    reply = game.send({"cmd": "override_fingerprints"})
    if reply.get("type") != "override_fingerprints":
        raise RuntimeError(f"override_fingerprints failed: {reply}")
    return {r["method"]: {"hash": r["hash"], "prefixes": r["prefixes"]} for r in reply["overrides"]}


def diff(reviewed: dict[str, Any], current: dict[str, Any]) -> list[str]:
    """One line per method whose fingerprint differs from the reviewed one."""
    out = []
    for key in sorted(reviewed.keys() | current.keys()):
        old, new = reviewed.get(key), current.get(key)
        if old == new:
            continue
        if old is None:
            out.append(f"  NEW      {key}  {new}")
        elif new is None:
            out.append(f"  GONE     {key}")
        else:
            out.append(f"  CHANGED  {key}  {old} -> {new}")
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--version", action="append", help="game version(s); default: all")
    parser.add_argument("--write", action="store_true", help="record the current fingerprints")
    args = parser.parse_args(argv)

    sys.path.insert(0, str(PYCLI / "python"))
    import sts2_client

    versions = args.version or list(sts2_client.SUPPORTED_GAME_VERSIONS)
    table = load_table() if TABLE.exists() else {}
    status = 0
    for version in versions:
        sts2_client.set_game_version(version)
        game = sts2_client.Game()
        try:
            harmony = {k: v["hash"] for k, v in harmony_fingerprints(game).items()}
        finally:
            game.close()
        reviewed = table.get(version, {})
        lines = diff(reviewed.get("harmony", {}), harmony)
        print(f"{version}: {len(harmony)} Harmony overrides")
        print("\n".join(lines) if lines else "  matches the reviewed table")
        if lines:
            status = 1
        table[version] = {"harmony": harmony}
    if args.write:
        # newline="\n": the table is LF in git; Windows would otherwise write CRLF.
        TABLE.write_text(
            json.dumps(table, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n"
        )
        print(f"wrote {TABLE.relative_to(PYCLI)}")
        return 0
    return status


if __name__ == "__main__":
    raise SystemExit(main())
