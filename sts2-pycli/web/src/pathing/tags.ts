/**
 * Rule tags: the room-count differences that explain why a path scores below
 * the best one, ordered by how much each costs (Δfeature × its room value).
 * Only differences that point the losing way are shown — a tag must explain
 * the gap, not just describe the path.
 */
import { feature, type Bank, type BankMap, type LevelScores } from "./bank";

export interface RuleTag {
  key: string;
  text: string;
  /** Estimated cost in win chance (≥ 0). */
  cost: number;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** The room value of a feature; hard hallway fights displace an average room. */
function value(bank: Bank, key: string): number {
  const rv = bank.room_values ?? {};
  if (key === "hard_hallway") {
    const xs = ["elites", "rests", "shops", "unknowns"].map((k) => rv[k]).filter((v) => typeof v === "number");
    return xs.length ? -xs.reduce((a, b) => a + b, 0) / xs.length : 0;
  }
  return rv[key] ?? 0;
}

function describe(key: string, d: number): string | null {
  const n = Math.abs(d);
  const fewer = d < 0;
  switch (key) {
    case "elites":
      return `${plural(n, "elite", "elites")} ${fewer ? "fewer" : "more"} than the best path`;
    case "rests":
      return `${plural(n, "rest site", "rest sites")} ${fewer ? "fewer" : "more"}`;
    case "shops":
      return `${plural(n, "shop", "shops")} ${fewer ? "fewer" : "more"}`;
    case "unknowns":
      return `${plural(n, "? room", "? rooms")} ${fewer ? "fewer" : "more"}`;
    case "hard_hallway":
      return `${plural(n, "hallway fight", "hallway fights")} ${fewer ? "fewer" : "more"} past the third (late fights cost HP and pay little)`;
    case "rest_before_elite":
      return fewer ? "no rest site before the first elite" : "a rest site before the first elite";
    case "elite_pairs_no_rest":
      return fewer ? "fewer elites back to back" : "two elites back to back with no rest between";
    default:
      return null;
  }
}

const TAG_FEATS = ["elites", "rest_before_elite", "hard_hallway", "rests", "shops", "unknowns", "elite_pairs_no_rest"];

/** Why path `i` trails the best path at this level; at most `max` tags. */
export function ruleTags(bank: Bank, m: BankMap, ls: LevelScores, i: number, best: number, max = 3): RuleTag[] {
  if (i === best) return [];
  const out: RuleTag[] = [];
  for (const key of TAG_FEATS) {
    const d = feature(bank, m, i, key) - feature(bank, m, best, key);
    if (d === 0) continue;
    const contrib = d * value(bank, key);
    if (contrib >= 0) continue; // this difference doesn't explain the gap
    const text = describe(key, d);
    if (text) out.push({ key, text, cost: -contrib });
  }
  const bailGap = ls.bail[i] - ls.bail[best];
  if (bailGap >= 0.15) {
    out.push({
      key: "exits",
      text: `the rollouts had to bail out toward a rest site ${Math.round(ls.bail[i] * 100)}% of the time`,
      cost: 0.5 * bailGap * Math.max(value(bank, "rests"), 0.02),
    });
  }
  return out.sort((a, b) => b.cost - a.cost).slice(0, max);
}
