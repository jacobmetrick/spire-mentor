"""Record a headless host run's whole conversation, and play it back without
the game.

A run on the real DLL is a sequence of commands sent to the host and the
replies it gave. :class:`RecordingHost` is a :class:`sts2_client.Game` that
writes each pair to a gzipped JSON-lines file as it goes. :class:`ReplayHost`
is a ``Game``-shaped stand-in that answers from such a file: every command
the player sends must be the one recorded at that step, and gets the recorded
reply. A player that changed since the recording (a fix to the advisor's
rebuild, say) plays the same game for as long as it sends the same commands;
the first command it sends differently raises :class:`ReplayDiverged`.

So a corpus recorded once on the DLL is re-run in seconds for every later
change to what reads the host's messages (the bench, the mirror, the
advisor's rebuild, the encoder), and on a machine with no game at all.

File layout: the first line is ``{"meta": {...}}`` (game version, the
sha256 of ``sts2.dll``, the host build's commit, and what the recorder was
told: seed, character, ascension, policy). Then one ``{"c": cmd, "r":
reply}`` line per command, and a last ``{"end": {"world_errors": ...}}``.
A run is written to ``<path>.part`` and renamed into place once it ends, so
a file without the suffix is always a whole run.
"""

from __future__ import annotations

import gzip
import hashlib
import json
import os
import subprocess
from pathlib import Path
from typing import Any

import sts2_client
from sts2_client import Game

FORMAT = 1


def _canon(cmd: Any) -> str:
    return json.dumps(cmd, sort_keys=True, separators=(",", ":"))


def _dll_sha256() -> str | None:
    p = Path(sts2_client.lib_dir()) / "sts2.dll"
    try:
        return hashlib.sha256(p.read_bytes()).hexdigest()
    except OSError:
        return None


def _commit() -> str | None:
    try:
        return subprocess.run(
            ["git", "rev-parse", "HEAD"],
            capture_output=True,
            text=True,
            check=True,
            cwd=Path(__file__).parent,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return None


class RecordingHost(Game):
    """A host process whose every command and reply goes to ``path``."""

    def __init__(self, path: str | os.PathLike[str], meta: dict[str, Any], **kw: Any) -> None:
        super().__init__(**kw)
        self.path = Path(path)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self._part = self.path.with_name(self.path.name + ".part")
        self._fh = gzip.open(self._part, "wt", encoding="utf-8")
        head = {
            "format": FORMAT,
            "game_version": sts2_client.GAME_VERSION,
            "dll_sha256": _dll_sha256(),
            "commit": _commit(),
        }
        self._write({"meta": head | meta})

    def _write(self, obj: dict[str, Any]) -> None:
        if self._fh is not None:
            self._fh.write(json.dumps(obj, separators=(",", ":")) + "\n")

    def send(self, cmd: dict[str, Any]) -> dict[str, Any]:
        reply = super().send(cmd)
        self._write({"c": cmd, "r": reply})
        return reply

    def world_errors(self, **kw: Any) -> dict[str, Any]:
        out = super().world_errors(**kw)
        self.finish(out)
        return out

    def finish(self, world_errors: dict[str, Any] | None = None) -> None:
        """End the file and move it into place (idempotent)."""
        if self._fh is None:
            return
        self._write({"end": {"world_errors": world_errors}})
        self._fh.close()
        self._fh = None
        self._part.replace(self.path)


class ReplayDiverged(RuntimeError):
    """The player sent a command other than the recorded one."""

    def __init__(self, step: int, recorded: Any, sent: Any) -> None:
        super().__init__(
            f"step {step}: sent {_canon(sent)[:300]}, recorded {_canon(recorded)[:300]}"
        )
        self.step = step
        self.recorded = recorded
        self.sent = sent


class _NoProc:
    def kill(self) -> None:
        pass

    def wait(self, timeout: float | None = None) -> int:
        return 0

    def poll(self) -> int:
        return 0


def read(
    path: str | os.PathLike[str],
) -> tuple[dict[str, Any], list[dict[str, Any]], dict[str, Any] | None]:
    """A recording's (meta, command/reply pairs, end record or None)."""
    meta: dict[str, Any] = {}
    pairs: list[dict[str, Any]] = []
    end = None
    with gzip.open(path, "rt", encoding="utf-8") as fh:
        for line in fh:
            rec = json.loads(line)
            if "meta" in rec:
                meta = rec["meta"]
            elif "end" in rec:
                end = rec["end"]
            else:
                pairs.append(rec)
    return meta, pairs, end


class ReplayHost:
    """Answers a player from a recording, with no host process."""

    def __init__(self, path: str | os.PathLike[str]) -> None:
        self.meta, self._pairs, end = read(path)
        self._world_errors = (end or {}).get("world_errors") or {"count": 0, "sample": []}
        self.proc = _NoProc()
        self.step = 0
        #: The divergence that ended the replay (the session driver catches
        #: every exception, so it is kept here too).
        self.diverged: ReplayDiverged | None = None

    @property
    def exhausted(self) -> bool:
        return self.step >= len(self._pairs)

    def send(self, cmd: dict[str, Any]) -> dict[str, Any]:
        rec = self._pairs[self.step] if self.step < len(self._pairs) else {"c": None}
        if _canon(rec["c"]) != _canon(cmd):
            self.diverged = ReplayDiverged(self.step, rec["c"], cmd)
            raise self.diverged
        self.step += 1
        return rec["r"]

    def __getattr__(self, name: str) -> Any:
        # The high-level commands (start, act, get_map, ...) only build a
        # command and send it: borrow them from Game.
        fn = getattr(Game, name, None)
        if fn is None or not callable(fn):
            raise AttributeError(name)
        return fn.__get__(self, type(self))

    def world_errors(self, **_: Any) -> dict[str, Any]:
        return self._world_errors

    def close(self) -> None:
        pass
