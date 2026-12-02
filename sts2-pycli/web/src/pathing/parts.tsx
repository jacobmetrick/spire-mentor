/** Pieces shared by the pathing trainer's drills. */
import { assetUrl } from "../api";
import { LEGEND } from "../components/mapLegend";
import type { BankMap, Call } from "./bank";
import { deckSummary, itemLabel } from "./labels";

export const YOU = "var(--pt-you)";
export const BEST = "var(--pt-best)";
export const MAXE = "var(--pt-maxe)";


export type Coord = { col: number; row: number };

export interface Answer {
  /** The chosen or drawn path's index in the map's path list (flowchart: step 1's path). */
  path: number;
  /** Pick mode: which letter was chosen. */
  letter?: number;
  /** Flowchart mode: the call on the max-elite path. */
  call?: Call;
  /** Flowchart mode, after "take it": the room you'd turn off from to reach a
   *  rest site if HP drops; null = "there's no way out". */
  bail?: Coord | null;
  /** Count-it mode: the three paths shown (letter order), the player's
   *  counts, and the rule's. */
  count?: { paths: number[]; totals: number[]; right: number[] };
}

export function RunState({ m }: { m: BankMap }) {
  return (
    <div className="pt-card pt-state">
      <div className="pt-stats">
        <span>HP <b>{m.hp}</b>/{m.max_hp}</span>
        <span>Gold <b>{m.gold}</b></span>
      </div>
      <div><span className="pt-muted">Relics:</span> {m.relics.map(itemLabel).join(", ") || "none"}</div>
      <div><span className="pt-muted">Potions:</span> {m.potions.map(itemLabel).join(", ") || "none"}</div>
      <div><span className="pt-muted">Deck ({m.deck.length}):</span> {deckSummary(m.deck).join(", ")}</div>
      <ul className="pt-legend" aria-label="Room types">
        {LEGEND.map(({ label, rel, coin }) => (
          <li key={label}>
            <span className={coin ? "pt-legend-ico pt-legend-ico--coin" : "pt-legend-ico"}>
              <img src={assetUrl(rel)} alt="" aria-hidden="true" />
            </span>
            {label}
          </li>
        ))}
      </ul>
    </div>
  );
}
