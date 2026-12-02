/**
 * The "Count it" drill: three paths are drawn; count each with the points
 * rule (`count.ts`) and see how the highest count fares in the simulator.
 * A spot is right when all three counts are right: the drill trains the
 * count, and the reveal shows why the count is worth running.
 */
import { useMemo, useState } from "react";
import MapView, { type MapRoute } from "../components/MapView";
import { bestIndex, countVerdict, graphOf, LEVEL_LABEL, pct, pp, toCoords, type BankMap, type LevelId } from "./bank";
import { breakdown, CHAIN_PENALTY, countTriple, EARLY_FLOOR, EARLY_PENALTY, POINTS, tally } from "./count";
import { LETTERS, PICK_COLORS } from "./labels";
import { BEST, RunState, type Answer } from "./parts";
import { shuffledTriple } from "./session";

export function CountSpot({ m, level, answer, onSubmit, onNext, last }: {
  m: BankMap;
  level: LevelId;
  answer: Answer | null;
  onSubmit: (a: Answer) => void;
  onNext: () => void;
  last: boolean;
}) {
  const ls = m.levels[level]!;
  const best = bestIndex(ls);
  const triple = useMemo(
    () => answer?.count?.paths ?? shuffledTriple(countTriple(m, best, ls.mean, ls.pick3), m.seed),
    [answer, m, best, ls.mean, ls.pick3],
  );
  const right = triple.map((i) => tally(m, m.paths[i]).total);
  const [typed, setTyped] = useState(["", "", ""]);
  const values = typed.map((t) => (/^-?\d+$/.test(t.trim()) ? Number(t.trim()) : null));
  const ready = values.every((v) => v != null);

  const routes: MapRoute[] = triple.map((pi, k) => ({
    id: `count-${LETTERS[k]}`,
    coords: toCoords(m.paths[pi]),
    color: PICK_COLORS[k],
    width: 0.16,
    opacity: 0.9,
  }));
  if (answer && !triple.includes(best)) {
    routes.push({ id: "best", coords: toCoords(m.paths[best]), color: BEST, dashed: true });
  }

  return (
    <main className="pt-main">
      <section className="pt-map" aria-label="Act 1 map">
        <MapView rows={[]} graphs={graphOf(m)} currentIdx={0} routes={routes} legend={false} fitAll />
      </section>
      <aside className="pt-side">
        <RunState m={m} />
        <RuleCard />
        {!answer && (
          <div className="pt-card">
            <h2>Count each path</h2>
            <div className="pt-count-inputs">
              {triple.map((_pi, k) => (
                <label key={k} className="pt-count-input">
                  <span className="pt-swatch" style={{ background: PICK_COLORS[k] }} />
                  Path {LETTERS[k]}
                  <input
                    type="text"
                    inputMode="numeric"
                    autoComplete="off"
                    aria-label={`Path ${LETTERS[k]} points`}
                    value={typed[k]}
                    onChange={(e) => setTyped(typed.map((t, j) => (j === k ? e.target.value : t)))}
                  />
                </label>
              ))}
            </div>
            <button
              type="button"
              className="pt-primary"
              disabled={!ready}
              onClick={() =>
                ready &&
                onSubmit({ path: triple[0], count: { paths: [...triple], totals: values as number[], right } })
              }
            >
              Lock in
            </button>
          </div>
        )}
        {answer?.count && <CountFeedback m={m} level={level} count={answer.count} best={best} />}
        {answer && (
          <button type="button" className="pt-primary pt-next" onClick={onNext}>
            {last ? "Finish session" : "Next spot"}
          </button>
        )}
      </aside>
    </main>
  );
}

function RuleCard() {
  return (
    <div className="pt-card pt-rule">
      <p className="pt-label">The count</p>
      <p>
        Elite <b>+{POINTS.elite}</b> · Rest site <b>+{POINTS.rest}</b> · Shop <b>+{POINTS.shop}</b> · ? room{" "}
        <b>+{POINTS.unknown}</b> · Monster 0
      </p>
      <p>
        <b>−{EARLY_PENALTY}</b> for each elite on floor {EARLY_FLOOR} or earlier.
        <br />
        <b>−{CHAIN_PENALTY}</b> for each elite with no rest site since the elite before it.
      </p>
      <p className="pt-muted">
        Skip the treasure and the rest site before the boss: every path has them. Take the path with the highest count.
      </p>
    </div>
  );
}

function CountFeedback({ m, level, count, best }: {
  m: BankMap;
  level: LevelId;
  count: NonNullable<Answer["count"]>;
  best: number;
}) {
  const ls = m.levels[level]!;
  const nRight = count.totals.filter((t, k) => t === count.right[k]).length;
  const top = Math.max(...count.right);
  const tops = count.right.flatMap((t, k) => (t === top ? [k] : []));
  // The rule's pick among the three: the highest count; on a tie, the lowest
  // path index (as the rule was measured), never the better-scoring one.
  const pickK = tops.reduce((a, k) => (count.paths[k] < count.paths[a] ? k : a), tops[0]);
  const pick = count.paths[pickK];
  const v = countVerdict(ls, pick, best);
  const at = `At ${LEVEL_LABEL[level]} level`;
  const runs = v.fresh && ls.count ? ` over ${ls.count.n} fresh runs` : "";
  const margin = `±${(2 * v.se * 100).toFixed(1)}pp`;
  const by = `${(Math.abs(v.d) * 100).toFixed(1)} points`;
  const tie = tops.length > 1 ? ` (tied with ${tops.filter((k) => k !== pickK).map((k) => `path ${LETTERS[k]}`).join(" and ")})` : "";
  return (
    <div className={`pt-card pt-feedback ${nRight === 3 ? "pt-ok" : "pt-miss"}`} role="status">
      <h2>{nRight === 3 ? "✓ All three counts right" : `✗ ${nRight} of 3 counts right`}</h2>
      <ul className="pt-count-list">
        {count.paths.map((pi, k) => {
          const t = tally(m, m.paths[pi]);
          const ok = count.totals[k] === count.right[k];
          return (
            <li key={k}>
              <div className="pt-count-head">
                <span className="pt-swatch" style={{ background: PICK_COLORS[k] }} />
                <b>Path {LETTERS[k]}: {count.right[k]}</b>
                <span className={ok ? "pt-good" : "pt-bad"}>
                  {ok ? "✓" : `✗ you said ${count.totals[k]}`}
                </span>
                <span className="pt-muted pt-count-wr">
                  {pct(ls.mean[pi])} win chance{pi === best ? " · best plan" : ""}
                </span>
              </div>
              <p className="pt-muted">{breakdown(t).join(" · ") || "nothing that counts"}</p>
            </li>
          );
        })}
      </ul>
      <p>
        The count picks <b>path {LETTERS[pickK]}</b>{tie}.{" "}
        {v.kind === "best"
          ? `It's the best plan the simulator knows at ${LEVEL_LABEL[level]} level.`
          : v.kind === "tie"
            ? `${at} it ties the best plan${runs} (${pp(v.d)} ${margin}).`
            : v.kind === "close"
              ? `${at} it trails the best plan by ${by}${runs}, inside the margin of error (${margin}): a close call.`
              : `${at} it trails the best plan by ${by}${runs} (${margin}): one of the few maps where the count misses.`}
      </p>
      {!count.paths.includes(best) && (
        <p className="pt-muted">
          <span className="pt-swatch" style={{ background: BEST }} /> The dashed line is the best plan ({pct(ls.mean[best])},
          count {tally(m, m.paths[best]).total}).
        </p>
      )}
    </div>
  );
}
