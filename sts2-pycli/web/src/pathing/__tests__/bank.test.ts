import { describe, expect, it } from "vitest";
import { bestIndex, countVerdict, isCorrect, nextRooms, ordinal, pathIndex, playable, pp, rightShare, validateBank, callOk, bailOk, withinNoise } from "../bank";
import { ruleTags } from "../tags";
import { drawSession, loadStored, mapTags, saveStored, shuffledTriple } from "../session";
import { bank, bankMap, flowEntry, scores } from "./fixture";

describe("bank", () => {
  it("validates a well-formed bank and rejects broken ones", () => {
    expect(validateBank(bank()).maps).toHaveLength(3);
    expect(() => validateBank({})).toThrow(/no maps/);
    const b = bank();
    b.maps[0].feats = b.maps[0].feats.slice(1);
    expect(() => validateBank(b)).toThrow(/feats\/paths/);
    const c = bank();
    c.maps[0].levels.pro = scores({ mean: [0.1] });
    expect(() => validateBank(c)).toThrow(/mean length/);
    const d = bank();
    d.maps[0].levels.pro = scores({ pick3: [0, 1, 9] });
    expect(() => validateBank(d)).toThrow(/bad pick3/);
    const e = bank() as unknown as Record<string, unknown>;
    delete e.checkpoint;
    expect(() => validateBank(e)).toThrow(/no checkpoint/);
  });

  it("finds a drawn path and judges it against the best", () => {
    const m = bankMap(1);
    const ls = m.levels.pro!;
    expect(pathIndex(m, [{ col: 2, row: 1 }, { col: 1, row: 2 }, { col: 0, row: 3 }, { col: 0, row: 4 }])).toBe(3);
    expect(pathIndex(m, [{ col: 2, row: 1 }, { col: 1, row: 2 }])).toBe(-1);
    expect(bestIndex(ls)).toBe(3);
    expect(isCorrect(ls, 3)).toBe(true);
    expect(isCorrect(ls, 5)).toBe(true); // −3pp: a practical tie
    expect(isCorrect(ls, 0)).toBe(false); // −10pp
    expect(withinNoise(ls, 0)).toBe(false); // −10pp with SE 2pp
    const noisy = { ...ls, se_best: ls.se_best.map(() => 0.06) };
    expect(isCorrect(noisy, 0)).toBe(false); // noise does not make a −10pp plan right
    expect(withinNoise(noisy, 0)).toBe(true); // but it is a close call
  });

  it("offers the first row, then only the last room's children", () => {
    const m = bankMap(1);
    expect([...nextRooms(m, [])].sort()).toEqual(["0,1", "2,1"]);
    expect([...nextRooms(m, [{ col: 2, row: 1 }])]).toEqual(["1,2"]);
    expect([...nextRooms(m, [{ col: 2, row: 1 }, { col: 1, row: 2 }])].sort()).toEqual(["0,3", "2,3"]);
  });

  it("pick mode needs a triple; draw mode takes any scored map", () => {
    const b = bank(3);
    b.maps[1].levels.pro = scores({ pick3: null });
    delete b.maps[2].levels.pro;
    expect(playable(b, "pro", "pick")).toEqual([0]);
    expect(playable(b, "pro", "draw")).toEqual([0, 1]);
    // a map where most routes tie is no draw drill
    b.maps[0].levels.pro = scores({ d_best: [-0.01, -0.02, -0.15, 0, -0.12, -0.03] });
    expect(rightShare(b.maps[0].levels.pro!)).toBeCloseTo(4 / 6);
    expect(playable(b, "pro", "draw")).toEqual([1]);
  });

  it("formats ranks and differences", () => {
    expect([1, 2, 3, 4, 11, 12, 13, 21, 22, 97].map(ordinal)).toEqual(
      ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "97th"]);
    expect(pp(-0.062)).toBe("−6.2pp");
    expect(pp(0.01)).toBe("+1.0pp");
    expect(pp(0)).toBe("0.0pp");
  });
});

describe("rule tags", () => {
  it("names only the differences that explain the gap, costliest first", () => {
    const b = bank();
    const m = b.maps[0];
    const ls = m.levels.pro!;
    // path 1 (M M M R) vs best 3 (U M E R): one elite fewer, one ? room fewer
    const tags = ruleTags(b, m, ls, 1, 3);
    expect(tags.map((t) => t.key)).toEqual(["elites", "unknowns"]);
    expect(tags[0].text).toBe("1 elite fewer than the best path");
    // path 2 (M M M E) vs best: rest fewer + unknown fewer; bail 30% vs 5% adds an exits tag
    const t2 = ruleTags(b, m, ls, 2, 3).map((t) => t.key);
    expect(t2).toContain("rests");
    expect(t2).toContain("exits");
    expect(ruleTags(b, m, ls, 3, 3)).toEqual([]);
  });
});

describe("session", () => {
  it("draws distinct maps and favours past misses", () => {
    const b = bank(6);
    const seq = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let k = 0;
    const rng = () => seq[k++ % seq.length];
    expect(new Set(drawSession(b, "pro", "pick", [], rng, 6)).size).toBe(6);
    // with r = 0.999 the last-weighted map is taken unless a miss outweighs it
    const missed = [{ seed: b.maps[0].seed, level: "pro" as const, mode: "pick" as const, correct: false, tags: [], t: 0 }];
    const counts = [0, 0, 0, 0, 0, 0];
    let s = 1;
    const lcg = () => ((s = (s * 16807) % 2147483647) / 2147483647);
    for (let i = 0; i < 600; i++) counts[drawSession(b, "pro", "pick", missed, lcg, 1)[0]]++;
    expect(counts[0]).toBeGreaterThan(Math.max(...counts.slice(1)));
  });

  it("knows which tags a map exercises", () => {
    expect(mapTags(bank(), 0, "pro")).toEqual(expect.arrayContaining(["elites"]));
  });

  it("shuffles a triple deterministically", () => {
    const t = shuffledTriple([3, 0, 1], 42);
    expect([...t].sort()).toEqual([0, 1, 3]);
    expect(shuffledTriple([3, 0, 1], 42)).toEqual(t);
  });

  it("survives blocked storage", () => {
    const orig = globalThis.localStorage;
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      get() { throw new Error("blocked"); },
    });
    try {
      expect(loadStored().history).toEqual([]);
      expect(() => saveStored({ level: "pro", mode: "draw", history: [] })).not.toThrow();
    } finally {
      Object.defineProperty(globalThis, "localStorage", { configurable: true, value: orig });
    }
  });
});

describe("flowchart", () => {
  it("grades a call: safe and bail-able both mean take it; close calls cross the take/skip line within 1 SE", () => {
    expect(callOk(flowEntry({ verdict: "safe", near: ["bailable"] }), "take")).toBe("right");
    expect(callOk(flowEntry({ verdict: "safe", near: ["bailable"] }), "skip")).toBe("wrong");
    expect(callOk(flowEntry({ verdict: "bailable", near: ["risky"] }), "skip")).toBe("close");
    expect(callOk(flowEntry({ verdict: "risky", near: [] }), "take")).toBe("wrong");
  });

  it("grades the bail room: one of the exits, or no way out when there are none", () => {
    const f = flowEntry({ exits: [[1, 2]] });
    expect(bailOk(f, { col: 1, row: 2 })).toBe(true);
    expect(bailOk(f, { col: 0, row: 1 })).toBe(false);
    expect(bailOk(f, null)).toBe(false);
    expect(bailOk(flowEntry({ exits: [] }), null)).toBe(true);
    expect(bailOk(flowEntry({ exits: undefined }), null)).toBeNull();
  });

  it("only maps with a flow entry are playable in flowchart mode", () => {
    const b = bank(3);
    delete b.maps[1].levels.pro!.flow;
    expect(playable(b, "pro", "flow")).toEqual([0, 2]);
  });

  it("rejects a flow entry pointing outside the paths", () => {
    const b = bank(1);
    b.maps[0].levels.pro!.flow = flowEntry({ maxe: 99 });
    expect(() => validateBank(b)).toThrow(/bad flow entry/);
  });
});

describe("countVerdict", () => {
  it("prefers the fresh gap and tells ties, close calls and misses apart", () => {
    const ls = scores();
    expect(countVerdict(ls, 3, 3).kind).toBe("best");
    // no fresh entry: the bank's gap (path 0: -10pp ± 2)
    expect(countVerdict(ls, 0, 3)).toMatchObject({ kind: "behind", fresh: false });
    const fresh = (d: number, se: number) => scores({ count: { pick: 0, d, se, n: 96 } });
    expect(countVerdict(fresh(-0.02, 0.01), 0, 3)).toMatchObject({ kind: "tie", fresh: true });
    expect(countVerdict(fresh(-0.05, 0.03), 0, 3).kind).toBe("close");
    expect(countVerdict(fresh(-0.08, 0.02), 0, 3).kind).toBe("behind");
    // an entry for another pick is ignored
    expect(countVerdict(fresh(-0.02, 0.01), 5, 3)).toMatchObject({ fresh: false });
  });
});
