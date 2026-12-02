/** Legend slip entries — the game's own room stamps with its labels. On the
 *  slip these keep their full saturation (that is how the game's legend prints
 *  them too); only the stamps ON the paper get the duotone. `coin` marks the
 *  rows the game strikes as a filled disc. */
export const LEGEND: { label: string; rel: string; coin?: boolean }[] = [
  { label: "Unknown", rel: "run_history/event.png", coin: true },
  { label: "Merchant", rel: "run_history/shop.png" },
  { label: "Treasure", rel: "run_history/treasure.png" },
  { label: "Rest", rel: "run_history/rest_site.png" },
  { label: "Enemy", rel: "run_history/monster.png" },
  { label: "Elite", rel: "run_history/elite.png" },
];
