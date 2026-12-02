import { test, expect, devices, type Page } from "@playwright/test";

/**
 * GH #1743: the box every screen is drawn in holds one size and one place for
 * the whole of a run, whatever comes and goes around it.
 *
 * It did not. Watched in "AI plays", the room jumped on every screen change:
 * the combat tool row (two lines, 110px on a desktop) lived inside the Board,
 * so a fight's stage was 110px shorter than the card reward before it and the
 * map after it; and the live combat-budget bar mounted ~0.7s into the run and
 * unmounted at game over, sliding the whole screen 40px down and back up.
 * The scene zooms to the stage's box (stageZoom.ts), so each of those jumps
 * re-fitted the fighters and the room too.
 *
 * A cheap AI run (1 sim per move) walks fights, rewards, the map and events
 * in well under a minute. Every animation frame records the screen box (the
 * region every screen renders into) and, in a fight, the stage; each must be
 * one rect for the whole run, and a fight's stage must fill the screen box.
 */

type Rect = { x: number; y: number; w: number; h: number };
type Sample = { t: number; screen: Rect | null; stage: Rect | null; what: string };

async function startSampling(page: Page): Promise<void> {
  await page.evaluate(() => {
    const w = window as unknown as { __boxes: Sample[] };
    w.__boxes = [];
    let last = "";
    const rect = (el: Element | null): Rect | null => {
      if (!el) return null;
      const b = el.getBoundingClientRect();
      return { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.width), h: Math.round(b.height) };
    };
    const tick = () => {
      // Only once the run is on screen (its HUD band is up): the start form
      // before it is not part of the run.
      const screen = document.querySelector(".gs-hud")
        ? rect(document.querySelector('[data-testid="screen-box"]')) : null;
      const stage = rect(document.querySelector(".gs-arena-stage"));
      const scene = document.querySelector('[data-testid="screen-box"] .gs-scene');
      const what = stage ? "combat" : scene ? scene.className.split(" ").slice(1, 2).join("") : "other";
      const key = JSON.stringify([screen, stage, what]);
      if (key !== last) { w.__boxes.push({ t: Math.round(performance.now()), screen, stage, what }); last = key; }
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
}

async function liveDecision(page: Page): Promise<string | null> {
  const r = await page.request.get("/api/live/state");
  if (r.status() === 400) return null;
  const j = await r.json();
  return j?.decision ?? j?.step?.decision ?? null;
}

// The tablet minus its `defaultBrowserType`, which a describe-level
// `test.use` may not set (it would force a new worker).
const tab = devices["Galaxy Tab S9 landscape"];
const TABLET = { viewport: tab.viewport, userAgent: tab.userAgent,
  deviceScaleFactor: tab.deviceScaleFactor, isMobile: tab.isMobile, hasTouch: tab.hasTouch };

const fmt = (r: Rect | null) => (r ? `${r.x},${r.y} ${r.w}x${r.h}` : "-");

async function watchRun(page: Page): Promise<Sample[]> {
  await page.goto("/");
  await expect(page.getByLabel("seed", { exact: true })).toBeVisible();
  // The Fool is the run the issue was filed on; he needs v0.113.0.
  const version = page.getByLabel("version");
  await expect(version).toBeVisible();
  await version.selectOption("v0.113.0");
  await page.getByRole("radio", { name: "Fool" }).click();
  await page.getByLabel("seed", { exact: true }).fill("1");
  await page.getByLabel("monster combat sims").fill("1");
  await page.getByLabel("boss combat sims").fill("1");
  await startSampling(page);
  await page.getByRole("button", { name: "Watch the AI play" }).click();
  // Fights, rewards, the map and events all go by in this window; a run that
  // ends sooner is fine, its game-over screen must hold the box too.
  const deadline = Date.now() + 45_000;
  while (Date.now() < deadline) {
    if ((await liveDecision(page)) === "game_over") break;
    await page.waitForTimeout(1000);
  }
  await page.waitForTimeout(1500);
  await page.keyboard.press("Escape");
  return page.evaluate(() => (window as unknown as { __boxes: Sample[] }).__boxes);
}

function check(samples: Sample[]): void {
  console.log(samples.map((s) => `${s.t} ${s.what.padEnd(16)} screen ${fmt(s.screen)}  stage ${fmt(s.stage)}`).join("\n"));
  const screens = samples.filter((s) => s.screen);
  const fights = samples.filter((s) => s.stage);
  const kinds = new Set(screens.map((s) => s.what));
  expect(fights.length, "the run reached a fight").toBeGreaterThan(0);
  expect(kinds.size, `the run walked more than one kind of screen: ${[...kinds]}`).toBeGreaterThan(1);
  // The first screen the run shows sets the box; nothing after may move it.
  const first = screens[0].screen;
  for (const s of screens) expect(fmt(s.screen), `${s.what} at ${s.t}ms`).toBe(fmt(first));
  for (const s of fights) expect(fmt(s.stage), `the fight's stage at ${s.t}ms`).toBe(fmt(first));
}

test.describe("the screen box holds still through an AI-played run (GH #1743)", () => {
  test.setTimeout(180_000);

  test.describe("desktop", () => {
    test.use({ viewport: { width: 1440, height: 900 } });
    test("1440x900", async ({ page }) => check(await watchRun(page)));
  });

  test.describe("short laptop", () => {
    test.use({ viewport: { width: 1366, height: 768 } });
    test("1366x768", async ({ page }) => check(await watchRun(page)));
  });

  test.describe("tablet in landscape", () => {
    test.use(TABLET);
    test("Galaxy Tab S9", async ({ page }) => check(await watchRun(page)));
  });
});
