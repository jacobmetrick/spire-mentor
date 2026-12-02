# Spire Bench paired measure: real game vs full view, and net-input parity

**Date:** 2026-11-21 · **PR:** #1720 (the parity fixes) · **Data:** `2026-11-21-spire-bench-paired/`

## Question

Does an agent lose win rate when it plays the real game through the Spire Bench referee? On the referee it sees only the player view and rebuilds every fight from that view. The comparison arm plays the same dice with the full game state.

## Setup

- **Pairing.** Referee episode *n* and its full-view twin share one episode key, so they play the same dice (`run.sh`).
  - The referee arm runs through a local gateway (`bench.json`, keyed RNG, `max_workers` 16).
  - The local arm runs on a keyed host with the full view (`search_agent.py --local --paired-season-key`).
- **Agent.** Instinct: the e2e net, no search, Ironclad A10, game build v0.111.0.
- **Analysis.** `analyze.py` gives win rates with Wilson intervals and the paired difference. The CI is a normal approximation over pairs; the test is an exact McNemar test on the discordant pairs.

## Results

| Run | Net | Pairs | Referee | Full view | Referee − full view (paired 95% CI) | McNemar p |
|---|---|---|---|---|---|---|
| `instinct` (before the parity work) | d500 | 150 | 64.7% | 70.0% | −5.3 pp (±7.1) | 0.20 |
| `instinct_v2` | d500 | 150 | 64.7% | 68.7% | −4.0 pp (±6.9) | 0.35 |
| **`instinct_v3` (after #1720)** | **d2250** | **300** | **72.0%** | **73.3%** | **−1.3 pp (±3.8)** | **0.61** |

`instinct_v3` details:

- 34 discordant pairs: 15 won only on the referee, 19 only on the full view.
- 255 of 300 pairs end with the same result on the same floor.
- No errors.
- 56 fallbacks in each arm. A fallback is a decision Instinct handed to the advisor's rules.

Caveats:

- **The net changed between v2 and v3.** Main moved the e2e net from d500 to `allchar_e2e_d2250_ema0999` before v3 ran. Both v3 arms use the new net, so the paired difference holds, but v3's absolute rates are not comparable with v1/v2's. The v2 → v3 change in the gap therefore mixes the parity fixes with the net change.
- **The v3 referee arm ran in two passes.** The first launch used 20 processes against 16 gateway slots, and 60 referee episodes were refused at start (HTTP 429, 0 decisions). Their rows were dropped and episodes 240–299 were rerun with 4 processes. Refusal happened before any decision, so the rerun introduces no outcome bias.
- **Search arm.** The first search-agent pair (`search`, MCTS 1000/4000, 150 pairs) read referee 8.0% vs full view 14.0%, −6.0 pp (±5.3, p 0.049). `search_v2` holds identical rows and is not an independent run. Re-run after corpus batches 7–10 below (`search_v4`).

**Reading.** On 300 pairs the referee costs Instinct −1.3 pp, and the 95% CI is ±3.8 pp. The measure cannot tell this from zero. It rules out a loss larger than about 5 pp.

## Instinct v10–v15: the mirror fixes and the 11.0B net (2026-11-28/29)

Same shape as `instinct_v8`: Ironclad A10, v0.111.0, Instinct with no search, 300 pairs on the same episode keys (15 processes × 20, `all_i<N>.sh`, `bench_i<N>.json`). Each run adds one change to the one before it.

| Run | Net | Change | Referee | Full view | Referee − full view (paired 95% CI) | Discordant (ref-only / full-only) | McNemar p |
|---|---|---|---|---|---|---|---|
| `instinct_v10` | d4500 | belief view orders the unknown draw pile by content (#1982); rows dumped | 74.3% | 79.0% | −4.7 pp (±3.2) | 5 / 19 | 0.007 |
| `instinct_v11` | d4500 | mirror re-deals a draw the referee dealt differently, mid-play (#2000, first half); rows dumped | 74.3% | 79.0% | −4.7 pp (±3.0) | 4 / 18 | 0.004 |
| `instinct_v12` | d4500 | the same, after a crossed shuffle too (#2000) | 75.7% | 78.3% | −2.7 pp (±2.9) | 6 / 14 | 0.115 |
| `instinct_v12r` | d4500 | v12 rerun with rows dumped (identical outcomes) | 75.7% | 78.3% | −2.7 pp (±2.9) | 6 / 14 | 0.115 |
| `instinct_v13` | d4500 | the mirror answers Entropy's turn-start pick and a whole-hand Toasty Mittens pick (#2002) | 78.7% | 79.3% | −0.7 pp (±2.1) | 4 / 6 | 0.754 |
| `instinct_v14` | d4500 | the host pauses for turn-start picks by default (#2009, #2010, #2012) | 78.7% | 79.3% | −0.7 pp (±2.1) | 4 / 6 | 0.754 |
| **`instinct_v15`** | **d11018** | **the 11.0B all-characters transformer** (`--instinct-weights`, #2017) | **80.7%** | **82.3%** | **−1.7 pp (±2.3)** | **4 / 9** | **0.267** |

- No errors and no fallbacks in any of these runs. The referee arm counts about 46 k mirror desyncs per run (about 22% of its 205 k decisions); most are the hidden draw order, which the mirror resamples and reconciles.
- **v14 equals v13 game for game.** Every pair ends with the same result, floor and decision count. #2009 fixes a pause the 884 replay hit (Entropy after Tyranny); none of these 300 seeds reaches it.
- **The Toasty Mittens pick was the largest single cause.** Before #2002 the referee arm parked on stale whole-hand selects (a debug pass counted 27 dead selects on one probe, 1 after the fix, the remaining one a Headbutt prompt). #2000 had claimed no dead selects; that check missed the whole-hand select.
- **v15 against v14, per arm (same keys):** referee 242 vs 236 wins (41 gained, 35 lost), full view 247 vs 238 (38 gained, 29 lost). The net change does not separate from noise on 300 pairs.
- **v15 ran twice.** A reboot killed the first launch at 88 rows (`instinct_v15_reboot_partial/`, not analysed); the rerun started from a fresh gateway state.
- Nets: d4500 = `allchar_e2e_d4500_ema0999.e2ew` (the advisor default); d11018 = `allchar_e2e_d11018_ema0999.e2ew` (sha256 `2720a114…`), exported from `checkpoints/allchar-main/export/d0011018055559/ema0999.pt`.

**Reading.** The mirror fixes moved the gap from −4.7 pp (p 0.007) to −0.7 pp. On 300 pairs the residual cannot be told from zero, and it rules out a loss larger than about 3–4 pp. A 2000-pair run measures it more tightly (below).

### `instinct_v16`: 2000 pairs on the 11.0B net (2026-11-29)

Ironclad A10, v0.111.0, Instinct d11018 with no search, 2000 pairs (16 processes × 125, `all_i16.sh`, `bench_i16.json`), main `45fad88df`. Episodes 0–299 share v15's keys. No row dump.

| Arm | Wins | Win rate (Wilson 95%) |
|---|---|---|
| Referee | 1644/2000 | 82.2% (80.5–83.8%) |
| Full view | 1662/2000 | 83.1% (81.4–84.7%) |

- Referee − full view = **−0.9 pp, paired 95% CI ±0.8 pp, McNemar exact p 0.027** (discordant 21 referee-only / 39 full-view-only wins). 1936 of 2000 pairs end with the same result and floor.
- No errors; 39 fallbacks in each arm.
- Mirror desyncs per decision: referee 0.22, full view 0.06. The 64 pairs that end differently have the same rates as the 1936 that match (referee 0.224 vs 0.225), so the desync count does not mark the pairs that split.
- Where the referee arm loses a pair the full view wins (39): act 3 in 33, 27 of them at floor 49 (the second act-3 boss). The reverse (21): act 3 in 18, 13 at floor 49.
- The box was shared with a GNN training run at a higher priority (load about 110 on 48 cores), so the run took about 4 h 15 min; mean 120 s per run on the referee arm, 108 s on the full view.

**Reading.** The gap is real but small: the referee arm loses 0.9 pp (between 0.1 and 1.7 pp) against the full view on the same dice. It was −4.7 pp before the mirror fixes. Finding the rest needs the row diff (`pair_rows.py`) on the 64 differing pairs, which means rerunning them with `ROW_DUMP=1`.

### Targeted rerun of the 64 split pairs and the draw-pile-top fix (`instinct_v16_rr`, `instinct_v17_rr`, `instinct_v17`, 2026-11-29/30)

**Rerun.** The 64 v16 pairs that ended differently, replayed on the same keys with every policy row dumped (`all_i16rr.sh`, `bench_i16rr.json`; the gateway's new `episode_nos` hands out the listed episode numbers). All 128 games reproduced v16 exactly (result, floor and decision count), so the splits are deterministic, not noise.

**Cause.** In 31 of the 64 pairs the first row that differs is an in-fight card select (dtype COMBAT_CHOICE) that the full view's net answered and the referee arm's did not. `trace_pair.py` (it logs every mirror call around each select) shows why: a card played the top of the draw pile, which the referee withholds. The mirror played its own guess of the top card; when the world's card opened a screen (Headbutt's put-back, True Grit, Burning Pact) and the guess did not, the mirror had no choice parked, dropped, and the select fell back to its first option. First cause per episode: Havoc 16, Cascade 7, a turn-start autoplay 6, Seeker Strike 2.

**Fix** (`sts2-advisor` combat mirror, PR #2035). The mirror keeps the fight from before its last action. When the world shows a play in flight the mirror never saw, or a parked choice offering other cards than the world's, the mirror re-runs that action with the cards the world took off its draw pile pinned on top. Up to 4 cards it tries every order; for more, only the world's hand order. It keeps a re-run that stops on a choice and matches the world off the enemies. After the fix 12 of the 31 traced episodes play without a dropped select, and most of the rest drop later in the run than before. Not handled: a draw that reshuffles (the world's dice), a turn-start screen the mirror parks in another phase, Seeker Strike's random offer, random upgrade targets.

**64-pair rerun on the fix** (`instinct_v17_rr`): the full view is unchanged (64/64 identical); the referee arm wins 30 of 64 (21 before); 20 pairs now end the same (0 before). These pairs were picked because they split, so this overstates the effect on a fresh sample.

**2000 pairs on the fix** (`instinct_v17`, `all_i17.sh`, `bench_i17.json`, same keys as v16). Stopped at 1265 referee / 1507 full-view games to free the box, resumed with only the missing episode numbers (`all_i17resume.sh`, `bench_i17resume.json`, nice 19). Ironclad A10, v0.111.0, Instinct d11018, no search:

| Arm | Wins | Win rate (Wilson 95%) |
|---|---|---|
| Referee | 1651/2000 | 82.5% (80.8–84.2%) |
| Full view | 1662/2000 | 83.1% (81.4–84.7%) |

- Referee − full view = **−0.5 pp, paired 95% CI ±0.7 pp, McNemar exact p 0.135** (discordant 17 referee-only / 28 full-view-only wins). 1952 of 2000 pairs end with the same result and floor (1936 in v16).
- The full view replayed v16 exactly (2000/2000 identical), so every change is the referee arm's: 23 pairs changed result, net +7 wins.
- No errors; 39 fallbacks in each arm, as in v16.

**Reading.** The fix closes about 40% of the remaining gap (−0.9 → −0.5 pp), and the difference from the full view is no longer significant at n = 2000. The 48 pairs that still split include the unhandled hidden-draw cases above and the referee's missing future-intent information.

## Instinct with pick-N transforms held (`instinct_v9`, 2026-11-28)

Same shape as `instinct_v8`: Instinct (`d4500` EMA 0.999, no search), Ironclad A10, v0.111.0, 300 pairs, the same episode keys (`all_i9.sh`, `bench_i9.json`). Branch `fix/transform-pick-n` (PR #1983), wheel `a6c1b096ef335459`: a pick-N transform holds its picks until the last one, as C# does, and the advisor maps held picks. The branch also carries main's changes since v8 (#1971's mirror reseed, among others), so v9 − v8 is not this change alone.

| Run | Pairs | Referee | Full view | Referee − full view (paired 95% CI) | McNemar p |
|---|---|---|---|---|---|
| `instinct_v8` | 300 | 74.7% | 78.0% | −3.3 pp (±3.6) | 0.099 |
| `instinct_v9` | 300 | 74.3% (69.1–78.9) | 79.0% (74.0–83.2) | −4.7 pp (±3.2) | 0.007 |

- No errors, no fallbacks in either arm (v8: 24, all from episode 176).
- **v9 against v8, same episode keys, per arm:** referee 223 vs 224 wins, −0.3 pp (±2.2), 5 gained, 6 lost, McNemar p 1.00. Full view 237 vs 234, +1.0 pp (±1.1), 3 gained, 0 lost, p 0.25. 284 / 295 episodes end with the same result on the same floor.

**Reading.** The change is neutral for Instinct within ±2.2 pp on the referee and ±1.1 pp on the full view. The referee − full view gap at −4.7 pp now excludes zero (p 0.007), but its width overlaps v8's; the full-view arm moved more than the referee arm did.

## Instinct after the corpus batches (`instinct_v8`, 2026-11-27)

Same pairing, Instinct (`d4500` EMA 0.999, no search), Ironclad A10, v0.111.0, 300 pairs (`all_i8.sh`, `bench_i8.json`), main wheel `bb85e4ca4751fdcc`.

| Run | Net | Pairs | Referee | Full view | Referee − full view (paired 95% CI) | McNemar p |
|---|---|---|---|---|---|---|
| `instinct_v8` | d4500 | 300 | 74.7% (69.5–79.3) | 78.0% (73.0–82.3) | −3.3 pp (±3.6) | 0.099 |

- 30 discordant pairs: 10 won only on the referee, 20 only on the full view.
- No errors. Fallbacks: 24 on the referee, 0 on the full view.
- **All 24 fallbacks are one episode, SB-instinct-000176** (act 3, floor 48, Test Subject). It ended `invalid_actions`: the referee forfeits an episode after 20 invalid actions. Its full-view twin won.
- **Cause.** Mayhem auto-plays the top of the draw pile, and the referee hides the pile's order. The mirror's sampled order auto-played Havoc into Headbutt and parked on Headbutt's select. The world auto-played something else and stood at a plain play decision. A reshuffle on the way skips `$.deck.*` in the parked verify, so the park survived every reconcile. Instinct refused each turn ("the rebuilt run stands at COMBAT_CHOICE") and the rules fallback sent commands the world rejected. The advisor already dropped such a park (`advise_combat.rs`, from a 2026-08-25 live wedge); the Instinct path did not.
- **Fix** (#1908 branch): at a combat-turn decision, a mirror parked on a choice is dropped and reseeded from the world (`headless_eval.reconcile_for_a_turn`). Replaying episode 176 under the same key with the fix: won, floor 49, 0 fallbacks (`instinct_v8/rep176/`: the stalled replay's 24 miss dumps and both results).

**Reading.** −3.3 pp (±3.6) cannot be told from zero on 300 pairs. The forfeited episode is one of the 20 full-view-only wins; had the referee won it, the gap would be −3.0 pp.

## Search agent after corpus batches 7–10 (`search_v4`, 2026-11-26)

Same pairing, search agent (MCTS 1000/4000 sims, `beliefdraw`), Ironclad A10, v0.111.0, 300 pairs (12 processes × 25; `all_v4.sh`, `all_v4_referee.sh`), main at `7ed0663b3` (after #1932). The first launch's referee arm met a stale gateway on port 8652 (HTTP 500 on all 300, 0 decisions); its rows were dropped and the referee arm was re-run alone on a fresh gateway. The local arm is the first launch's.

| Run | Pairs | Referee | Full view | Referee − full view (paired 95% CI) | McNemar p |
|---|---|---|---|---|---|
| `search` (before #1720) | 150 | 8.0% | 14.0% | −6.0 pp (±5.3) | 0.049 |
| `search_v4` | 300 | 7.7% (5.2–11.2) | 12.0% (8.8–16.2) | −4.3 pp (±4.4) | 0.072 |
| **`search_v5` (after #1935)** | **300** | **11.0%** (7.9–15.0) | **12.0%** (8.8–16.2) | **−1.0 pp (±4.7)** | **0.78** |

- 45 discordant pairs: 16 won only on the referee, 29 only on the full view. No errors, no fallbacks.
- The combat mirror desyncs on 23.9% of reconciles on the referee (26,760 / 111,931) and 5.1% on the full view (5,592 / 109,790).
- Most of that is the hidden draw order, by design: 21,657 of the referee's desyncs touch only the piles (the mirror sampled another draw and reseeds from the observation); 2,319 of the full view's do.
- Outside the piles the referee has 1.5× the full view's desyncs (5,103 vs 3,298). The largest excesses: enemy intents 2,841 vs 1,652, player powers 960 vs 280, player block 581 vs 103, enemy HP 2,693 vs 1,878. Split by time from `logs/diag/mirror_divergences.jsonl` (both arms share mirror labels).

**`search_v5`, after #1935** (main `ee2039134`, `all_v5.sh`, one launch). #1935 builds the move tracker's catalog for the fight's own build. Before it, on v0.111.0 the tracker named moves the fight's machine lacks: the rebuilt enemy was AI-less and telegraphed the engine's stand-in `Attack 5` (`MonsterKind::roll_intent`), and search planned against it. The full-view arm is deterministic and replays `search_v4` exactly (36/300, 5,592 desyncs).

- 51 discordant pairs: 24 won only on the referee, 27 only on the full view. No errors, no fallbacks.
- Stand-in `Attack 5` predictions in the mirror log: 384 → 180 (both arms). TorchHeadAmalgam and the Queen are gone from the list. Test Subject (94), Parafright (23), BattleFriend V1/V2 (31) and EyeWithTeeth (11) remain (#1933).
- The overall desync rate is unchanged at 23.9%, because the hidden-draw desyncs dominate it.

**Reading.** The search agent's referee cost went −6.0 → −4.3 → −1.0 pp. After #1935 it cannot be told from zero on 300 pairs (CI ±4.7 pp). Instinct's, on the same pairing, is −1.3 pp (±3.8). Most of the −4.3 pp came from the AI-less rebuilds #1935 removed; the stand-ins left (#1933) are the next candidate.

**`search_v6`, after #1956** (`all_v6.sh`, 300 pairs, MCTS 1000/4000). #1956 infers a reviving corpse's move (`RESPAWN`) and counts the Test Subject's 3rd form as two revives.

| Run | Pairs | Referee | Full view | Referee − full view (paired 95% CI) | McNemar p |
|---|---|---|---|---|---|
| `search_v6` (after #1956) | 300 | 12.0% (8.8–16.2) | 12.0% (8.8–16.2) | +0.0 pp (±4.6) | 1.00 |

The `Attack 5` tally above over-counts: it includes real moves that deal 5 (Sludge Spinner RAGE, Two-Tailed Rat SCRATCH, a wrong random branch). The exact measure is a living enemy in the mirror with no move machine (`ai` null). In v6 there were 211 such records, all on the referee arm:

| Enemy | Records | Cause | Fix |
|---|---|---|---|
| Test Subject | 100 | `RefereeGame._enrich` skipped the tracker when no enemy was alive, so a lone boss between forms never got its `RESPAWN` | #1960 |
| Battleworn Dummy (BattleFriendV1/V2) | 63 | its only move, `NOTHING_MOVE`, shows no intent, so nothing matched | #1960 |
| Parafright, Eye With Teeth | 41, 7 | an Illusion corpse telegraphs C#'s synthetic `REVIVE_MOVE` (Heal), which no catalog lists; with `move_state` null the importer built no AI | #1962 |

**`search_v7`, after #1962** (`all_v7.sh`, main `0cb8ba34f`, 150 pairs at **MCTS 100/400**, `SIMS_REGULAR` / `SIMS_BOSS` in `run.sh`). The check counts AI-less enemies, which come from the mirror's rebuilds, not from the search, so the cheaper search is enough. The win rates are not comparable with the 1000/4000 runs.

- **0 AI-less living enemies** in 13,088 mirror records. The affected enemies were on the board: Test Subject 349 records (19 as a corpse), Parafright 230 (12), Eye With Teeth 41 (2), Battleworn Dummy 28.
- Referee 8/150 = 5.3%, full view 4/150 = 2.7%, +2.7 pp (±3.7), McNemar p 0.29.
- A first v7 launch at 1000/4000 was stopped after 14 referee episodes and is not used.

**Reading.** At 1000/4000 the search agent's referee cost is +0.0 pp (±4.6) after #1956. With #1960 and #1962, no enemy in the search agent's mirror is rebuilt without its move machine.

**`search_v8`, after #1968** (`all_v8.sh`, main `b34f7ec00`, 150 pairs at MCTS 100/400). #1968 makes the move tracker match a shown intent against every branch of a move's follow-up, not only the likeliest. The question was whether it lowers THE_OBSCURA's mirror desyncs.

| `$.encounter[X].intents` desyncs (both arms) | TheObscura | Fogmog |
|---|---|---|
| `search_v7` | 116 (113 after `end_turn`) | 17 (17) |
| `search_v8` | 117 (114 after `end_turn`) | 17 (17) |

- It does not, and it cannot. Nearly all of them are the intent the mirror predicts at `end_turn`, and THE_OBSCURA rolls that move from a `RandomBranchState` (`TheObscura.cs:66-69`). On the referee the world rolls it with the keyed generator, so the mirror's roll differs (mirror `Buff`, world `Attack 11`) and the reseed adopts the world's. This is the same class as the hidden draw order. #1968 fixes what the tracker infers after the intent is shown.
- Referee 5/150 = 3.3%, full view 4/150 = 2.7%, +0.7 pp (±2.9), McNemar p 1.00. No errors, no fallbacks.

## Real game vs native (same seeds)

This is the measure that answers "does the real game cost win rate". Instinct plays the 300 game seed strings 170000000–170000299 twice, Ironclad A10, no search:

- **native:** in the Rust engine (`seed_match/run_*.sh`, `play_trace`);
- **real game:** through the real DLL, full view, the game's own RNG (`real_trace.py`).

| Net, code | Native | Real game | Native-only / real-only wins | McNemar p |
|---|---|---|---|---|
| d500, before #1720 (`native_d500.summary.jsonl`, `real_d500_fix4.summary.jsonl`) | 75.0% | 69.0% | 47 / 29 | 0.05 |
| **d2500, main after #1721 (`native_d2500.summary.jsonl`, `real_d2500.summary.jsonl`)** | **79.7%** | **78.7%** | **17 / 14** | **0.72** |

The real game now costs −1.0 pp against native on these seeds, down from −6.0 pp. That is within noise: 31 discordant seeds. The real run had no errors.

The two rows differ in both the code (#1720) and the net, so this table does not split the improvement between them.

About d2500:

- Exported from the all-character lane's 2.5B milestone (`pinned_d0002500107852_milestone.pt`, EMA 0.999) to `sts2-pycli/data/e2e/allchar_e2e_d2500_ema0999.e2ew`, sha256 `c410b8d8…`.
- The lane's own evaluation: 812/1000 = 81.2% on Ironclad A10 (DEV-1000).
- It is not committed. For the run, `realgame_instinct.WEIGHTS_RELPATH` was pointed at it locally.

## Net-input parity (seed_match)

Here "native" means Instinct playing the run in the Rust engine. The seed match runs it and the real game (headless host, referee view, seedless rebuilds) on 47 matched seeds and finds the first decision at which the net's input tokens differ (`seed_match/first_input_diff.py`). Native rows come from `rows2`; each `rowsN/diff.txt` is one re-dump.

| Dump | After | Mean first-diff floor (cap 50) | Seeds identical for the whole run |
|---|---|---|---|
| rows16 | #1705 | 24.2 | — |
| rows18 | #1712 | 27.7 | 4 |
| rows19 | #1715 | 28.6 | 7 |

No seed got worse from one dump to the next.

The fixes are in #1720, and each has its own issue. The view gained public values the UI does not print, under the rule in `spire-bench/PROTOCOL.md`:

- an attack's base damage (#1708);
- draw-pile cards with a known position (#1710);
- the combat-history counts (#1712);
- an enchant screen's amount (#1715).

Rebuild fixes: #1700, #1701, #1702, #1707, #1711, #1713. Driver fixes: #1698, #1704, #1705, #1715.

Open first-diff buckets in rows19:

- Gold rolls at event options, an accepted residual (4 seeds).
- Draw-pile order when a multiset is equal (5).
- Forecast intents (4).
- Removed enemy corpses (#1716).
- A Lord's Parasol shop screen (seed 168).
- A card select at the act-2 boss (#1706, seed 012).

The live mod does not send `base_damage` yet (#1709).

## Files

- `run.sh`, `all*.sh`, `analyze.py`, `bench*.json`: the paired runs. `run.sh` takes `INSTINCT_WEIGHTS=<.e2ew>`; `run15.sh` is the copy v15 ran with the net written in.
- `pair_rows.py`: the row diff of discordant pairs (v10, v11, v12r). `trace_pair.py`: one episode with every mirror call around each in-fight select logged (v16_rr). The row dumps (`instinct_v1*/rows/`, about 550 MB each) and the gateway logs from v10 on are not committed; nor are the `instinct_v16_rr/rows` and `instinct_v17_rr/rows` dumps.
- `instinct*/`, `search*/`: per-episode rows (`referee.jsonl`, `local.jsonl`) and logs.
- `seed_match/`: the scripts (`real_trace.py`, `first_input_diff.py`, `row_diff.py`, `tokdiff.py`) and every dump's `diff.txt`. The row dumps themselves (14 GB) are not committed.

The full per-floor traces (about 300 MB) are not committed; the `*.summary.jsonl` files keep each seed's result, act and floor.
