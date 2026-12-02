import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import PathingPage from "../PathingPage";
import { cardLabel, itemLabel } from "../labels";
import { bank, bankMap, scores } from "./fixture";
import { countTriple, tally } from "../count";
import { shuffledTriple } from "../session";

const rng = () => 0;

beforeEach(() => {
  try {
    localStorage.clear();
  } catch {
    /* jsdom without storage */
  }
});
afterEach(cleanup);

async function open(mode: "pick" | "draw" | "flow" | "count", level = "Pro") {
  render(<PathingPage loadBank={async () => bank(3)} rng={rng} />);
  await screen.findByText(/Spot 1 \/ 3/);
  fireEvent.click(screen.getByRole("radio", { name: level }));
  const label = { pick: "Pick 1 of 3", draw: "Draw a path", flow: "Flowchart", count: "Count it" }[mode];
  fireEvent.click(screen.getByRole("radio", { name: label }));
  await screen.findByText(/Spot 1 \/ 3/);
}

describe("PathingPage", () => {
  it("pick: choose a path, lock it in, see the verdict and the reveal", async () => {
    await open("pick");
    expect(screen.getByText(/Which plan is best at Pro level/)).toBeTruthy();
    const lock = screen.getByRole("button", { name: "Lock in" }) as HTMLButtonElement;
    expect(lock.disabled).toBe(true);
    // the three routes are drawn on the map
    for (const l of ["A", "B", "C"]) expect(screen.getByTestId(`route-pick-${l}`)).toBeTruthy();
    // find which letter is the best path (index 3 in the fixture's pick3 [3, 0, 1])
    fireEvent.click(screen.getByRole("button", { name: /Path A/ }));
    fireEvent.click(lock);
    const fb = await screen.findByRole("status");
    expect(within(fb).getByRole("rowheader", { name: "Your plan" })).toBeTruthy();
    expect(within(fb).getAllByText(/Path [ABC]: \d+%/)).toHaveLength(3);
    expect(within(fb).getByText(/Path A: \d+%.*your pick/)).toBeTruthy();
    // all three routes stay on the map, yours on top and highlighted
    for (const l of ["A", "B", "C"]) expect(screen.getByTestId(`route-pick-${l}`)).toBeTruthy();
    expect(screen.getByTestId("route-pick-A").getAttribute("data-emphasis")).toBe("selected");
    expect(screen.getByTestId("route-pick-B").getAttribute("data-emphasis")).not.toBe("selected");
    fireEvent.click(screen.getByRole("button", { name: "Next spot" }));
    await screen.findByText(/Spot 2 \/ 3/);
  });

  it("draw: tap rooms up to the boss and get the plan scored", async () => {
    await open("draw");
    const score = screen.getByRole("button", { name: "Score my plan" }) as HTMLButtonElement;
    expect(score.disabled).toBe(true);
    // M M M R (path 1): one elite fewer than the best
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (0,1)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (1,2)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (2,3)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to RestSite (0,4)" }));
    expect(score.disabled).toBe(false);
    fireEvent.click(score);
    const fb = await screen.findByRole("status");
    expect(within(fb).getByText("✗ Not the best plan")).toBeTruthy();
    expect(within(fb).getByText("6th of 6")).toBeTruthy();
    expect(within(fb).getByText("1 elite fewer than the best path")).toBeTruthy();
    expect(screen.getByTestId("route-best")).toBeTruthy();
  });

  it("draw: undo steps back and only legal next rooms are offered", async () => {
    await open("draw");
    fireEvent.click(screen.getByRole("button", { name: "Go to Unknown (2,1)" }));
    expect(screen.queryByRole("button", { name: "Go to Monster (0,1)" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(screen.getByRole("button", { name: "Go to Monster (0,1)" })).toBeTruthy();
  });

  it("finishes a session with a score and a review list", async () => {
    await open("draw");
    for (let k = 0; k < 3; k++) {
      // the best path every time: U M E R
      fireEvent.click(screen.getByRole("button", { name: "Go to Unknown (2,1)" }));
      fireEvent.click(screen.getByRole("button", { name: "Go to Monster (1,2)" }));
      fireEvent.click(screen.getByRole("button", { name: "Go to Elite (0,3)" }));
      fireEvent.click(screen.getByRole("button", { name: "Go to RestSite (0,4)" }));
      fireEvent.click(screen.getByRole("button", { name: "Score my plan" }));
      expect(await screen.findByText("✓ The best plan")).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: k === 2 ? "Finish session" : "Next spot" }));
    }
    expect(await screen.findByText(/3 of 3 right at Pro level/)).toBeTruthy();
  });

  it("a reviewed missed spot still shows the path you drew", async () => {
    await open("draw");
    const draw = (cells: string[]) => {
      for (const c of cells) fireEvent.click(screen.getByRole("button", { name: c }));
      fireEvent.click(screen.getByRole("button", { name: "Score my plan" }));
    };
    const wrong = ["Go to Monster (0,1)", "Go to Monster (1,2)", "Go to Monster (2,3)", "Go to RestSite (0,4)"];
    const best = ["Go to Unknown (2,1)", "Go to Monster (1,2)", "Go to Elite (0,3)", "Go to RestSite (0,4)"];
    draw(wrong);
    fireEvent.click(await screen.findByRole("button", { name: "Next spot" }));
    draw(best);
    fireEvent.click(await screen.findByRole("button", { name: "Next spot" }));
    draw(best);
    fireEvent.click(await screen.findByRole("button", { name: "Finish session" }));
    fireEvent.click(await screen.findByRole("button", { name: "Spot 1" }));
    expect(await screen.findByTestId("route-you")).toBeTruthy();
    expect(screen.getByTestId("route-best")).toBeTruthy();
  });

  it("shows the run state with readable names", async () => {
    await open("pick");
    expect(screen.getByText(/Burning Blood, Arcane Scroll/)).toBeTruthy();
    expect(screen.getByText(/Strike ×2, Defend, Bash\+/)).toBeTruthy();
    expect(cardLabel("PommelStrike")).toBe("Pommel Strike");
    expect(itemLabel("FirePotion")).toBe("Fire Potion");
    expect(itemLabel("RELIC.BURNING_BLOOD")).toBe("Burning Blood");
    expect(itemLabel("ExplosiveAmpoule")).toBe("Explosive Ampoule");
  });

  it("explains each level by its noise and win rate", async () => {
    await open("pick");
    expect(screen.getByRole("radio", { name: "Beginner" }).getAttribute("title")).toBe(
      "Instinct with 10% random combat moves: wins 12% of A10 runs");
    expect(screen.getByRole("radio", { name: "Pro" }).getAttribute("title")).toBe("Instinct as is: wins 56% of A10 runs");
  });

  it("says so when the bank cannot load", async () => {
    render(<PathingPage loadBank={async () => { throw new Error("could not load the drill bank (404)"); }} />);
    expect((await screen.findByRole("alert")).textContent).toMatch(/404/);
  });

  it("flowchart: a wrong max-elite path still moves on to the call on the purple path", async () => {
    await open("flow");
    expect(screen.getByText("Find the max-elite path")).toBeTruthy();
    // M M M R: no elites
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (0,1)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (1,2)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (2,3)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to RestSite (0,4)" }));
    fireEvent.click(screen.getByRole("button", { name: "That's the max" }));
    expect(screen.getByText(/Your path has 0 elites; this map allows 2/)).toBeTruthy();
    expect(screen.getByTestId("route-maxe")).toBeTruthy();
    const lock = screen.getByRole("button", { name: "Lock in" }) as HTMLButtonElement;
    expect(lock.disabled).toBe(true);
    fireEvent.click(screen.getByRole("radio", { name: /^Too risky/ }));
    fireEvent.click(lock);
    const fb = await screen.findByRole("status");
    expect(within(fb).getByText("✗ Not quite")).toBeTruthy();
    expect(within(fb).getByText("Take it, but only with the bail")).toBeTruthy();
    expect(within(fb).getByRole("img", { name: /Safety against value/ })).toBeTruthy();
    expect(screen.getByTestId("route-best")).toBeTruthy();
    expect(screen.getByText(/0\/1 right/)).toBeTruthy();
  });

  it("flowchart: the max-elite path and the right call", async () => {
    await open("flow");
    // U M M E: the two-elite path
    fireEvent.click(screen.getByRole("button", { name: "Go to Unknown (2,1)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (1,2)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (2,3)" }));
    fireEvent.click(screen.getByRole("button", { name: "Go to Elite (2,4)" }));
    fireEvent.click(screen.getByRole("button", { name: "That's the max" }));
    expect(screen.getByText(/Your path has 2 elites, the most on this map/)).toBeTruthy();
    fireEvent.click(screen.getByRole("radio", { name: /^Take it/ }));
    fireEvent.click(screen.getByRole("button", { name: "Next: plan the bail" }));
    expect(screen.getByText("Plan the bail")).toBeTruthy();
    // only rooms on the purple path can be tapped
    expect(screen.queryByRole("button", { name: "Go to Monster (0,1)" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Go to Monster (1,2)" }));
    fireEvent.click(screen.getByRole("button", { name: "Lock in" }));
    const fb = await screen.findByRole("status");
    expect(within(fb).getByText("✓ Right call")).toBeTruthy();
    expect(within(fb).getByText(/trails the best plan by 8.0 points/)).toBeTruthy();
    expect(screen.getByText(/✓ Yes: from that monster/)).toBeTruthy();
    expect(screen.getByText(/bailed in 30% of runs, most often from the monster on row 3/)).toBeTruthy();
    expect(screen.getByTestId("route-exit1,2")).toBeTruthy();
    expect(screen.getByText(/1\/1 right/)).toBeTruthy();
  });

  it("flowchart: saying there's no way out when there is one is marked, but the call still scores", async () => {
    await open("flow");
    for (const c of ["Go to Unknown (2,1)", "Go to Monster (1,2)", "Go to Monster (2,3)", "Go to Elite (2,4)"]) {
      fireEvent.click(screen.getByRole("button", { name: c }));
    }
    fireEvent.click(screen.getByRole("button", { name: "That's the max" }));
    fireEvent.click(screen.getByRole("radio", { name: /^Take it/ }));
    fireEvent.click(screen.getByRole("button", { name: "Next: plan the bail" }));
    fireEvent.click(screen.getByRole("button", { name: "There's no way out" }));
    expect(await screen.findByText(/✗ There is a way out: one room/)).toBeTruthy();
    expect(screen.getByText(/1\/1 right/)).toBeTruthy();
  });

  it("count it: type the three counts, lock in, see each count and the count's pick", async () => {
    await open("count");
    for (const l of ["A", "B", "C"]) expect(screen.getByTestId(`route-count-${l}`)).toBeTruthy();
    const lock = screen.getByRole("button", { name: "Lock in" }) as HTMLButtonElement;
    expect(lock.disabled).toBe(true);
    // every fixture map has the same paths: the right counts, in letter order
    const m = bankMap(1);
    const right = shuffledTriple(countTriple(m, 3, scores().mean, scores().pick3), 161000000).map(
      (i) => tally(m, m.paths[i]).total,
    );
    fireEvent.change(screen.getByLabelText("Path A points"), { target: { value: String(right[0]) } });
    fireEvent.change(screen.getByLabelText("Path B points"), { target: { value: String(right[1]) } });
    expect(lock.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Path C points"), { target: { value: String(right[2] + 1) } });
    fireEvent.click(lock);
    const fb = await screen.findByRole("status");
    expect(within(fb).getByText("✗ 2 of 3 counts right")).toBeTruthy();
    expect(within(fb).getByText(`✗ you said ${right[2] + 1}`)).toBeTruthy();
    expect(within(fb).getByText(/The count picks/)).toBeTruthy();
    expect(screen.getByText(/0\/1 right/)).toBeTruthy();
  });
});
