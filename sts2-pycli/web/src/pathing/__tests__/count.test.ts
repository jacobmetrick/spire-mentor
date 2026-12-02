import { describe, expect, it } from "vitest";
import { breakdown, countTriple, rulePick, tally } from "../count";
import type { BankMap, Coord } from "../bank";
import { bankMap, scores } from "./fixture";

/** One column, rows 1..10: M S U M M E E R E R (the last rest site is the pre-boss one). */
function line(types: string[]): BankMap {
  const rows = types.map((type, k) => [{ col: 0, row: k + 1, type, children: [{ col: 0, row: k + 2 }] }]);
  const path: Coord[] = types.map((_t, k) => [0, k + 1]);
  return bankMap(1, { map: { rows } as unknown as BankMap["map"], paths: [path] });
}

describe("count", () => {
  it("counts rooms, skips the pre-boss rest site, and charges early and chained elites", () => {
    const m = line(["Monster", "Shop", "Unknown", "Monster", "Monster", "Elite", "Elite", "RestSite", "Elite", "RestSite"]);
    const t = tally(m, m.paths[0]);
    expect(t).toEqual({ elites: 3, rests: 1, shops: 1, unknowns: 1, early: 1, chained: 1, total: 15 + 3 + 3 + 2 - 3 - 2 });
    expect(breakdown(t)).toEqual([
      "3 elites +15",
      "1 rest site +3",
      "1 shop +3",
      "1 ? room +2",
      "1 elite by floor 6 −3",
      "1 elite with no rest since the last −2",
    ]);
  });

  it("an elite after floor 6 isn't early; a rest site between elites breaks the chain", () => {
    const m = line(["Monster", "Monster", "Monster", "Monster", "Monster", "Monster", "Elite", "RestSite", "Elite", "RestSite"]);
    expect(tally(m, m.paths[0])).toMatchObject({ elites: 2, early: 0, chained: 0, rests: 1, total: 13 });
  });

  it("picks the highest count (lowest index on a tie) and three paths with distinct counts", () => {
    // fixture counts: 0: M M E (R) = 5-3; 1: 0; 2: M M M E = 2; 3: U M E (R) = 4; 4: U = 2; 5: U M M E = 4
    const m = bankMap(1);
    expect(m.paths.map((p) => tally(m, p).total)).toEqual([2, 0, 2, 4, 2, 4]);
    expect(rulePick(m)).toBe(3);
    const ls = scores();
    const t = countTriple(m, 3, ls.mean, ls.pick3);
    expect(t[0]).toBe(3);
    expect(new Set(t.map((i) => tally(m, m.paths[i]).total)).size).toBe(3);
  });
});
