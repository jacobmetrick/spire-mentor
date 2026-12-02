/**
 * The flowchart drill: a coach's routine for act-1 pathing, turned into
 * graded steps (Panacea, Discord 2026-11-09).
 *
 * 1. Find the max-elite path: draw any path with the most elites the map has.
 * 2. Call the best-scoring max-elite path at your level: take it, or too
 *    risky. "Take it" covers both safe (fine without ever bailing) and
 *    bail-able (fine with the bail): with the bail always in mind, they lead
 *    to the same move.
 * 3. After "take it": plan the bail. Tap the room you'd turn off from toward
 *    a rest site if HP drops, or say there's no way out.
 * 4. Reveal: the simulator's call with its numbers, the rooms the bail can
 *    leave from and where the simulator's bails did, and every shortlisted
 *    plan on a safety-versus-value chart.
 *
 * The call comes from stage F of the bank (`pathing_bank.flow_entry`): fresh
 * re-deals of the best plan and the max-elite path, with and without the bail
 * rule, paired against the best plan. Only the call is scored.
 */
import { useState } from "react";
import MapView, { type MapRoute } from "../components/MapView";
import {
  bailOk,
  callOk,
  coordKey,
  feature,
  graphOf,
  LEVEL_LABEL,
  nextRooms,
  pathIndex,
  pct,
  pp,
  TIE,
  toCoords,
  type Bank,
  type BankMap,
  type Call,
  type FlowEntry,
  type LevelId,
  type LevelScores,
  type Verdict,
} from "./bank";
import { BEST, MAXE, RunState, YOU, type Answer, type Coord } from "./parts";

const CALL_LABEL: Record<Call, string> = { take: "Take it", skip: "Too risky" };

const CALL_HINT: Record<Call, string> = {
  take: "Worth it, with the bail in mind if HP drops.",
  skip: "Even with an escape it's worse than a safer path.",
};

const VERDICT_LABEL: Record<Verdict, string> = {
  safe: "Take it: safe even without bailing",
  bailable: "Take it, but only with the bail",
  risky: "Too risky",
};

const EXIT = "var(--pt-exit)";

export function FlowSpot({ bank, m, level, answer, drawn, onDraw, onSubmit, onNext, last }: {
  bank: Bank;
  m: BankMap;
  level: LevelId;
  answer: Answer | null;
  drawn: Coord[];
  onDraw: (c: Coord[]) => void;
  onSubmit: (a: Answer) => void;
  onNext: () => void;
  last: boolean;
}) {
  const ls = m.levels[level]!;
  const flow = ls.flow!;
  // Step 1's confirmed path and step 2's call; an answered spot (review) already has them.
  const [found, setFound] = useState<number | null>(null);
  const [call, setCall] = useState<Call | null>(null);
  const [planning, setPlanning] = useState(false);
  const [bail, setBail] = useState<Coord | null>(null);
  const foundIdx = answer ? answer.path : found;
  const step = answer ? "reveal" : foundIdx == null ? "find" : planning ? "bail" : "call";
  const drawnIdx = pathIndex(m, drawn);
  const purple = toCoords(m.paths[flow.maxe]);
  const next =
    step === "find"
      ? nextRooms(m, drawn)
      : step === "bail"
        ? new Set(purple.slice(0, -1).map(coordKey))
        : undefined;

  const routes: MapRoute[] = [];
  if (step === "find") {
    if (drawn.length) routes.push({ id: "you", coords: drawn, color: YOU, width: 0.22 });
  } else {
    if (foundIdx != null && foundIdx !== flow.maxe) {
      routes.push({ id: "you", coords: toCoords(m.paths[foundIdx]), color: YOU, width: 0.12, opacity: 0.55 });
    }
    if (step === "reveal" && flow.best !== flow.maxe) {
      routes.push({ id: "best", coords: toCoords(m.paths[flow.best]), color: BEST, dashed: true });
    }
    routes.push({ id: "maxe", coords: purple, color: MAXE, width: 0.24, emphasis: "selected" });
    if (step === "reveal" && answer?.call === "take") {
      (flow.exits ?? []).forEach(([col, row]) =>
        routes.push({ id: `exit${col},${row}`, coords: [{ col, row }], color: EXIT, width: 0.3, ring: true }),
      );
    }
    const mine = step === "bail" ? bail : answer?.bail;
    if (mine) routes.push({ id: "bail", coords: [mine], color: YOU, width: 0.2, ring: true, opacity: 1 });
  }

  return (
    <main className="pt-main">
      <section className="pt-map" aria-label="Act 1 map">
        <MapView
          rows={[]}
          graphs={graphOf(m)}
          currentIdx={0}
          routes={routes}
          legend={false}
          fitAll
          selectable={next}
          onSelect={
            next
              ? (col, row) => {
                  if (!next.has(coordKey({ col, row }))) return;
                  if (step === "find") onDraw([...drawn, { col, row }]);
                  else setBail({ col, row });
                }
              : undefined
          }
        />
      </section>
      <aside className="pt-side">
        <RunState m={m} />
        {step === "find" && (
          <div className="pt-card">
            <p className="pt-label">Step 1</p>
            <h2>Find the max-elite path</h2>
            <p className="pt-muted">
              Draw a path through as many elites as this map allows: tap a room in the first row, then each next room
              up to the boss.
            </p>
            <div className="pt-row">
              <button type="button" disabled={!drawn.length} onClick={() => onDraw(drawn.slice(0, -1))}>Undo</button>
              <button type="button" disabled={!drawn.length} onClick={() => onDraw([])}>Clear</button>
              <button type="button" className="pt-primary" disabled={drawnIdx < 0} onClick={() => setFound(drawnIdx)}>
                That's the max
              </button>
            </div>
          </div>
        )}
        {step !== "find" && foundIdx != null && <FindResult bank={bank} m={m} flow={flow} found={foundIdx} />}
        {step === "call" && (
          <div className="pt-card">
            <p className="pt-label">Step 2</p>
            <h2>Take the purple path at {LEVEL_LABEL[level]} level?</h2>
            <div className="pt-pick" role="radiogroup" aria-label="Your call">
              {(["take", "skip"] as Call[]).map((c) => (
                <button
                  key={c}
                  type="button"
                  role="radio"
                  aria-checked={call === c}
                  className={`pt-pick-btn pt-verdict${call === c ? " pt-pick-on" : ""}`}
                  onClick={() => setCall(c)}
                >
                  <b>{CALL_LABEL[c]}</b>
                  <span className="pt-muted">{CALL_HINT[c]}</span>
                </button>
              ))}
            </div>
            <button
              type="button"
              className="pt-primary"
              disabled={call == null}
              onClick={() => {
                if (call === "take" && flow.exits) setPlanning(true);
                else if (call && foundIdx != null) onSubmit({ path: foundIdx, call });
              }}
            >
              {call === "take" && flow.exits ? "Next: plan the bail" : "Lock in"}
            </button>
          </div>
        )}
        {step === "bail" && (
          <div className="pt-card">
            <p className="pt-label">Step 3</p>
            <h2>Plan the bail</h2>
            <p className="pt-muted">
              Say your HP drops below half with an elite ahead. Tap the room on the purple path where you'd turn off
              toward a rest site instead.
            </p>
            <div className="pt-row">
              <button type="button" onClick={() => foundIdx != null && onSubmit({ path: foundIdx, call: "take", bail: null })}>
                There's no way out
              </button>
              <button
                type="button"
                className="pt-primary"
                disabled={bail == null}
                onClick={() => foundIdx != null && onSubmit({ path: foundIdx, call: "take", bail })}
              >
                Lock in
              </button>
            </div>
          </div>
        )}
        {answer?.call && <FlowFeedback m={m} ls={ls} flow={flow} call={answer.call} />}
        {answer?.call === "take" && answer.bail !== undefined && <BailFeedback m={m} flow={flow} bail={answer.bail} />}
        {answer && (
          <button type="button" className="pt-primary pt-next" onClick={onNext}>
            {last ? "Finish session" : "Next spot"}
          </button>
        )}
      </aside>
    </main>
  );
}

const ROOM_NAME: Record<string, string> = {
  Monster: "monster",
  Elite: "elite",
  RestSite: "rest site",
  Shop: "shop",
  Unknown: "unknown room",
  Treasure: "treasure",
};

function roomName(m: BankMap, c: { col: number; row: number }): string {
  for (const r of m.map.rows ?? []) {
    for (const n of r) if (n.col === c.col && n.row === c.row) return n.type ? (ROOM_NAME[n.type] ?? n.type) : "room";
  }
  return "room";
}

function BailFeedback({ m, flow, bail }: { m: BankMap; flow: FlowEntry; bail: Coord | null }) {
  const ok = bailOk(flow, bail);
  if (ok == null) return null;
  const exits = flow.exits ?? [];
  const top = [...(flow.bail_at ?? [])].sort((a, b) => b[2] - a[2])[0];
  const rate = flow.arms.maxe_on.bail;
  let text: string;
  if (bail == null) {
    text = ok
      ? "Right: no room on the purple path offers a turn-off to a rest site before an elite."
      : `There is a way out: ${exits.length === 1 ? "one room" : `${exits.length} rooms`} on the purple path can turn off toward a rest site before the next elite.`;
  } else if (ok) {
    text = `Yes: from that ${roomName(m, bail)} another exit leads to a rest site, and an elite is ahead on the purple path before its next rest site.`;
  } else {
    text = `Not from that ${roomName(m, bail)}: either no other exit reaches a rest site, or the purple path reaches a rest site before its next elite anyway.`;
  }
  return (
    <div className={`pt-card pt-step ${ok ? "pt-ok" : "pt-miss"}`}>
      <p>
        {ok ? "✓" : "✗"} {text}
      </p>
      {exits.length > 0 && (
        <p className="pt-muted">
          <span className="pt-swatch" style={{ background: EXIT }} /> Green rooms are where you can turn off.{" "}
          The simulator bailed in {pct(rate)} of runs
          {top ? `, most often from the ${roomName(m, { col: top[0], row: top[1] })} on row ${top[1] + 1} (${pct(top[2])} of runs)` : ""}.
        </p>
      )}
      <p className="pt-muted">Not scored: the session score counts the call in step 2.</p>
    </div>
  );
}

function FindResult({ bank, m, flow, found }: { bank: Bank; m: BankMap; flow: FlowEntry; found: number }) {
  const n = feature(bank, m, found, "elites");
  const ok = n === flow.elites;
  const same = found === flow.maxe;
  return (
    <div className={`pt-card pt-step ${ok ? "pt-ok" : "pt-miss"}`}>
      <p>
        {ok ? "✓" : "✗"} Your path has {n} elite{n === 1 ? "" : "s"}
        {ok ? `, the most on this map.` : `; this map allows ${flow.elites}.`}
      </p>
      <p className="pt-muted">
        {same
          ? "It's also the best-scoring max-elite path, drawn in purple."
          : `The purple line is the best-scoring path with ${flow.elites} elites; the call is about that one.`}
      </p>
    </div>
  );
}

function FlowFeedback({ m, ls, flow, call }: { m: BankMap; ls: LevelScores; flow: FlowEntry; call: Call }) {
  const grade = callOk(flow, call);
  const a = flow.arms;
  const margin = (se: number) => `±${(2 * se * 100).toFixed(1)}pp`;
  const head = grade === "right" ? "✓ Right call" : grade === "close" ? "≈ Close call" : "✗ Not quite";
  return (
    <div className={`pt-card pt-feedback ${grade === "wrong" ? "pt-miss" : "pt-ok"}`} role="status">
      <h2>{head}</h2>
      <p>
        The simulator says: <b>{VERDICT_LABEL[flow.verdict]}</b>
        {grade !== "right" && <> (you said “{CALL_LABEL[call]}”)</>}.
      </p>
      <table className="pt-table">
        <tbody>
          <tr>
            <th scope="row">{flow.maxe === flow.best ? "Best plan = purple" : "Best plan"}</th>
            <td>{pct(a.best_on.mean)}</td>
            <td />
          </tr>
          <tr>
            <th scope="row">Purple, never bailing</th>
            <td>{pct(a.maxe_off.mean)}</td>
            <td>{pp(flow.d_off)} {margin(flow.se_off)}</td>
          </tr>
          {flow.maxe !== flow.best && <tr>
            <th scope="row">Purple, with the bail</th>
            <td>{pct(a.maxe_on.mean)}</td>
            <td>{pp(flow.d_on)} {margin(flow.se_on)}</td>
          </tr>}
        </tbody>
      </table>
      <p className="pt-muted">{explain(flow)}</p>
      {grade === "close" && (
        <p className="pt-muted">
          The numbers are within the simulation's margin of error of the line between the two calls, so yours counts.
        </p>
      )}
      {flow.maxe === flow.best && <p className="pt-muted">Here the max-elite path is the best plan itself.</p>}
      <FlowChart m={m} ls={ls} flow={flow} />
      {flow.best !== flow.maxe && (
        <p className="pt-muted">
          <span className="pt-swatch" style={{ background: BEST }} /> The dashed line is the best plan.
        </p>
      )}
    </div>
  );
}

/** A gap as unsigned points: -0.123 -> "12.3 points". */
const points = (d: number): string => `${Math.abs(Math.round(d * 1000) / 10).toFixed(1)} points`;

function explain(f: FlowEntry): string {
  const tie = Math.round(TIE * 100);
  const bails = `It bails out in ${pct(f.arms.maxe_on.bail)} of runs (below half HP with an elite ahead before the next rest site).`;
  if (f.verdict === "safe") {
    return `Even played straight through, without ever bailing, it is within ${tie} points of the best plan. ${bails}`;
  }
  if (f.verdict === "bailable") {
    return `Played straight through it trails the best plan by ${points(f.d_off)}. With the escape to a rest site when HP drops, it is within ${tie} points. ${bails}`;
  }
  return `Even with the escape to a rest site it trails the best plan by ${points(f.d_on)}. ${bails}`;
}

/**
 * Safety (share of runs that survive act 1) against value (the score of the
 * runs that survive) for every shortlisted plan. A plan's win chance is the
 * product, so the curve through the best plan marks "as good as the best".
 * The max-elite path shows twice: never bailing (hollow) and with the bail
 * (filled), joined by an arrow: what the escape buys.
 */
export function FlowChart({ m, ls, flow }: { m: BankMap; ls: LevelScores; flow: FlowEntry }) {
  const pts: { i: number; x: number; y: number }[] = [];
  m.paths.forEach((_p, i) => {
    const x = ls.surv?.[i];
    const y = ls.up?.[i];
    if (x != null && y != null) pts.push({ i, x, y });
  });
  const off = flow.arms.maxe_off;
  const on = flow.arms.maxe_on;
  const best = flow.arms.best_on;
  const xs = [...pts.map((p) => p.x), off.surv, on.surv, best.surv];
  const ys = [...pts.map((p) => p.y), off.up ?? 0, on.up ?? 0, best.up ?? 0];
  const x0 = Math.max(0, Math.min(...xs) - 0.05);
  const y0 = Math.max(0, Math.min(...ys) - 0.03);
  const y1 = Math.min(1, Math.max(...ys) + 0.03);
  const W = 300;
  const H = 210;
  const L = 40;
  const B = 34;
  const R = 18; // room for the last x tick label
  const sx = (x: number) => L + ((x - x0) / (1 - x0 || 1)) * (W - L - R);
  const sy = (y: number) => H - B - ((y - y0) / (y1 - y0 || 1)) * (H - B - 8);
  const k = best.mean;
  const curve: string[] = [];
  for (let t = 0; t <= 40; t++) {
    const x = x0 + ((1 - x0) * t) / 40;
    const y = k / Math.max(x, 1e-6);
    if (y >= y0 && y <= y1) curve.push(`${curve.length ? "L" : "M"}${sx(x).toFixed(1)},${sy(y).toFixed(1)}`);
  }
  const ticks = (a: number, b: number) => {
    const step = b - a > 0.3 ? 0.1 : 0.05;
    const out: number[] = [];
    for (let v = Math.ceil(a / step) * step; v <= b + 1e-9; v += step) out.push(Math.round(v * 100) / 100);
    return out;
  };
  const label = `Safety against value. Best plan ${pct(best.surv)} survive, ${best.up != null ? pct(best.up) : "?"} value. Purple never bailing ${pct(off.surv)} survive; with the bail ${pct(on.surv)}.`;
  return (
    <figure className="pt-chart">
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={label}>
        {ticks(x0, 1).map((v) => (
          <g key={`x${v}`}>
            <line x1={sx(v)} x2={sx(v)} y1={8} y2={H - B} className="pt-grid" />
            <text x={sx(v)} y={H - B + 13} textAnchor="middle" className="pt-tick">{Math.round(v * 100)}%</text>
          </g>
        ))}
        {ticks(y0, y1).map((v) => (
          <g key={`y${v}`}>
            <line x1={L} x2={W - R} y1={sy(v)} y2={sy(v)} className="pt-grid" />
            <text x={L - 4} y={sy(v) + 3} textAnchor="end" className="pt-tick">{Math.round(v * 100)}%</text>
          </g>
        ))}
        <text x={(L + W) / 2} y={H - 4} textAnchor="middle" className="pt-axis">Safety: survives act 1 →</text>
        <text x={10} y={(H - B) / 2} textAnchor="middle" className="pt-axis" transform={`rotate(-90 10 ${(H - B) / 2})`}>
          Value when it survives →
        </text>
        {curve.length > 1 && <path d={curve.join("")} className="pt-iso" />}
        {pts.map((p) => (
          <circle key={p.i} cx={sx(p.x)} cy={sy(p.y)} r={3} className="pt-dot" />
        ))}
        {off.up != null && on.up != null && (
          <line x1={sx(off.surv)} y1={sy(off.up)} x2={sx(on.surv)} y2={sy(on.up)} className="pt-arrow" markerEnd="url(#pt-head)" />
        )}
        <defs>
          <marker id="pt-head" viewBox="0 0 6 6" refX="5" refY="3" markerWidth="6" markerHeight="6" orient="auto">
            <path d="M0,0 L6,3 L0,6 z" fill="var(--pt-maxe)" />
          </marker>
        </defs>
        {best.up != null && <circle cx={sx(best.surv)} cy={sy(best.up)} r={5.5} className="pt-dot-best" />}
        {off.up != null && <circle cx={sx(off.surv)} cy={sy(off.up)} r={5} className="pt-dot-off" />}
        {on.up != null && <circle cx={sx(on.surv)} cy={sy(on.up)} r={5} className="pt-dot-on" />}
      </svg>
      <figcaption className="pt-muted">
        <span className="pt-key pt-key-best" /> best plan · <span className="pt-key pt-key-off" /> purple, never bailing ·{" "}
        <span className="pt-key pt-key-on" /> purple, with the bail · grey: other plans. Plans on the curve win as often
        as the best plan.
      </figcaption>
    </figure>
  );
}
