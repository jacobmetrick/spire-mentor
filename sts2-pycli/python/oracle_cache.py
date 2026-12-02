"""Record/replay cache for C# oracle sessions (GH #1466).

The headless oracle is a pure function of (game DLLs, runner source, the
environment it reads, the request stream): the same commands in the same
order get the same replies. So :class:`sts2_client.Game` can answer a
command from a cache instead of from the process, as long as everything the
session sent before it matches a recorded session too.

**Key.** One entry per request PREFIX: ``sha256(previous key + canonical
command)``, chained from a root that hashes the oracle namespace (see
:func:`namespace`: game version, ``lib/<ver>/*.dll``, ``src/**/*.cs`` and
``*.csproj``) and the values of every environment variable the runner source
reads (``GetEnvironmentVariable("…")`` literals). The value is that step's
reply. A session replays for as long as each prefix hits; the first miss
starts the real process, re-sends the prefix to bring it to the same state
(checking each reply against the one served from the cache), and runs on
for real from there. A session that never misses never starts C# at all.

**What is not cached.** A command naming a file (``path``: ``load_save``,
``write_continue_save``) ends caching for the session, since its reply or its
side effect lives outside the request. A session whose process raised (EOF,
a reply timeout, bad JSON) or whose stderr counted a world error is not
written at all, so nothing a crash or a timing-dependent fault produced is
ever served. A session built with ``watch_stderr`` or ``forward_stderr`` runs
uncached: it is there to be watched. An ``error`` REPLY from a live process
(an illegal action, a bad argument) is an ordinary, deterministic reply and
is cached like any other.

**Switch.** ``STS2_ORACLE_CACHE``: unset or ``0`` is off (the default outside
pytest), ``1`` records misses and replays hits (``tests/conftest.py`` sets it
unless already set), ``refresh`` runs every session for real and rewrites the
entries it produces (the idle ``gate-full`` job, so staleness the key misses,
such as a .NET runtime change, is still caught). ``STS2_HEADLESS_BIN`` (a
diagnostic build) turns it off. ``STS2_ORACLE_CACHE_DIR`` moves the store
(default: the user cache dir, ``…/sts2/oracle-cache``), one SQLite file per
namespace.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
import sys
import threading
import time
import zlib
from pathlib import Path
from typing import Any

CACHE_ENV = "STS2_ORACLE_CACHE"
CACHE_DIR_ENV = "STS2_ORACLE_CACHE_DIR"

#: Bump when the stored-entry format changes; it is part of every key.
FORMAT = 1

#: Namespace files untouched this long are deleted when a store is opened.
_PRUNE_AFTER_S = 30 * 86400


def mode() -> str:
    """``off``, ``on`` or ``refresh``, from :data:`CACHE_ENV`."""
    raw = os.environ.get(CACHE_ENV, "").strip().lower()
    if raw in ("", "0", "off", "false", "no"):
        return "off"
    if raw == "refresh":
        return "refresh"
    return "on"


def cache_dir() -> Path:
    """Where the per-namespace stores live."""
    explicit = os.environ.get(CACHE_DIR_ENV)
    if explicit:
        return Path(explicit)
    if sys.platform == "win32":
        base = Path(os.environ.get("LOCALAPPDATA") or Path.home() / "AppData" / "Local")
    elif sys.platform == "darwin":
        base = Path.home() / "Library" / "Caches"
    else:
        base = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    return base / "sts2" / "oracle-cache"


# ── Namespace ────────────────────────────────────────────────────────────────


def _hash_file_into(h: Any, path: str) -> bool:
    """Stream ``path`` into ``h``; return True iff the file was read."""
    try:
        with open(path, "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                h.update(chunk)
        return True
    except OSError:
        return False


def _namespace_files(base: str, libdir: str) -> list[str]:
    files: list[str] = []
    if os.path.isdir(libdir):
        files += [os.path.join(libdir, n) for n in os.listdir(libdir) if n.endswith(".dll")]
    for dirpath, dirnames, filenames in os.walk(os.path.join(base, "src")):
        dirnames[:] = [d for d in dirnames if d not in ("bin", "obj")]
        # ``.csproj`` carries runtime config that changes the oracle's behavior
        # (the `RollForward` policy decides whether Harmony can patch at all).
        files += [os.path.join(dirpath, fn) for fn in filenames if fn.endswith((".cs", ".csproj"))]
    return files


def namespace(base: str, version: str, libdir: str) -> str:
    """``<version>-<16 hex>``: the oracle's content hash, path-independent.

    The single definition behind ``parity_audit.cs_version_namespace``: the
    game version, ``libdir``'s DLLs and ``<base>/src/**/*.{cs,csproj}``
    (minus ``bin/`` and ``obj/``), each under its path relative to ``base``.
    Empty when no file could be read.
    """
    files = _namespace_files(base, libdir)
    h = hashlib.sha256()
    h.update(f"game_version={version}".encode())
    h.update(b"\0")
    hashed = 0
    # Sort by path relative to base so the order is identical across checkouts.
    for p in sorted(files, key=lambda q: os.path.relpath(q, base)):
        h.update(os.path.relpath(p, base).encode())
        h.update(b"\0")
        if _hash_file_into(h, p):
            hashed += 1
        h.update(b"\0")
    return f"{version}-{h.hexdigest()[:16]}" if hashed else ""


_ENV_RE = re.compile(r'GetEnvironmentVariable\(\s*"([A-Za-z0-9_]+)"\s*\)')
_memo_lock = threading.Lock()
_memo: dict[tuple[Any, ...], tuple[str, tuple[str, ...]]] = {}


def _stat_sig(files: list[str]) -> tuple[Any, ...]:
    sig = []
    for p in sorted(files):
        try:
            st = Path(p).stat()
            sig.append((p, st.st_size, st.st_mtime_ns))
        except OSError:
            sig.append((p, None, None))
    return tuple(sig)


def oracle_identity(base: str, version: str, libdir: str) -> tuple[str, tuple[str, ...]]:
    """(namespace, the env var names the runner source reads), memoized on file stats."""
    files = _namespace_files(base, libdir)
    key = (base, version, libdir, _stat_sig(files))
    with _memo_lock:
        hit = _memo.get(key)
    if hit is not None:
        return hit
    ns = namespace(base, version, libdir)
    names: set[str] = set()
    for p in files:
        if p.endswith(".cs"):
            try:
                names.update(_ENV_RE.findall(Path(p).read_text(encoding="utf-8", errors="replace")))
            except OSError:
                pass
    out = (ns, tuple(sorted(names)))
    with _memo_lock:
        _memo[key] = out
    return out


# ── Store ────────────────────────────────────────────────────────────────────


def canon(obj: Any) -> str:
    """The canonical text of a command (key material)."""
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def encode_reply(reply: Any) -> bytes:
    """A reply as stored: its JSON text in the order the oracle sent it."""
    return json.dumps(reply, separators=(",", ":"), ensure_ascii=False).encode()


class Store:
    """One namespace's entries: an SQLite file shared by every process."""

    def __init__(self, path: Path) -> None:
        self.path = path
        self._lock = threading.Lock()
        self._conn: sqlite3.Connection | None = None
        self._pid = -1

    def _db(self) -> sqlite3.Connection:
        # Reopen after a fork: an SQLite connection must not cross processes,
        # not even to be closed, so the inherited one is left alone.
        if self._conn is None or self._pid != os.getpid():
            if self._conn is not None:
                _inherited.append(self._conn)
            self.path.parent.mkdir(parents=True, exist_ok=True)
            conn = sqlite3.connect(self.path, timeout=60, check_same_thread=False)
            conn.execute("PRAGMA journal_mode=WAL")
            conn.execute("PRAGMA synchronous=NORMAL")
            conn.execute("CREATE TABLE IF NOT EXISTS replies (k BLOB PRIMARY KEY, v BLOB NOT NULL)")
            self._conn, self._pid = conn, os.getpid()
        return self._conn

    def get(self, key: bytes) -> bytes | None:
        """The stored reply text for ``key``, or None (also for an unreadable entry)."""
        try:
            with self._lock:
                row = self._db().execute("SELECT v FROM replies WHERE k = ?", (key,)).fetchone()
            if row is None:
                return None
            return zlib.decompress(row[0])
        except (sqlite3.Error, zlib.error, OSError):
            return None

    def put_many(self, rows: list[tuple[bytes, bytes]]) -> None:
        """Write (key, :func:`pack`-ed reply) rows in one transaction."""
        if not rows:
            return
        try:
            with self._lock:
                db = self._db()
                with db:
                    db.executemany("INSERT OR REPLACE INTO replies (k, v) VALUES (?, ?)", rows)
        except (sqlite3.Error, OSError) as exc:
            print(f"[oracle-cache] could not write {self.path}: {exc}", file=sys.stderr)

    def close(self) -> None:
        with self._lock:
            if self._conn is not None and self._pid == os.getpid():
                self._conn.close()
            self._conn = None

    def delete(self, keys: list[bytes]) -> None:
        try:
            with self._lock:
                db = self._db()
                with db:
                    db.executemany("DELETE FROM replies WHERE k = ?", [(k,) for k in keys])
        except (sqlite3.Error, OSError):
            pass


def pack(raw: bytes) -> bytes:
    """A reply text as stored."""
    return zlib.compress(raw, 6)


#: Connections a forked child inherited; never touched again.
_inherited: list[sqlite3.Connection] = []
_stores: dict[Path, Store] = {}
_stores_lock = threading.Lock()


def _prune(directory: Path, keep: Path) -> None:
    cutoff = time.time() - _PRUNE_AFTER_S
    try:
        for p in directory.glob("*.sqlite*"):
            if p.name.startswith(keep.name):
                continue
            try:
                if p.stat().st_mtime < cutoff:
                    p.unlink()
            except OSError:
                pass
    except OSError:
        pass


def close_stores() -> None:
    """Close every open store (a test that moves or corrupts the files)."""
    with _stores_lock:
        for st in _stores.values():
            st.close()
        _stores.clear()


def store_for(ns: str) -> Store:
    path = cache_dir() / f"{ns}.sqlite"
    with _stores_lock:
        st = _stores.get(path)
        if st is None:
            _prune(path.parent, path)
            try:
                # Reads leave the mtime alone; this keeps a store that is only
                # read from looking unused to `_prune`.
                os.utime(path)
            except OSError:
                pass
            st = _stores[path] = Store(path)
        return st


# ── Session ──────────────────────────────────────────────────────────────────


class OracleCacheStale(RuntimeError):
    """A cached reply differs from what the real process answers to the same prefix.

    The cache served a stale or nondeterministic reply; the entries from that
    step on are dropped, so a rerun records them fresh.
    """


class Session:
    """The cache side of one :class:`sts2_client.Game`.

    ``replay`` is False in refresh mode: every command goes to the process,
    and every reply is written.
    """

    def __init__(self, store: Store, root: bytes, *, replay: bool) -> None:
        self.store = store
        self.replay = replay
        self._key = root
        #: Commands answered from the cache so far: (command, key, sha256 of the
        #: reply text served).
        self.served: list[tuple[dict[str, Any], bytes, bytes]] = []
        self._pending: list[tuple[bytes, bytes]] = []
        #: False once a step could not be keyed or recorded; later steps are neither.
        self.live = True
        self.poisoned = False

    def advance(self, cmd: dict[str, Any]) -> bytes | None:
        """Move the chain past ``cmd``; its key, or None once the session left the cache."""
        if not self.live:
            return None
        if "path" in cmd:
            self.live = False
            return None
        self._key = hashlib.sha256(self._key + canon(cmd).encode()).digest()
        return self._key

    def lookup(self, key: bytes, cmd: dict[str, Any]) -> Any | None:
        """The cached reply to ``cmd`` (a fresh object), or None on a miss."""
        raw = self.store.get(key)
        if raw is None:
            return None
        try:
            reply = json.loads(raw)
        except ValueError:
            return None
        self.served.append((cmd, key, hashlib.sha256(raw).digest()))
        return reply

    def record(self, key: bytes | None, reply: Any) -> None:
        if key is None or not self.live or self.poisoned:
            return
        if not isinstance(reply, dict):
            self.live = False
            return
        self._pending.append((key, pack(encode_reply(reply))))

    def poison(self) -> None:
        """Write nothing for this session (its process failed)."""
        self.poisoned = True
        self.live = False
        self._pending.clear()

    def drop_from(self, i: int) -> None:
        """Delete the served entries from index ``i`` on (a stale reply was found there)."""
        self.store.delete([k for _, k, _ in self.served[i:]])

    def commit(self) -> None:
        if not self.poisoned:
            self.store.put_many(self._pending)
        self._pending = []


def open_session(base: str, version: str, libdir: str, env: dict[str, str]) -> Session | None:
    """A cache session for a new Game, or None when the cache is off."""
    m = mode()
    if m == "off" or env.get("STS2_HEADLESS_BIN"):
        return None
    ns, names = oracle_identity(base, version, libdir)
    if not ns:
        return None
    root = hashlib.sha256(
        canon({"format": FORMAT, "ns": ns, "env": {n: env.get(n) for n in names}}).encode()
    ).digest()
    return Session(store_for(ns), root, replay=(m == "on"))
