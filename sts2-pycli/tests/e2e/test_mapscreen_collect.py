"""Map-decision corpus dump (map-encoding screen, Task 3)."""

from __future__ import annotations

import json
import os
import pathlib

import numpy as np
import pytest

pytest.importorskip("sts2_rs")

#: A torch checkpoint (`.pt`): the committed `.e2ew` is Rust-only (no python loader and
#: no binding forwards a stored row), so the re-forward needs the torch net.
CKPT = pathlib.Path(
    os.environ.get("MAPSCREEN_CKPT", str(pathlib.Path.home() / "runs/d2500-swap/ema0999.pt"))
)
SEEDS = [1, 2, 3, 4, 5]


@pytest.mark.slow
def test_dump_has_dag_and_hp_column(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    from ppo.e2e import contracts as C
    from ppo.e2e.mapscreen import collect as M
    from ppo.e2e.mapscreen.oracle import parse_dag

    if not CKPT.exists():
        pytest.skip("no torch e2e checkpoint (set MAPSCREEN_CKPT)")
    monkeypatch.setenv("STS2_ALLOW_PLAIN_WHEEL", "1")
    monkeypatch.setenv("STS2_E2E_CHARS", "1")
    M.dump_map_decisions(str(CKPT), str(tmp_path), SEEDS)
    files = sorted(tmp_path.glob("*.npz"))
    assert len(files) == len(SEEDS)
    n_rec = 0
    for f in files:
        z = np.load(f, allow_pickle=False)
        assert int(z["hp_idx"]) == C.XF["R_HP"]
        assert int(z["hp_frac_idx"]) == C.XF["R_HP_FRAC"]
        for i in range(len(z["floor"])):
            n_rec += 1
            dag = parse_dag(json.loads(str(z["full_map"][i])))
            assert dag.cone
            assert len(z["moves"][i]) >= 1
            # the stored row's HP scalar is editable and moves the net's reading
            rb = M.load_row(z, i)
            hp = float(rb["cont"][0, int(z["hp_idx"])])
            assert hp == pytest.approx(int(z["hp"][i]) / 100.0, abs=2e-3)
            lg0, h0 = M.reforward(str(CKPT), rb)
            M.edit_hp(rb, 5.0)
            assert float(rb["cont"][0, int(z["hp_idx"])]) == pytest.approx(0.05, abs=1e-3)
            lg1, h1 = M.reforward(str(CKPT), rb)
            assert not np.allclose(h0, h1)
            assert not np.allclose(lg0, lg1)
    assert n_rec > 0
