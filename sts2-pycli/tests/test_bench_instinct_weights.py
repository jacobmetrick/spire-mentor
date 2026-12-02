"""The bench agent can play an Instinct net other than the committed one
(a later milestone), named by --instinct-weights."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "python"))

pytest.importorskip("sts2_rs")

from bench_agents.instinct_policy import InstinctPolicy
from realgame_instinct import default_weights_path


def test_the_committed_net_is_the_default() -> None:
    assert InstinctPolicy("Ironclad", 10, "v0.111.0").adv._weights == default_weights_path()


def test_a_named_net_is_the_one_loaded(tmp_path: Path) -> None:
    net = tmp_path / "later.e2ew"
    assert InstinctPolicy("Ironclad", 10, "v0.111.0", weights=net).adv._weights == net
