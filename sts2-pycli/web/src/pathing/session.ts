/**
 * Sessions and the per-browser drill history. The history only biases which
 * maps come up next: maps the player got wrong, and maps that exercise the
 * rule tags they keep missing, come back sooner. It lives in localStorage and
 * every access is guarded — the page works without it (private windows,
 * blocked storage).
 */
import { bestIndex, playable, type Bank, type LevelId } from "./bank";
import { ruleTags } from "./tags";

export type Mode = "pick" | "draw" | "flow" | "count";
export const SESSION_LEN = 10;
const KEY = "sts2.pathing.v1";

export interface Attempt {
  seed: number;
  level: LevelId;
  mode: Mode;
  correct: boolean;
  /** The rule tags shown for a wrong answer. */
  tags: string[];
  t: number;
}

export interface Stored {
  level: LevelId;
  mode: Mode;
  history: Attempt[];
}

const DEFAULT: Stored = { level: "intermediate", mode: "pick", history: [] };

export function loadStored(): Stored {
  try {
    const raw = globalThis.localStorage?.getItem(KEY);
    if (!raw) return { ...DEFAULT, history: [] };
    const s = JSON.parse(raw) as Partial<Stored>;
    return {
      level: s.level ?? DEFAULT.level,
      mode: s.mode ?? DEFAULT.mode,
      history: Array.isArray(s.history) ? s.history.slice(-500) : [],
    };
  } catch {
    return { ...DEFAULT, history: [] };
  }
}

export function saveStored(s: Stored): void {
  try {
    globalThis.localStorage?.setItem(KEY, JSON.stringify({ ...s, history: s.history.slice(-500) }));
  } catch {
    /* storage blocked or full: progress just isn't remembered */
  }
}

/** The tag keys a map exercises at a level: why its near miss and trap trail the best. */
export function mapTags(bank: Bank, mi: number, level: LevelId): string[] {
  const m = bank.maps[mi];
  const ls = m.levels[level];
  if (!ls) return [];
  const best = bestIndex(ls);
  const others = ls.pick3 ? ls.pick3.slice(1) : [];
  return [...new Set(others.flatMap((i) => ruleTags(bank, m, ls, i, best).map((t) => t.key)))];
}

/** Draw `n` distinct maps for a session, weighted toward past misses. */
export function drawSession(
  bank: Bank,
  level: LevelId,
  mode: Mode,
  history: Attempt[],
  rng: () => number = Math.random,
  n = SESSION_LEN,
): number[] {
  const pool = playable(bank, level, mode);
  const missedSeed = new Set(history.filter((a) => !a.correct && a.level === level).map((a) => a.seed));
  const tagMiss = new Map<string, number>();
  for (const a of history) if (!a.correct) for (const t of a.tags) tagMiss.set(t, (tagMiss.get(t) ?? 0) + 1);
  const seen = new Map<number, number>();
  for (const a of history) if (a.level === level) seen.set(a.seed, (seen.get(a.seed) ?? 0) + 1);
  const weight = (mi: number) => {
    const m = bank.maps[mi];
    let w = 1 / (1 + (seen.get(m.seed) ?? 0));
    if (missedSeed.has(m.seed)) w += 2;
    for (const t of mapTags(bank, mi, level)) w += 0.5 * (tagMiss.get(t) ?? 0);
    return w;
  };
  const left = [...pool];
  const out: number[] = [];
  while (out.length < n && left.length) {
    const ws = left.map(weight);
    let r = rng() * ws.reduce((a, b) => a + b, 0);
    let k = 0;
    while (k < left.length - 1 && r >= ws[k]) r -= ws[k++];
    out.push(left[k]);
    left.splice(k, 1);
  }
  return out;
}

/** A deterministic shuffle of the pick-3 triple for one map (seeded by the map's seed). */
export function shuffledTriple(triple: [number, number, number], seed: number): [number, number, number] {
  const t = [...triple] as [number, number, number];
  let s = (seed ^ 0x9e3779b9) >>> 0;
  for (let i = t.length - 1; i > 0; i--) {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    const j = s % (i + 1);
    [t[i], t[j]] = [t[j], t[i]];
  }
  return t;
}
