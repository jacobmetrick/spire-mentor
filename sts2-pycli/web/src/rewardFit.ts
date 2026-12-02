/** Which reward-card size the "Choose a Card" scene has room for.
 *
 *  The scene is `overflow: hidden` (it is a five-plane painted room, not a
 *  scroll region), so a composition taller than its box does not scroll — it is
 *  CLIPPED, and what gets clipped is the bottom: the feet of the trio and the
 *  whole Skip plate. That is what a tablet in landscape saw, where the screen
 *  box under the chrome is ~517px against a composition that wants ~557.
 *
 *  Rather than re-tune the whole rhythm per screen size, only the trio moves,
 *  and only onto the ladder of CLEAN minifications of the source art (598/3,
 *  598/4, 598/5 — see REWARD_CARD_LADDER): the browser has no mipmaps, so an
 *  arbitrary "whatever fits" width just trades a clipped card for a soft one.
 */
import { cardBoxHeight } from "./cardGeometry";

/** The card row's wrapping, as measured: none of it depends on the card width
 *  currently rendered. */
export interface RewardRow {
  /** Cards in the row. */
  n: number;
  /** The width the row wraps within (the fit layer's content box). */
  width: number;
  /** The gap between two cards on a line, and between two wrapped lines. */
  colGap: number;
  rowGap: number;
  /** How much wider a card's slot is than the card. */
  slotExtra?: number;
}

/** How many lines `row` wraps into with its cards `w` px wide: a flex-wrap line
 *  holds `k` slots while `k` slots and `k - 1` gaps fit its width. */
export function rewardRows(row: RewardRow, w: number): number {
  const slot = w + (row.slotExtra ?? 0);
  const perLine = Math.max(1, Math.floor((row.width + row.colGap + 0.5) / (slot + row.colGap)));
  return Math.max(1, Math.ceil(row.n / perLine));
}

/**
 * The largest width in `ladder` whose card row still fits `avail`.
 *
 * Everything but the row is taken as measured and width-invariant, and the
 * row's own height is predicted at each rung, wrapping included. That is what
 * makes this stable: the answer does not depend on the width currently
 * rendered, so a re-measure after a rung change returns the same rung.
 *
 * It used to take the row's current line count as a constant ("a narrower card
 * cannot need MORE rows"). But a narrower card can need FEWER: on a phone the
 * trio wrapped to two lines at 199, the two-line budget picked 149, at 149 the
 * trio fit on one line, the one-line budget picked 199 again, and the cards
 * flipped between the two arrangements for as long as the screen was open
 * (GH #1209).
 *
 * @param ladder   candidate card widths, largest first
 * @param avail    the scene box's inner height
 * @param contentH the composition's natural height as rendered
 * @param rowH     the card row's height as rendered
 * @param row      the row's wrapping geometry
 */
export function fitRewardCardWidth(
  ladder: readonly number[],
  avail: number,
  contentH: number,
  rowH: number,
  row: RewardRow,
): number {
  const widest = ladder[0];
  if (!(avail > 0) || !(contentH > 0) || !(rowH > 0) || !(row.width > 0)) return widest;
  const budget = avail - (contentH - rowH); // less the banner, ledger, Skip plate, paddings
  const need = (w: number) => {
    const lines = rewardRows(row, w);
    return lines * cardBoxHeight(w) + (lines - 1) * row.rowGap;
  };
  return ladder.find((w) => need(w) <= budget) ?? ladder[ladder.length - 1];
}
