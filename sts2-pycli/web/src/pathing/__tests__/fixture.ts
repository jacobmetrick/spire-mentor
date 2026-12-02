import type { Bank, BankMap, FlowEntry, LevelScores } from "../bank";

const node = (col: number, row: number, type: string, kids: [number, number][] = []) => ({
  col, row, type, children: kids.map(([c, r]) => ({ col: c, row: r })),
});

/** A tiny act: two starts, a merge, a fork, a merge; six paths.
 *   row 4: (0,4) RestSite        (2,4) Elite
 *   row 3: (0,3) Elite -> 0,4    (2,3) Monster -> 0,4 / 2,4
 *   row 2: (1,2) Monster -> 0,3 / 2,3
 *   row 1: (0,1) Monster -> 1,2  (2,1) Unknown -> 1,2
 */
export const MAP = {
  rows: [
    [node(1, 0, "Ancient", [[0, 1], [2, 1]])],
    [node(0, 1, "Monster", [[1, 2]]), node(2, 1, "Unknown", [[1, 2]])],
    [node(1, 2, "Monster", [[0, 3], [2, 3]])],
    [node(0, 3, "Elite", [[0, 4]]), node(2, 3, "Monster", [[0, 4], [2, 4]])],
    [node(0, 4, "RestSite", [[1, 5]]), node(2, 4, "Elite", [[1, 5]])],
  ],
  boss: { col: 1, row: 5, type: "Boss" },
};

export const PATHS: [number, number][][] = [
  [[0, 1], [1, 2], [0, 3], [0, 4]], // 0: M M E R
  [[0, 1], [1, 2], [2, 3], [0, 4]], // 1: M M M R
  [[0, 1], [1, 2], [2, 3], [2, 4]], // 2: M M M E
  [[2, 1], [1, 2], [0, 3], [0, 4]], // 3: U M E R   <- best
  [[2, 1], [1, 2], [2, 3], [0, 4]], // 4: U M M R
  [[2, 1], [1, 2], [2, 3], [2, 4]], // 5: U M M E
];

export const FEAT_ORDER = ["elites", "rests", "shops", "unknowns", "monsters", "hard_hallway", "rest_before_elite", "elite_pairs_no_rest"];
// elites rests shops unknowns monsters hard_hallway rest_before_elite elite_pairs_no_rest
export const FEATS = [
  [1, 1, 0, 0, 3, 0, 0, 0],
  [0, 1, 0, 0, 3, 0, 0, 0],
  [1, 0, 0, 0, 3, 0, 0, 0],
  [1, 1, 0, 1, 2, 0, 0, 0],
  [0, 1, 0, 1, 2, 0, 0, 0],
  [1, 0, 0, 1, 2, 0, 0, 0],
];

export function scores(over: Partial<LevelScores> = {}): LevelScores {
  return {
    n_a: 8,
    n_b: 12,
    mean: [0.40, 0.30, 0.35, 0.50, 0.38, 0.47],
    d_best: [-0.10, -0.20, -0.15, 0, -0.12, -0.03],
    se_best: [0.02, 0.02, 0.02, 0, 0.02, 0.02],
    paired: [1, 1, 1, 1, 1, 1],
    rank: [3, 6, 5, 1, 4, 2],
    bail: [0.05, 0.0, 0.3, 0.05, 0.0, 0.1],
    pick3: [3, 0, 1],
    surv: [0.8, 0.9, 0.7, 0.9, 0.92, 0.75],
    up: [0.5, 0.333, 0.5, 0.556, 0.413, 0.627],
    flow: flowEntry(),
    ...over,
  };
}

/** The flowchart drill: path 5 counts as the 2-elite path (see `FEATS_FLOW`), bail-able. */
export function flowEntry(over: Partial<FlowEntry> = {}): FlowEntry {
  const arm = (mean: number, surv: number, bail: number) => ({ mean, surv, up: mean / surv, bail });
  return {
    n: 96,
    best: 3,
    maxe: 5,
    elites: 2,
    d_on: -0.01,
    se_on: 0.01,
    d_off: -0.08,
    se_off: 0.015,
    d_best_off: -0.005,
    se_best_off: 0.005,
    verdict: "bailable",
    near: [],
    arms: {
      best_on: arm(0.5, 0.9, 0.05),
      maxe_on: arm(0.49, 0.85, 0.3),
      maxe_off: arm(0.42, 0.7, 0),
      best_off: arm(0.495, 0.88, 0),
    },
    exits: [[1, 2]],
    bail_at: [[1, 2, 0.3]],
    ...over,
  };
}

/** FEATS with path 5 (U M M E) counted as two elites, so the max-elite path differs from the best plan. */
export const FEATS_FLOW = FEATS.map((f, i) => (i === 5 ? [2, ...f.slice(1)] : f));

export function bankMap(seed: number, over: Partial<BankMap> = {}): BankMap {
  return {
    seed,
    floor: 0,
    hp: 64,
    max_hp: 80,
    gold: 99,
    deck: [["StrikeIronclad", false], ["StrikeIronclad", false], ["DefendIronclad", false], ["Bash", true]],
    relics: ["RELIC.BURNING_BLOOD", "RELIC.ARCANE_SCROLL"],
    potions: [],
    map: MAP as unknown as BankMap["map"],
    paths: PATHS,
    feats: FEATS_FLOW,
    levels: { beginner: scores(), intermediate: scores(), pro: scores() },
    ...over,
  };
}

export function bank(n = 3): Bank {
  return {
    version: 1,
    game_version: "v0.111.0",
    character: "Ironclad",
    ascension: 10,
    checkpoint: "ema0999_d2000",
    feat_order: FEAT_ORDER,
    levels: [
      { id: "beginner", eps: 0.1, cal: [0, 1], wr: 0.12 },
      { id: "intermediate", eps: 0.07, cal: [0, 1], wr: 0.24 },
      { id: "pro", eps: 0, cal: [0, 1], wr: 0.56 },
    ],
    room_values: { elites: 0.056, rests: 0.047, shops: 0.034, unknowns: 0.024, rest_before_elite: 0.056, elite_pairs_no_rest: -0.01 },
    maps: Array.from({ length: n }, (_, i) => bankMap(161000000 + i)),
  };
}
