import { describe, it, expect } from "vitest";
import { fitRewardCardWidth, rewardRows, type RewardRow } from "./rewardFit";
import { cardBoxHeight } from "./cardGeometry";

const LADDER = [199, 149, 119];

/** A trio on a row wide enough for one line at every rung. */
const WIDE: RewardRow = { n: 3, width: 1000, colGap: 50, rowGap: 16 };

/** The composition, as measured on a real screen: everything but the card row
 *  (banner, ledger, Skip plate, paddings) plus the row of cards at `w`. */
const measured = (row: RewardRow, w: number, other: number) => {
  const lines = rewardRows(row, w);
  const rowH = lines * cardBoxHeight(w) + (lines - 1) * row.rowGap;
  return { contentH: other + rowH, rowH };
};

/** The fit as the component runs it: measure at `w`, pick a rung. */
const fitAt = (row: RewardRow, avail: number, other: number, w: number) => {
  const { contentH, rowH } = measured(row, w, other);
  return fitRewardCardWidth(LADDER, avail, contentH, rowH, row);
};

describe("rewardRows", () => {
  it("wraps a flex row once its slots and gaps outgrow the width", () => {
    // 3 x 149 + 2 x 24 = 495 fits 500; 3 x 199 + 2 x 24 = 645 does not.
    const row: RewardRow = { n: 3, width: 500, colGap: 24, rowGap: 16 };
    expect(rewardRows(row, 149)).toBe(1);
    expect(rewardRows(row, 199)).toBe(2);
    expect(rewardRows({ ...row, width: 200 }, 199)).toBe(3);
    // A slot wider than its card wraps sooner.
    expect(rewardRows({ ...row, slotExtra: 10 }, 149)).toBe(2);
  });
});

describe("fitRewardCardWidth", () => {
  it("keeps the authored width when the scene has room", () => {
    expect(fitAt(WIDE, 900, 260, 199)).toBe(199);
  });

  it("comes down a rung when the composition overflows the scene", () => {
    // The tablet case: ~517px of screen box against a composition that wants
    // ~557. One rung down (149 -> 210px of card) fits with room to spare.
    expect(fitAt(WIDE, 517, 277, 199)).toBe(149);
  });

  it("is stable: re-measuring at the chosen rung returns the same rung", () => {
    const first = fitAt(WIDE, 517, 277, 199);
    expect(fitAt(WIDE, 517, 277, first)).toBe(first);
  });

  it("stops at the smallest rung rather than inventing a width", () => {
    // Nothing on the ladder fits a 200px box; a soft card beats no card, and a
    // width off the ladder would be a blurry one.
    expect(fitAt(WIDE, 200, 277, 199)).toBe(119);
  });

  it("counts every row when the trio wraps", () => {
    // Too narrow for one line at any rung: two lines plus the 16px between
    // them. A 720px box holds two lines only at 149.
    const row: RewardRow = { n: 3, width: 380, colGap: 24, rowGap: 16 };
    expect(rewardRows(row, 119)).toBe(2);
    expect(rewardRows(row, 149)).toBe(2);
    expect(fitAt(row, 720, 277, 199)).toBe(149);
    expect(fitAt(row, 700, 277, 199)).toBe(119);
  });

  it("does not flip between one line and two (GH #1209)", () => {
    // A phone: the trio wraps to two lines at 199 and fits one line at 149.
    // The box holds one line of 199 but not two. Reading the line count off
    // the current rung picked 149 from 199 and 199 from 149, forever.
    const row: RewardRow = { n: 3, width: 560, colGap: 24, rowGap: 16 };
    expect(rewardRows(row, 199)).toBe(2);
    expect(rewardRows(row, 149)).toBe(1);
    const avail = 277 + cardBoxHeight(199) + 20;
    const from199 = fitAt(row, avail, 277, 199);
    const from149 = fitAt(row, avail, 277, 149);
    expect(from199).toBe(from149);
    expect(fitAt(row, avail, 277, from199)).toBe(from199);
  });

  it("holds the authored width until it has been measured", () => {
    // Pre-layout (offsetHeight 0) must not pick a rung off a zero measurement.
    expect(fitRewardCardWidth(LADDER, 0, 0, 0, WIDE)).toBe(199);
    expect(fitRewardCardWidth(LADDER, 517, 0, 0, WIDE)).toBe(199);
    expect(fitRewardCardWidth(LADDER, 517, 600, 300, { ...WIDE, width: 0 })).toBe(199);
  });
});
