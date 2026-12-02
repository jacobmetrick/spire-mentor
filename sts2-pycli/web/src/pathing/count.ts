/**
 * The "Count it" drill's rule: a points count a player can run in their head.
 *
 * Found by a brute-force search over whole-number room weights on 20 bank
 * maps, then checked on fresh re-deals of all 40 (stage G of the bank): the
 * path with the highest count wins as often as the strongest path the
 * simulator knows (+0.3pp ± 0.3 over 120 map-levels, every level within
 * noise). Experiment: sts2-pycli/experiments/pathing-trainer/rules/.
 *
 * The rest site before the boss is on every act-1 path, so it isn't counted.
 */
import type { BankMap, Coord } from "./bank";

export const POINTS = { elite: 5, rest: 3, shop: 3, unknown: 2 } as const;
/** Per elite on floor 6 or earlier. */
export const EARLY_PENALTY = 3;
/** The last floor an elite counts as early on. */
export const EARLY_FLOOR = 6;
/** Per elite that follows another elite with no rest site between them. */
export const CHAIN_PENALTY = 2;

export interface Tally {
  elites: number;
  rests: number;
  shops: number;
  unknowns: number;
  /** Elites on floor 6 or earlier. */
  early: number;
  /** Elites that follow another elite with no rest site in between. */
  chained: number;
  total: number;
}

function typeAt(m: BankMap, [col, row]: Coord): string | null {
  for (const r of m.map.rows ?? []) for (const n of r) if (n.col === col && n.row === row) return n.type;
  return null;
}

/** The rule's count for one path (map rows are floors: the first room is floor 1). */
export function tally(m: BankMap, path: Coord[]): Tally {
  const types = path.map((c) => typeAt(m, c));
  if (types.length && types[types.length - 1] === "RestSite") types.pop();
  const t: Tally = { elites: 0, rests: 0, shops: 0, unknowns: 0, early: 0, chained: 0, total: 0 };
  let restSinceElite = true;
  types.forEach((ty, k) => {
    if (ty === "Elite") {
      t.elites++;
      if (path[k][1] <= EARLY_FLOOR) t.early++;
      if (!restSinceElite) t.chained++;
      restSinceElite = false;
    } else if (ty === "RestSite") {
      t.rests++;
      restSinceElite = true;
    } else if (ty === "Shop") t.shops++;
    else if (ty === "Unknown") t.unknowns++;
  });
  t.total =
    POINTS.elite * t.elites +
    POINTS.rest * t.rests +
    POINTS.shop * t.shops +
    POINTS.unknown * t.unknowns -
    EARLY_PENALTY * t.early -
    CHAIN_PENALTY * t.chained;
  return t;
}

/** The rule's pick: the highest count (ties: the lowest path index). */
export function rulePick(m: BankMap): number {
  let best = 0;
  let bestT = -Infinity;
  m.paths.forEach((p, i) => {
    const t = tally(m, p).total;
    if (t > bestT) [best, bestT] = [i, t];
  });
  return best;
}

/**
 * Three paths to count: the rule's pick, then (where their counts differ
 * from those already chosen) the best plan at the level, the max-elite path
 * that scores best, the pick-3 triple, and the rest by score. Distinct counts
 * keep "which is highest" unambiguous; on a map without enough of them,
 * repeats are allowed.
 */
export function countTriple(m: BankMap, best: number, mean: number[], pick3: number[] | null): [number, number, number] {
  const totals = m.paths.map((p) => tally(m, p).total);
  const elites = m.paths.map((p) => tally(m, p).elites);
  const maxE = Math.max(...elites);
  const byMean = m.paths.map((_p, i) => i).sort((a, b) => mean[b] - mean[a]);
  const maxe = byMean.find((i) => elites[i] === maxE) ?? best;
  const cands = [best, maxe, ...(pick3 ?? []), ...byMean];
  const out = [rulePick(m)];
  for (const strict of [true, false]) {
    for (const i of cands) {
      if (out.length === 3) break;
      if (out.includes(i)) continue;
      if (strict && out.some((j) => totals[j] === totals[i])) continue;
      out.push(i);
    }
  }
  return out as [number, number, number];
}

/** "3 elites +15 · 1 rest site +3 · …": the count, item by item. */
export function breakdown(t: Tally): string[] {
  const items: string[] = [];
  const add = (n: number, one: string, many: string, pts: number) => {
    if (n) items.push(`${n} ${n === 1 ? one : many} ${pts >= 0 ? "+" : "−"}${Math.abs(n * pts)}`);
  };
  add(t.elites, "elite", "elites", POINTS.elite);
  add(t.rests, "rest site", "rest sites", POINTS.rest);
  add(t.shops, "shop", "shops", POINTS.shop);
  add(t.unknowns, "? room", "? rooms", POINTS.unknown);
  add(t.early, `elite by floor ${EARLY_FLOOR}`, `elites by floor ${EARLY_FLOOR}`, -EARLY_PENALTY);
  add(t.chained, "elite with no rest since the last", "elites with no rest since the last", -CHAIN_PENALTY);
  return items;
}
