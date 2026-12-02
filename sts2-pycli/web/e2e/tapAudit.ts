import type { Page } from "@playwright/test";

/**
 * The tap-target and overflow audit of gallery.html's screens, shared by the
 * phone audit (e2e/phone-screens.spec.ts, every non-combat screen) and the
 * tablet one (e2e/tablet-landscape.spec.ts, the screens framed at a tablet's
 * stage). `mode` says whether `screensRe` (matched against a screen's caption)
 * picks the screens to skip or the only ones to audit.
 *
 * "Tap target" = visible `button`, `[role=button]` and map node
 * `g[data-can]`. A control smaller than 44px passes only when its HIT area is
 * 44x44: elementFromPoint at the corners and centre of the 44x44 box centred
 * on it lands on the control itself (a padded hit pad or ::after).
 */
export const FLOOR = 44;

export type Offender = { screen: string; what: string; w: number; h: number; hit: boolean; covers: string[] };
export type Overflow = { screen: string; what: string; px: number };

export async function audit(page: Page, screensRe: RegExp, mode: "skip" | "only"): Promise<{ offenders: Offender[]; overflows: Overflow[]; mapScroller: string; mapOverhang: number; count: number; screens: number; nodes: number }> {
  return page.evaluate(({ floor, re, only }) => {
    const pick = new RegExp(re);
    const offenders: Offender[] = [];
    const overflows: Overflow[] = [];
    let mapScroller = "none";
    let mapOverhang = -1;
    let count = 0;
    let screens = 0;
    let nodes = 0;
    const describe = (el: Element) => {
      const t = (el.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 30);
      const cls = (el.getAttribute("class") ?? "").split(/\s+/)[0];
      return `${el.tagName.toLowerCase()}${cls ? "." + cls : ""}${t ? ` "${t}"` : ""}`;
    };
    for (const section of Array.from(document.querySelectorAll("section"))) {
      const screen = section.querySelector("h2")?.textContent ?? "?";
      if (pick.test(screen) !== only) continue;
      screens++;
      // The screen's own box: every gallery screen sits in a `.surface` with
      // overflow:hidden, which would CLIP any in-screen overflow and hide it
      // from a page-level scrollWidth check, so it is measured here.
      const surface = section.querySelector<HTMLElement>(":scope > .surface") ?? section;
      if (surface.scrollWidth > surface.clientWidth + 1) {
        overflows.push({ screen, what: `screen body scrollWidth ${surface.scrollWidth} > clientWidth ${surface.clientWidth}`, px: surface.scrollWidth - surface.clientWidth });
      }
      // The act map's sheet (.gsm-parch-body, overflow:auto) scrolls down
      // through the act; sideways it fits (`mapOverhang`). Its nodes are
      // checked after being scrolled into view, below.
      const scroller = section.querySelector<HTMLElement>(".gsm-parch-body");
      if (scroller) {
        mapScroller = getComputedStyle(scroller).overflowX;
        // In the app the sheet is the screen, full-bleed; the gallery frames
        // it narrower than any phone (305 px on the 375 px one), so the
        // overhang is taken against the sheet at the phone's own width.
        mapOverhang = Math.max(0, scroller.scrollWidth - (scroller.clientWidth + window.innerWidth - surface.clientWidth));
      }
      const els = Array.from(section.querySelectorAll<HTMLElement | SVGElement>("button, [role=button], g[data-can]"));
      for (const el of els) {
        // Disabled controls are audited too: a disabled price tag that shrinks
        // shifts the shelf.
        el.scrollIntoView({ block: "center", inline: "center" });
        // A map node's `g` is as big as its drawn ink ring; what is TAPPED is
        // the transparent disc inside it, so that disc is the box to measure.
        const isNode = el.matches("g[data-can]");
        const r = (isNode ? el.querySelector("circle[data-hit]") ?? el : el).getBoundingClientRect();
        if (r.width === 0 || r.height === 0 || getComputedStyle(el).visibility === "hidden") continue;
        count++;
        if (isNode) nodes++;
        // Inside its screen horizontally (nodes: after scrolling into view).
        const sb = surface.getBoundingClientRect();
        const eb = el.getBoundingClientRect();
        if (eb.left < sb.left - 1 || eb.right > sb.right + 1) {
          overflows.push({ screen, what: `${describe(el)} spans ${Math.round(eb.left - sb.left)}..${Math.round(eb.right - sb.left)} of ${Math.round(sb.width)}`, px: Math.max(sb.left - eb.left, eb.right - sb.right) });
        }
        if (r.width >= floor - 0.5 && r.height >= floor - 0.5) continue;
        // Hit area: the floor-sized box centred on the control (a disc covers
        // its centre and edge midpoints, a box also its corners).
        const cx = r.left + r.width / 2, cy = r.top + r.height / 2, h = floor / 2 - 1;
        const pts: [number, number][] = isNode
          ? [[cx, cy], [cx - h, cy], [cx + h, cy], [cx, cy - h], [cx, cy + h]]
          : [[cx, cy], [cx - h, cy - h], [cx + h, cy - h], [cx - h, cy + h], [cx + h, cy + h]];
        // What a tap at each point would land on instead, when not the control.
        const covers = pts.flatMap(([x, y]) => {
          const top = document.elementFromPoint(x, y);
          return top && (el === top || el.contains(top)) ? [] : [top ? describe(top) : "nothing"];
        });
        const hit = covers.length === 0;
        if (!hit) offenders.push({ screen, what: describe(el), w: Math.round(r.width * 10) / 10, h: Math.round(r.height * 10) / 10, hit, covers });
      }
    }
    return { offenders, overflows, mapScroller, mapOverhang, count, screens, nodes };
  }, { floor: FLOOR, re: screensRe.source, only: mode === "only" });
}
