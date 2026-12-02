/** Readable names for the run state panel (no raw game ids on screen). */
import { titleCase } from "../advice/marks";

/** The letters and colours of a drill's three paths. */
export const LETTERS = ["A", "B", "C"] as const;
export const PICK_COLORS = ["var(--pt-a)", "var(--pt-b)", "var(--pt-c)"];

/** "StrikeIronclad" → "Strike", "PommelStrike" → "Pommel Strike". */
export function cardLabel(id: string): string {
  const base = id.replace(/Ironclad$/, "");
  return base.replace(/([a-z0-9])([A-Z])/g, "$1 $2");
}

/** "RELIC.BURNING_BLOOD" → "Burning Blood"; "FirePotion" → "Fire Potion"
 *  (`rm.potions()` ids are PascalCase, relic ids SCREAMING_SNAKE). */
export function itemLabel(id: string): string {
  const base = id.slice(id.lastIndexOf(".") + 1);
  return base.includes("_") || base === base.toUpperCase()
    ? titleCase(base)
    : base.replace(/([a-z0-9])([A-Z])/g, "$1 $2");
}

export function deckSummary(deck: [string, boolean][]): string[] {
  const counts = new Map<string, number>();
  for (const [id, up] of deck) {
    const k = `${cardLabel(id)}${up ? "+" : ""}`;
    counts.set(k, (counts.get(k) ?? 0) + 1);
  }
  return [...counts].map(([k, n]) => (n > 1 ? `${k} ×${n}` : k));
}
