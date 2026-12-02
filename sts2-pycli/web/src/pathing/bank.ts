/**
 * The pathing trainer's drill bank (`public/pathing/bank-v1.json`), built
 * offline by `sts2-pycli/python/pathing_bank.py`. Design:
 * `docs/superpowers/specs/2026-11-09-workbench-pathing-trainer-design.md`.
 *
 * Every act-1 path of a map has a score per skill level: the calibrated win
 * chance of Instinct playing that plan (with one bail-out rule) over
 * common-random-number rollouts. The best path's value comes from fresh
 * re-deals (stage B), so it isn't inflated by being the top of ~100 noisy
 * estimates; a path counts as a best path when its gap to the best is within
 * noise.
 */
import type { FullMap, MapGraph } from "../api";

export type LevelId = "beginner" | "intermediate" | "pro";
export const LEVEL_IDS: LevelId[] = ["beginner", "intermediate", "pro"];
export const LEVEL_LABEL: Record<LevelId, string> = {
  beginner: "Beginner",
  intermediate: "Intermediate",
  pro: "Pro",
};

export type Coord = [number, number];

export interface LevelScores {
  n_a: number;
  n_b: number;
  /** Per path: calibrated win chance (stage-B mean on the shortlist, else stage A). */
  mean: number[];
  /** Per path: gap to the best path (≤ 0) and its SE (paired when `paired`). */
  d_best: number[];
  se_best: number[];
  paired: number[];
  /** 1 = best, by stage-A mean. */
  rank: number[];
  /** Share of rollouts that bailed out toward a rest site. */
  bail: number[];
  /** [best, near miss, trap] path indices, or null (draw-only at this level). */
  pick3: [number, number, number] | null;
  /** Per shortlisted path (null elsewhere): share of stage-B rollouts that survive act 1. */
  surv?: (number | null)[];
  /** Per shortlisted path: mean score of the rollouts that survive (safety × value = score). */
  up?: (number | null)[];
  /** Count it: the count's pick and its gap to the best plan (and SE) on
   *  fresh re-deals that played both (stage G), when they did. */
  count?: CountEntry;
  /** The flowchart drill at this level, when stage F ran. */
  flow?: FlowEntry;
}

export interface CountEntry {
  pick: number;
  d: number;
  se: number;
  /** Fresh re-deals behind `d`. */
  n: number;
}

/** What the count's pick is worth against the best plan. `fresh`: measured on
 *  re-deals that played it (else the bank's own, noisier gap). */
export function countVerdict(ls: LevelScores, pick: number, best: number):
  { kind: "best" | "tie" | "close" | "behind"; d: number; se: number; fresh: boolean } {
  const c = ls.count?.pick === pick ? ls.count : undefined;
  const d = c ? c.d : pick === best ? 0 : ls.d_best[pick];
  const se = c ? c.se : pick === best ? 0 : ls.se_best[pick];
  const kind = pick === best ? "best" : d >= -TIE ? "tie" : -d < NOISE_K * se ? "close" : "behind";
  return { kind, d, se, fresh: !!c };
}

export type Verdict = "safe" | "bailable" | "risky";
export const VERDICTS: Verdict[] = ["safe", "bailable", "risky"];

export interface FlowArm {
  mean: number;
  surv: number;
  up: number | null;
  /** Share of rollouts that bailed toward a rest site. */
  bail: number;
}

/**
 * Stage F: on fresh re-deals, the best plan and the best max-elite path,
 * each played with and without the bail rule. Gaps are CRN-paired against
 * the best plan with the bail rule.
 */
export interface FlowEntry {
  n: number;
  best: number;
  /** The highest-scoring path among those with the most elites. */
  maxe: number;
  /** The most elites any path of the map has. */
  elites: number;
  d_on: number;
  se_on: number;
  d_off: number;
  se_off: number;
  d_best_off: number;
  se_best_off: number;
  verdict: Verdict;
  /** Other calls within 1 SE: close calls, not misses. */
  near: Verdict[];
  arms: { best_on: FlowArm; maxe_on: FlowArm; maxe_off: FlowArm; best_off: FlowArm };
  /** Rooms on the max-elite path where a bail can turn off: an elite comes
   *  before the path's next rest site, and another exit reaches a rest site. */
  exits?: [number, number][];
  /** `[col, row, share of runs]` per room the simulator's bails left from. */
  bail_at?: [number, number, number][];
}

/** What the player decides about the max-elite path: safe and bail-able both
 *  mean "take it" (keep the bail in mind either way); too risky means skip. */
export type Call = "take" | "skip";

export const callOf = (v: Verdict): Call => (v === "risky" ? "skip" : "take");

export interface BankMap {
  seed: number;
  floor: number;
  hp: number;
  max_hp: number;
  gold: number;
  deck: [string, boolean][];
  relics: string[];
  potions: string[];
  map: FullMap;
  paths: Coord[][];
  /** Per path, the features in `Bank.feat_order`. */
  feats: number[][];
  levels: Partial<Record<LevelId, LevelScores>>;
}

export interface BankLevel {
  id: LevelId;
  eps: number;
  cal: [number, number];
  /** Measured full-run win rate at this level, when the build recorded it. */
  wr?: number;
}

export interface Bank {
  version: number;
  game_version: string;
  character: string;
  ascension: number;
  checkpoint: string;
  checkpoint_sha256?: string;
  /** UTC build date, YYYY-MM-DD. */
  generated?: string;
  feat_order: string[];
  levels: BankLevel[];
  room_values: Record<string, number>;
  maps: BankMap[];
}

/** Within-noise margin, in SE, for "this is a best path". */
export const NOISE_K = 2;

function fail(msg: string): never {
  throw new Error(`pathing bank: ${msg}`);
}

/** Shape-check a parsed bank file; throws on anything the page would trip on. */
export function validateBank(x: unknown): Bank {
  const b = x as Bank;
  if (!b || typeof b !== "object") fail("not an object");
  if (!Array.isArray(b.maps)) fail("no maps");
  if (!Array.isArray(b.feat_order) || b.feat_order.length === 0) fail("no feat_order");
  for (const k of ["game_version", "character", "checkpoint"] as const) {
    if (typeof b[k] !== "string" || !b[k]) fail(`no ${k}`);
  }
  if (typeof b.ascension !== "number") fail("no ascension");
  for (const [mi, m] of b.maps.entries()) {
    if (!m.map || !Array.isArray(m.map.rows)) fail(`map ${mi}: no full map`);
    if (!Array.isArray(m.paths) || m.paths.length === 0) fail(`map ${mi}: no paths`);
    if (!Array.isArray(m.feats) || m.feats.length !== m.paths.length) fail(`map ${mi}: feats/paths mismatch`);
    for (const [id, ls] of Object.entries(m.levels ?? {})) {
      if (!ls) continue;
      const n = m.paths.length;
      for (const k of ["mean", "d_best", "se_best", "rank", "bail"] as const) {
        if (!Array.isArray(ls[k]) || ls[k].length !== n) fail(`map ${mi} ${id}: ${k} length`);
      }
      const f = ls.flow;
      if (f && (f.best < 0 || f.best >= n || f.maxe < 0 || f.maxe >= n || !VERDICTS.includes(f.verdict))) {
        fail(`map ${mi} ${id}: bad flow entry`);
      }
      if (ls.pick3 && (ls.pick3.length !== 3 || ls.pick3.some((i) => i < 0 || i >= n))) {
        fail(`map ${mi} ${id}: bad pick3`);
      }
    }
  }
  return b;
}

export const coordKey = (c: { col: number; row: number } | Coord): string =>
  Array.isArray(c) ? `${c[0]},${c[1]}` : `${c.col},${c.row}`;

/** The index of the bank path with exactly these rooms, or -1. */
export function pathIndex(m: BankMap, coords: { col: number; row: number }[]): number {
  const key = coords.map(coordKey).join(">");
  return m.paths.findIndex((p) => p.map(coordKey).join(">") === key);
}

export function bestIndex(ls: LevelScores): number {
  return ls.rank.indexOf(1);
}

/** A plan this close to the best plan (win chance, 0–1) counts as right:
 *  plans within 3 points tie in practice. Not the noise band: at the bank's
 *  rollout counts 2 SE is 6–16 points, which would pass a third to two
 *  thirds of all paths and reward noise rather than pathing. */
export const TIE = 0.03;

/** Right: the best plan itself, or within {@link TIE} of it. */
export function isCorrect(ls: LevelScores, i: number): boolean {
  return ls.rank[i] === 1 || ls.d_best[i] >= -TIE;
}

/** The gap to the best plan is inside the simulation's noise (k SE): a miss
 *  that is a close call, not a clear mistake. */
export function withinNoise(ls: LevelScores, i: number, k = NOISE_K): boolean {
  return -ls.d_best[i] < k * Math.max(ls.se_best[i], 1e-9);
}

/** The bank map as the one-act graph `MapView` draws. */
export function graphOf(m: BankMap): MapGraph[] {
  return [{ idx: 0, act: 1, act_name: null, floor: m.floor, full_map: m.map }];
}

export const toCoords = (p: Coord[]): { col: number; row: number }[] => p.map(([col, row]) => ({ col, row }));

/** Whether an answer counts as right: the plan ties the best; (flowchart)
 *  the call matches the simulator's or is a close call next to it; (count it)
 *  every count is right. */
export function answerOk(
  ls: LevelScores,
  mode: "pick" | "draw" | "flow" | "count",
  a: { path: number; call?: Call; count?: { totals: number[]; right: number[] } },
): boolean {
  if (mode === "count") return !!a.count && a.count.totals.every((t, k) => t === a.count!.right[k]);
  if (mode === "flow") return !!ls.flow && !!a.call && callOk(ls.flow, a.call) !== "wrong";
  return isCorrect(ls, a.path);
}

/** The flowchart call is right: the simulator's call, or a close call next to it. */
export function callOk(flow: FlowEntry, c: Call): "right" | "close" | "wrong" {
  if (c === callOf(flow.verdict)) return "right";
  return flow.near.some((v) => callOf(v) === c) ? "close" : "wrong";
}

export function feature(bank: Bank, m: BankMap, i: number, name: string): number {
  const j = bank.feat_order.indexOf(name);
  return j < 0 ? 0 : m.feats[i][j];
}

/** Rooms reachable as the next step: the first row's rooms when nothing is
 *  drawn yet, else the last room's children. */
export function nextRooms(m: BankMap, drawn: { col: number; row: number }[]): Set<string> {
  const rows = m.map.rows.flat();
  if (drawn.length === 0) {
    const firstRow = Math.min(...m.paths.map((p) => p[0][1]));
    return new Set(rows.filter((n) => n.row === firstRow && m.paths.some((p) => p[0][0] === n.col && p[0][1] === n.row)).map(coordKey));
  }
  const last = drawn[drawn.length - 1];
  const node = rows.find((n) => n.col === last.col && n.row === last.row);
  return new Set((node?.children ?? []).filter((c) => rows.some((n) => n.col === c.col && n.row === c.row)).map(coordKey));
}

/** The maps playable at a level in a mode: pick-3 needs a triple. */
/** A draw drill must be selective: if more than this share of all routes
 *  count as right, the map tests nothing at that level (common at the weak
 *  levels, where combat noise swamps the path, and with few rollouts). */
export const DRAW_MAX_RIGHT = 1 / 3;

/** The share of a map's paths that count as right at a level. */
export function rightShare(ls: LevelScores): number {
  let n = 0;
  for (let i = 0; i < ls.rank.length; i++) if (isCorrect(ls, i)) n++;
  return n / ls.rank.length;
}

export function playable(bank: Bank, level: LevelId, mode: "pick" | "draw" | "flow" | "count"): number[] {
  return bank.maps.flatMap((m, i) => {
    const ls = m.levels[level];
    if (!ls) return [];
    if (mode === "flow") return ls.flow ? [i] : [];
    if (mode === "count") return m.paths.length >= 3 ? [i] : [];
    if (mode === "pick" && !ls.pick3) return [];
    if (mode === "draw" && rightShare(ls) > DRAW_MAX_RIGHT) return [];
    return [i];
  });
}

/** "12th", "1st", "22nd". */
export function ordinal(n: number): string {
  const s = n % 100 >= 11 && n % 100 <= 13 ? "th" : ({ 1: "st", 2: "nd", 3: "rd" } as Record<number, string>)[n % 10] ?? "th";
  return `${n}${s}`;
}

/** 0.432 → "43%"; signed differences → "−6.2pp". */
export const pct = (x: number): string => `${Math.round(x * 100)}%`;
export function pp(x: number): string {
  const v = Math.round(x * 1000) / 10;
  return `${v > 0 ? "+" : v < 0 ? "−" : ""}${Math.abs(v).toFixed(1)}pp`;
}

/** The bail answer is right: a room the bail can turn off from, or "no way
 *  out" on a path that has none. (Bank without exits: nothing to grade.) */
export function bailOk(flow: FlowEntry, bail: { col: number; row: number } | null): boolean | null {
  if (!flow.exits) return null;
  if (bail == null) return flow.exits.length === 0;
  return flow.exits.some(([c, r]) => c === bail.col && r === bail.row);
}
