"""The referee worker's waits are bounded, so a stuck host fails a step (GH #1973).

Game-free: a small Python script stands in for the host.
"""

from __future__ import annotations

import asyncio
import os
import signal
import sys
import time

import pytest
import sts2_client
from spire_bench import worker as worker_mod
from spire_bench.worker import RefereeWorker, WorkerError


@pytest.fixture
def short_waits(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(RefereeWorker, "QUIT_WAIT", 0.5)
    monkeypatch.setattr(RefereeWorker, "KILL_WAIT", 1.0)
    monkeypatch.setattr(RefereeWorker, "STDERR_WAIT", 0.5)


def test_a_host_that_never_says_ready_is_stopped(monkeypatch, short_waits):
    monkeypatch.setattr(
        sts2_client, "headless_cmd", lambda: [sys.executable, "-c", "import time; time.sleep(60)"]
    )
    procs = []
    spawn = asyncio.create_subprocess_exec

    async def recording(*args, **kwargs):
        proc = await spawn(*args, **kwargs)
        procs.append(proc)
        return proc

    monkeypatch.setattr(worker_mod.asyncio, "create_subprocess_exec", recording)
    with pytest.raises(WorkerError) as err:
        asyncio.run(RefereeWorker.spawn(reply_timeout=0.5))
    assert err.value.kind == "timeout"
    (proc,) = procs
    assert proc.returncode is not None, "the silent host was left running"


# The host starts a child that holds its stdout and stderr, says ready, then
# ignores stdin (so `quit` does nothing) until it is killed.
_PIPE_HOLDER = """
import json, subprocess, sys, time
child = subprocess.Popen(
    [sys.executable, "-c", "import time; time.sleep(30)"],
    stdout=sys.stdout, stderr=sys.stderr,
)
print(json.dumps({"type": "ready", "referee": True, "child": child.pid}), flush=True)
time.sleep(60)
"""


def test_close_returns_when_a_killed_host_left_its_pipes_to_a_child(short_waits):
    async def run() -> tuple[float, int]:
        proc = await asyncio.create_subprocess_exec(
            sys.executable,
            "-c",
            _PIPE_HOLDER,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )
        worker = RefereeWorker(proc, 30.0)
        ready = await worker._read()
        t = time.monotonic()
        try:
            # Python 3.12+ `Process.wait` waits for the pipes too: without a
            # bound, close sat here until the child exited.
            await asyncio.wait_for(worker.close(), 15)
        finally:
            elapsed = time.monotonic() - t
        assert proc.returncode is not None
        return elapsed, int(ready["child"])

    child = None
    try:
        elapsed, child = asyncio.run(run())
        assert elapsed < 10, elapsed
    finally:
        if child is not None:
            try:
                os.kill(child, signal.SIGTERM)
            except OSError:
                pass
