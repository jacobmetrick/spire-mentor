"""Keep both row streams for one recording and print the first differing tokens.

Usage: ``STS2_GAME_VERSION=v0.111.0 PYTHONPATH=python .venv/bin/python python/corpus_compare_detail.py <recording.jsonl.gz> <rows dir>`` (GH #1969).
"""

import gzip
import json
import os
import subprocess
import sys

sys.path.insert(0, "python")
import corpus_compare as cc
from replay_corpus import replay_one

rec, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)
meta = json.loads(gzip.open(rec, "rt", encoding="utf-8").readline())["meta"]
n_rows, r_rows = f"{out}/n.jsonl", f"{out}/r.jsonl"
for p in (n_rows, r_rows):
    open(p, "w", encoding="utf-8").close()
subprocess.run(
    [str(cc.PLAY_TRACE), str(cc.WEIGHTS), str(meta["seed"]), "1", "1"],
    env=os.environ | {"STS2_E2E_ROW_DUMP": n_rows},
    stdout=subprocess.DEVNULL,
    check=True,
)
os.environ["STS2_E2E_ROW_DUMP"] = r_rows
replay_one(rec, cc._instinct(meta), cc._ppo())
del os.environ["STS2_E2E_ROW_DUMP"]
voc = cc._vocab(os.environ["STS2_GAME_VERSION"])
N, R = cc.load_rows(n_rows), cc.load_rows(r_rows)
res = cc.walk(N, R, voc)
print(json.dumps({k: v for k, v in res.items() if k != "diffs"}))
print(json.dumps(res["diffs"])[:2000])
i = j = 0
shown = 0
while i < len(N) and j < len(R) and shown < 3:
    a, b = N[i], R[j]
    if not cc.same_input(a, b):
        k = j
        while k < len(R) and R[k]["dtype"] == 9 and not cc.same_input(a, R[k]):
            k += 1
        if k < len(R) and k > j and cc.same_input(a, R[k]):
            j = k
            continue
        if cc.buckets(a, b, voc):
            shown += 1
            print("== floor", a["floor"], "dtype", a["dtype"], "turn", a["turn"], "row", i)
            ka = {cc._key(t) for t in a["toks"]}
            kb = {cc._key(t) for t in b["toks"]}
            for side, row, other in (("native", a, kb), ("real", b, ka)):
                for t in row["toks"]:
                    if cc._key(t) not in other:
                        nm = voc.get(t[2][cc.IM], t[2][cc.IM])
                        print(f"  {side} only: sec={cc.SEC[t[0]]} id={nm} flags={t[1]}")
            print("  n_classes", len(a["cls_tok"]), len(b["cls_tok"]))
    if cc.picked(a) != cc.picked(b):
        break
    i += 1
    j += 1
