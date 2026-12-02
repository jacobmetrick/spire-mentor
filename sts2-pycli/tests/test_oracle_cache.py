"""The record/replay cache behind ``sts2_client.Game`` (GH #1466).

Driven against a stand-in headless process (a Python script speaking the same
JSON-lines protocol), so every case runs without the game and can see whether
a process was started at all and what it was sent.
"""

from __future__ import annotations

import json
import sqlite3
import sys
from pathlib import Path

import oracle_cache
import pytest
import sts2_client
from sts2_client import Game

# Answers every command with what it got and how many it has seen. FAKE_SALT
# stands in for an oracle change the key does not see; "crash" exits, "bad"
# gets an error reply, "throw" prints a world error to stderr, "hang" never
# answers.
_FAKE = r"""
import json, os, sys
log = os.environ["FAKE_LOG"]
with open(log, "a", encoding="utf-8") as fh:
    fh.write("SPAWN\n")
print(json.dumps({"type": "ready", "game_version": os.environ["STS2_GAME_VERSION"]}), flush=True)
n = 0
for line in sys.stdin:
    cmd = json.loads(line)
    if cmd.get("cmd") == "quit":
        break
    with open(log, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(cmd, sort_keys=True) + "\n")
    n += 1
    if cmd.get("cmd") == "crash":
        sys.exit(3)
    if cmd.get("cmd") == "hang":
        import time
        time.sleep(60)
    if cmd.get("cmd") == "throw":
        print("[ERROR] System.NullReferenceException: boom", file=sys.stderr, flush=True)
    if cmd.get("cmd") == "bad":
        print(json.dumps({"type": "error", "message": "no"}), flush=True)
        continue
    if cmd.get("cmd") == "write_continue_save":
        try:
            os.makedirs(os.path.dirname(cmd["path"]) or ".", exist_ok=True)
            with open(cmd["path"], "w", encoding="utf-8") as fh:
                fh.write(f"SAVE {n} {os.environ.get('FAKE_SALT', '')}")
        except OSError as exc:
            print(json.dumps({"type": "error", "message": f"SaveCheckpoint failed: {exc}"}), flush=True)
            continue
        print(json.dumps({"type": "save_result", "success": True, "path": cmd["path"], "size": n}), flush=True)
        continue
    if cmd.get("cmd") == "load_save" and "path" in cmd:
        if not os.path.exists(cmd["path"]):
            print(json.dumps({"type": "error", "message": "Save file not found: " + cmd["path"]}), flush=True)
            continue
        with open(cmd["path"], encoding="utf-8") as fh:
            print(json.dumps({"type": "decision", "n": n, "loaded": fh.read()}), flush=True)
        continue
    reply = {"type": "decision", "n": n, "got": cmd, "salt": os.environ.get("FAKE_SALT", "")}
    print(json.dumps(reply), flush=True)
"""


@pytest.fixture
def fake(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    script = tmp_path / "fake_headless.py"
    script.write_text(_FAKE, encoding="utf-8")
    log = tmp_path / "fake.log"
    monkeypatch.setenv("FAKE_LOG", str(log))
    monkeypatch.setenv(oracle_cache.CACHE_DIR_ENV, str(tmp_path / "cache"))
    monkeypatch.setenv(oracle_cache.CACHE_ENV, "1")
    monkeypatch.delenv("STS2_HEADLESS_BIN", raising=False)
    monkeypatch.delenv("STS2_FAKE_KNOB", raising=False)
    monkeypatch.setattr(sts2_client, "oracle_available", lambda version=None: True)
    monkeypatch.setattr(sts2_client, "_spawn_cmd", lambda: [sys.executable, str(script)])
    ident = {"ns": "vtest-0000000000000000"}
    monkeypatch.setattr(
        oracle_cache, "oracle_identity", lambda *a: (ident["ns"], ("STS2_FAKE_KNOB",))
    )

    class Fake:
        cache = tmp_path / "cache"

        @staticmethod
        def spawns() -> int:
            if not log.exists():
                return 0
            return log.read_text(encoding="utf-8").splitlines().count("SPAWN")

        @staticmethod
        def received() -> list[dict]:
            if not log.exists():
                return []
            return [
                json.loads(x) for x in log.read_text(encoding="utf-8").splitlines() if x != "SPAWN"
            ]

        @staticmethod
        def clear() -> None:
            log.unlink(missing_ok=True)

        @staticmethod
        def set_namespace(ns: str) -> None:
            ident["ns"] = ns

    yield Fake
    oracle_cache.close_stores()


def _play(cmds: list[dict]) -> list[dict]:
    g = Game()
    try:
        return [g.send(c) for c in cmds]
    finally:
        g.close()


A = {"cmd": "start_run", "character": "Ironclad", "seed": "s"}
B = {"cmd": "action", "action": "end_turn"}
C = {"cmd": "get_map"}
D = {"cmd": "legal_actions"}


def test_a_miss_records_and_a_hit_replays_without_starting_the_process(fake):
    first = _play([A, B, C])
    assert fake.spawns() == 1
    fake.clear()
    again = _play([A, B, C])
    assert again == first
    assert fake.spawns() == 0
    assert fake.received() == []


def test_a_replay_that_diverges_starts_the_process_at_the_same_state(fake):
    first = _play([A, B, C])
    fake.clear()
    replies = _play([A, B, D])
    assert replies[:2] == first[:2]
    assert fake.spawns() == 1
    # The process got the cached prefix first, then the new command.
    assert fake.received() == [A, B, D]
    assert replies[2]["n"] == 3 and replies[2]["got"] == D


def test_the_diverged_tail_is_recorded_too(fake):
    _play([A, B, C])
    _play([A, B, D])
    fake.clear()
    _play([A, B, D])
    assert fake.spawns() == 0


def test_a_namespace_change_invalidates(fake):
    _play([A, B])
    fake.clear()
    fake.set_namespace("vtest-1111111111111111")
    _play([A, B])
    assert fake.spawns() == 1


def test_a_runner_read_env_var_is_part_of_the_key(fake, monkeypatch):
    _play([A, B])
    fake.clear()
    monkeypatch.setenv("STS2_FAKE_KNOB", "1")
    _play([A, B])
    assert fake.spawns() == 1


def test_the_switch_off_bypasses_the_cache(fake, monkeypatch):
    monkeypatch.setenv(oracle_cache.CACHE_ENV, "0")
    _play([A, B])
    _play([A, B])
    assert fake.spawns() == 2
    assert not fake.cache.exists() or not any(fake.cache.iterdir())


def test_the_cache_is_off_when_the_variable_is_unset(fake, monkeypatch):
    monkeypatch.delenv(oracle_cache.CACHE_ENV)
    _play([A])
    _play([A])
    assert fake.spawns() == 2


def test_refresh_runs_the_oracle_and_rewrites_the_entries(fake, monkeypatch):
    _play([A, B])
    monkeypatch.setenv("FAKE_SALT", "new")
    monkeypatch.setenv(oracle_cache.CACHE_ENV, "refresh")
    fake.clear()
    refreshed = _play([A, B])
    assert fake.spawns() == 1
    assert refreshed[1]["salt"] == "new"
    monkeypatch.setenv(oracle_cache.CACHE_ENV, "1")
    fake.clear()
    assert _play([A, B]) == refreshed
    assert fake.spawns() == 0


def test_a_corrupted_entry_is_ignored(fake):
    first = _play([A, B])
    (db,) = fake.cache.glob("*.sqlite")
    conn = sqlite3.connect(db)
    with conn:
        conn.execute("UPDATE replies SET v = x'00ff00ff'")
    conn.close()
    fake.clear()
    assert _play([A, B]) == first
    assert fake.spawns() == 1


def test_a_corrupted_store_file_is_ignored(fake):
    _play([A])
    oracle_cache.close_stores()
    for p in fake.cache.glob("*.sqlite*"):
        p.unlink()
    (fake.cache / "vtest-0000000000000000.sqlite").write_bytes(b"not a database" * 100)
    fake.clear()
    replies = _play([A, B])
    assert fake.spawns() == 1
    assert replies[1]["got"] == B


def test_a_stale_entry_is_caught_when_the_process_replays_the_prefix(fake, monkeypatch):
    _play([A, B])
    monkeypatch.setenv("FAKE_SALT", "changed")
    g = Game()
    try:
        g.send(A)  # served from the cache
        with pytest.raises(oracle_cache.OracleCacheStale):
            g.send(C)  # miss: the replayed A gets a different reply
    finally:
        g.close()
    # The stale entries were dropped: the next session records afresh.
    fake.clear()
    assert _play([A, B])[0]["salt"] == "changed"
    assert fake.spawns() == 1


def test_a_crashed_session_is_not_written(fake):
    g = Game()
    try:
        g.send(A)
        with pytest.raises(RuntimeError, match="EOF from game process"):
            g.send({"cmd": "crash"})
    finally:
        g.close()
    fake.clear()
    _play([A])
    assert fake.spawns() == 1


def test_a_session_whose_world_threw_is_not_written(fake):
    _play([A, {"cmd": "throw"}, B])
    fake.clear()
    _play([A])
    assert fake.spawns() == 1


def test_an_error_reply_from_a_live_process_is_an_ordinary_reply(fake):
    first = _play([A, {"cmd": "bad"}, B])
    fake.clear()
    assert _play([A, {"cmd": "bad"}, B]) == first
    assert first[1]["type"] == "error"
    assert fake.spawns() == 0


def test_a_hung_reply_is_not_written(fake, monkeypatch):
    monkeypatch.setenv(sts2_client.REPLY_TIMEOUT_ENV, "1")
    g = Game()
    try:
        g.send(A)
        with pytest.raises(sts2_client.OracleHang):
            g.send({"cmd": "hang"})
    finally:
        g.close()
    fake.clear()
    _play([A])
    assert fake.spawns() == 1


def test_a_save_is_replayed_by_writing_the_file_it_wrote(fake, tmp_path):
    # GH #2020: the entry holds the file, so a replay needs no process.
    path = tmp_path / "a" / "x.save"
    save = {"cmd": "write_continue_save", "path": str(path)}
    first = _play([A, save, B])
    written = path.read_bytes()
    path.unlink()
    fake.clear()
    assert _play([A, save, B]) == first
    assert fake.spawns() == 0
    assert path.read_bytes() == written


def test_a_save_to_another_path_replays_to_that_path(fake, tmp_path):
    _play([A, {"cmd": "write_continue_save", "path": str(tmp_path / "x.save")}, B])
    fake.clear()
    other = tmp_path / "new" / "y.save"
    replies = _play([A, {"cmd": "write_continue_save", "path": str(other)}, B])
    assert fake.spawns() == 0
    assert replies[1]["path"] == str(other)
    assert other.read_text(encoding="utf-8") == (tmp_path / "x.save").read_text(encoding="utf-8")


def test_a_load_is_keyed_on_what_the_file_holds(fake, tmp_path):
    one, two, three = tmp_path / "1.save", tmp_path / "2.save", tmp_path / "3.save"
    one.write_text("SAVE same", encoding="utf-8")
    two.write_text("SAVE same", encoding="utf-8")
    three.write_text("SAVE other", encoding="utf-8")
    _play([A, {"cmd": "load_save", "path": str(one)}, B])
    fake.clear()
    _play([A, {"cmd": "load_save", "path": str(two)}, B])
    assert fake.spawns() == 0
    replies = _play([A, {"cmd": "load_save", "path": str(three)}, B])
    assert fake.spawns() == 1
    assert replies[1]["loaded"] == "SAVE other"


def test_a_saved_and_reloaded_run_replays_without_the_process(fake, tmp_path):
    path = tmp_path / "x.save"
    cmds = [
        A,
        {"cmd": "write_continue_save", "path": str(path)},
        {"cmd": "load_save", "path": str(path)},
        B,
    ]
    first = _play(cmds)
    path.unlink()
    fake.clear()
    assert _play(cmds) == first
    assert fake.spawns() == 0


def test_a_miss_after_a_replayed_save_brings_the_process_up_to_it(fake, tmp_path):
    path = tmp_path / "x.save"
    save = {"cmd": "write_continue_save", "path": str(path)}
    _play([A, save, B])
    fake.clear()
    replies = _play([A, save, C])
    assert fake.spawns() == 1
    assert fake.received() == [A, save, C]
    assert replies[2]["n"] == 3


def test_a_load_of_a_missing_file_runs_uncached(fake, tmp_path):
    load = {"cmd": "load_save", "path": str(tmp_path / "none.save")}
    _play([A, load, B])
    fake.clear()
    _play([A, load, B])
    assert fake.spawns() == 1
    assert fake.received() == [A, load, B]


def test_a_failed_save_ends_caching(fake, tmp_path):
    # A save onto a directory fails; the oracle's error message may name the
    # path, so nothing from there on is stored.
    save = {"cmd": "write_continue_save", "path": str(tmp_path)}
    assert _play([A, save, B])[1]["type"] == "error"
    fake.clear()
    assert _play([A, save, B])[1]["type"] == "error"
    assert fake.spawns() == 1
    assert fake.received() == [A, save, B]


def test_a_replayed_session_reports_no_world_errors_without_starting(fake):
    _play([A, B])
    fake.clear()
    g = Game()
    g.send(A)
    assert g.world_errors() == {"count": 0, "sample": []}
    g.proc.kill()
    g.proc.wait(timeout=5)
    g.close()
    assert fake.spawns() == 0


def test_reaching_for_the_pipes_starts_the_process(fake):
    _play([A, B])
    fake.clear()
    g = Game()
    try:
        g.send(A)
        assert g.proc.stdin is not None
        assert fake.spawns() == 1
        assert g.send(B)["n"] == 2
    finally:
        g.close()


def test_a_session_that_watches_stderr_runs_uncached(fake):
    _play([A])
    fake.clear()
    g = Game(watch_stderr="boom")
    try:
        g.send(A)
    finally:
        g.close()
    assert fake.spawns() == 1


def test_a_killed_replay_session_answers_no_more(fake):
    _play([A, B])
    g = Game()
    g.send(A)
    g.proc.kill()
    assert g.proc.poll() is not None
    with pytest.raises(RuntimeError, match="EOF from game process"):
        g.send(B)
    g.close()
    assert fake.spawns() == 1


def test_a_store_left_unused_for_a_month_is_pruned(fake):
    import os
    import time

    fake.cache.mkdir(parents=True)
    old = fake.cache / "v0.0.0-dead.sqlite"
    old.write_bytes(b"")
    stamp = time.time() - 40 * 86400
    os.utime(old, (stamp, stamp))
    _play([A])
    assert not old.exists()
    assert list(fake.cache.glob("vtest-*.sqlite"))


def test_a_bare_game_is_uncached():
    g = object.__new__(Game)
    assert g._cache is None
