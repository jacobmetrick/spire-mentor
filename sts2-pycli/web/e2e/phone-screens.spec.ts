import { test, expect } from "@playwright/test";
import { audit } from "./tapAudit";
import { PHONES, phoneContext, type Orientation, type PhoneSize } from "./phoneHarness";

/**
 * Every non-combat decision screen on a phone, from gallery.html (one fixture
 * per screen): each tap target is at least 44x44 real CSS px and no screen
 * overflows the page horizontally. Combat boards in the gallery are covered by
 * phone-layout.spec.ts and are skipped here by label.
 *
 * "Tap target" = visible, enabled `button`, `[role=button]` and map node
 * `g[data-can]`. A control smaller than 44px passes only when its HIT area is
 * 44x44: elementFromPoint at the corners and centre of the 44x44 box centred
 * on it lands on the control itself (a padded hit pad or ::after). Nothing is
 * skipped by selector; the only exclusions are hidden or zero-size elements,
 * disabled controls, and inline text links inside prose (none are matched by
 * the selector, so none exist to exclude).
 */
// Also skipped: screens the gallery frames at a tablet's stage (the shop at
// 1024x466, zoomed to fit it), which a phone never shows at that size.
const COMBAT = /^(Combat|Defect orb belt|Test Subject|Kaiser Crab)|tablet/;

for (const size of Object.keys(PHONES) as PhoneSize[]) {
  for (const orientation of ["portrait", "landscape"] as Orientation[]) {
    test.describe(`${size} phone, ${orientation}: non-combat screens`, () => {
      test.use(phoneContext(size, orientation));

      test("tap targets are 44px and nothing overflows", async ({ page }) => {
        await page.goto("/gallery.html");
        await page.locator("section").first().waitFor({ state: "visible" });
        await page.waitForTimeout(1500); // art and rigs settle
        const { offenders, overflows, mapScroller, mapOverhang, count, screens, nodes } = await audit(page, COMBAT, "skip");
        expect(screens, "non-combat screens audited").toBeGreaterThanOrEqual(10);
        expect(count, "tap targets audited").toBeGreaterThan(10);
        expect(nodes, "reachable map nodes audited").toBe(4);
        expect(mapScroller, "the act map scrolls horizontally on its own").toMatch(/^(auto|scroll)$/);
        // The act fits the paper: the columns close up on a narrow sheet
        // (MapView's `colFit`), so the map never scrolls sideways.
        expect(mapOverhang, "px the act map overhangs its sheet sideways").toBeGreaterThanOrEqual(0);
        expect(mapOverhang, "px the act map overhangs its sheet sideways").toBeLessThanOrEqual(1);
        expect(overflows, "controls or screen bodies wider than their screen").toEqual([]);
        expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
          "horizontal page overflow (px)").toBeLessThanOrEqual(0);
        expect(offenders, "tap targets under 44x44 (hit area included)").toEqual([]);
      });
    });
  }
}

// #1443: in live play the map is the picker, so the Proceed banner is always
// disabled, and on a phone held upright it covered the bottom rows of rooms,
// the ones you are choosing between. It is left out there now, and the sheet
// keeps no deep bottom padding for it: the rooms you can take park in sight.
for (const size of Object.keys(PHONES) as PhoneSize[]) {
  test.describe(`${size} phone, portrait: live act map`, () => {
    test.use(phoneContext(size, "portrait"));

    test("every room you can take is in sight and tappable, no banner over it", async ({ page }) => {
      await page.goto("/gallery.html");
      const section = page.locator("section", { has: page.locator("h2", { hasText: "Map (live run" }) });
      await section.locator(".gsm-parch-body").waitFor({ state: "visible" });
      await page.waitForTimeout(800); // art and the column fit settle
      const r = await section.evaluate((sec) => {
        // Frame the sheet at the phone's height (the gallery frames it 820 px
        // tall), put it on screen, and park it the way MapView does when
        // nothing is marked current: at the bottom, where row 0 is.
        const surface = sec.querySelector<HTMLElement>(":scope > .surface")!;
        surface.style.height = `${window.innerHeight}px`;
        surface.scrollIntoView({ block: "start" });
        const body = sec.querySelector<HTMLElement>(".gsm-parch-body")!;
        body.scrollTop = body.scrollHeight;
        const view = body.getBoundingClientRect();
        // the torn bottom deckle is drawn over the sheet's last ~50 px
        const deckle = sec.querySelector(".gsm-parch-bot")!.getBoundingClientRect();
        const visibleBottom = Math.min(view.bottom, deckle.top, window.innerHeight);
        const rooms = Array.from(sec.querySelectorAll<SVGGElement>("g[data-can]")).map((g) => {
          const d = (g.querySelector("circle[data-hit]") ?? g).getBoundingClientRect();
          const cx = d.left + d.width / 2, cy = d.top + d.height / 2;
          const top = document.elementFromPoint(cx, cy);
          return {
            cy: Math.round(cy),
            inSight: cy > view.top && cy < visibleBottom,
            tappable: !!top && (g === top || g.contains(top)),
          };
        });
        return { banners: sec.querySelectorAll(".gsm-proceed").length, rooms, visibleBottom: Math.round(visibleBottom) };
      });
      expect(r.banners, "Proceed banners on the live phone map").toBe(0);
      expect(r.rooms.length, "rooms you can take").toBe(4);
      for (const room of r.rooms) {
        expect(room, `room at y ${room.cy} (sheet visible to y ${r.visibleBottom})`).toMatchObject({ inSight: true, tappable: true });
      }
    });
  });
}

// Owner feedback (2026-11-13): no hover on a phone, so a shop ware's effect
// could not be read before buying. The first tap opens its sheet.
test.describe("shop wares on a phone", () => {
  test.use(phoneContext("large", "portrait"));
  test("a tap on a relic or potion opens its sheet; nothing is bought until Buy", async ({ page }) => {
    await page.goto("/gallery.html");
    const item = page.locator(".gs-shop-item").first();
    await item.scrollIntoViewIfNeeded();
    await item.tap();
    const sheet = page.locator(".gs-shop-sheet");
    await expect(sheet).toBeVisible();
    const vp = page.viewportSize()!;
    const b = (await sheet.boundingBox())!;
    expect(b.y + b.height).toBeLessThanOrEqual(vp.height + 0.5);
    for (const name of [/Buy for|Too expensive|Sold out/, /Close/]) {
      const btn = sheet.getByRole("button", { name });
      await expect(btn).toBeVisible();
      expect((await btn.boundingBox())!.height).toBeGreaterThanOrEqual(44);
    }
    // On top of everything: its Close button takes the tap.
    await sheet.getByRole("button", { name: /Close/ }).tap();
    await expect(sheet).toHaveCount(0);
  });
});


// GH #1209: the card reward's fit read the trio's line count off the size it
// was drawn at. Between 440 and 480 px of width the trio wrapped at one rung
// and not at the next, so the fit picked each from the other and the cards
// flipped between 119 and 199 px for as long as the screen was open.
test.describe("card reward on a narrow touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, deviceScaleFactor: 2, viewport: { width: 460, height: 800 } });

  test("holds one card size at each width", async ({ page }) => {
    await page.goto("/gallery.html");
    const sec = page.locator("section").filter({ has: page.locator("h2", { hasText: /^Card reward$/ }) }).first();
    await sec.locator(".gs-cardreward-slot").first().waitFor({ state: "visible" });
    for (const width of [400, 440, 450, 460, 470, 480]) {
      await page.setViewportSize({ width, height: 800 });
      await page.waitForTimeout(300); // the fit settles after the resize
      const seen: number[] = [];
      for (let i = 0; i < 12; i++) {
        seen.push(await sec.locator(".gs-cardreward-slot").first().evaluate((e) => Math.round(e.getBoundingClientRect().width)));
        await page.waitForTimeout(40);
      }
      expect(new Set(seen).size, `card widths seen at ${width}px: ${seen.join(",")}`).toBe(1);
    }
  });
});
