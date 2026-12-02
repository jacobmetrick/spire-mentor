/**
 * The pathing trainer: real act-1 maps right after Neow, with every path
 * scored offline by Instinct at three skill levels. The drills:
 *
 * - Pick: three paths are drawn; choose the best one.
 * - Draw: tap rooms from the first row to the boss; your plan is scored
 *   against every path of the map.
 * - Flowchart: find the max-elite path, call it "take it" or "too risky", and
 *   plan the bail (`FlowSpot.tsx`).
 * - Count it: score three paths with a points rule you can run in your head
 *   (`CountSpot.tsx`, `count.ts`).
 *
 * Feedback gives the win chance of your plan and of the best plan at your
 * level, the rank among all paths, and the rule tags that explain the gap.
 * Design: docs/superpowers/specs/2026-11-09-workbench-pathing-trainer-design.md
 */
import { useCallback, useEffect, useMemo, useState } from "react";
import MapView, { type MapRoute } from "../components/MapView";
import {
  bestIndex,
  coordKey,
  isCorrect,
  withinNoise,
  LEVEL_IDS,
  LEVEL_LABEL,
  nextRooms,
  ordinal,
  pathIndex,
  playable,
  pct,
  pp,
  validateBank,
  answerOk,
  graphOf,
  toCoords,
  type Bank,
  type BankMap,
  type LevelId,
} from "./bank";
import { FlowSpot } from "./FlowSpot";
import { CountSpot } from "./CountSpot";
import { LETTERS, PICK_COLORS } from "./labels";
import { BEST, RunState, YOU, type Answer, type Coord } from "./parts";
import { ruleTags } from "./tags";
import { drawSession, loadStored, saveStored, shuffledTriple, SESSION_LEN, type Mode, type Stored } from "./session";

export const BANK_URL = "pathing/bank-v1.json";

async function fetchBank(): Promise<Bank> {
  const base = (import.meta.env?.BASE_URL as string | undefined) ?? "/";
  const r = await fetch(`${base}${BANK_URL}`);
  if (!r.ok) throw new Error(`could not load the drill bank (${r.status})`);
  return validateBank(await r.json());
}


interface Session {
  level: LevelId;
  mode: Mode;
  order: number[];
  pos: number;
  answers: (Answer | null)[];
}


export interface PathingPageProps {
  /** Tests pass a fixture; the page fetches `public/pathing/bank-v1.json`. */
  loadBank?: () => Promise<Bank>;
  /** Tests pass a seeded generator for the session draw. */
  rng?: () => number;
}

export default function PathingPage({ loadBank = fetchBank, rng }: PathingPageProps) {
  const [bank, setBank] = useState<Bank | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [stored, setStored] = useState<Stored>(() => loadStored());
  const [session, setSession] = useState<Session | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  const [drawn, setDrawn] = useState<Coord[]>([]);

  useEffect(() => {
    let live = true;
    loadBank().then(
      (b) => live && setBank(b),
      (e: unknown) => live && setError(e instanceof Error ? e.message : String(e)),
    );
    return () => {
      live = false;
    };
  }, [loadBank]);

  const update = useCallback((s: Stored) => {
    setStored(s);
    saveStored(s);
  }, []);

  const start = useCallback(
    (level: LevelId, mode: Mode) => {
      if (!bank) return;
      const order = drawSession(bank, level, mode, stored.history, rng);
      setSession({ level, mode, order, pos: 0, answers: order.map(() => null) });
      setSelected(null);
      setDrawn([]);
    },
    [bank, stored.history, rng],
  );

  // A new session whenever the bank arrives or the level / mode changes.
  useEffect(() => {
    if (bank && (!session || session.level !== stored.level || session.mode !== stored.mode)) {
      start(stored.level, stored.mode);
    }
  }, [bank, stored.level, stored.mode, session, start]);

  if (error) return <div className="pt-page"><p className="pt-error" role="alert">{error}</p></div>;
  if (!bank || !session) return <div className="pt-page"><p className="pt-muted">Loading the drill bank…</p></div>;

  const { level, mode } = session;
  const done = session.pos >= session.order.length;
  const mi = done ? -1 : session.order[session.pos];
  const m = mi >= 0 ? bank.maps[mi] : null;
  const ls = m?.levels[level] ?? null;
  const answer = done ? null : session.answers[session.pos];
  const correctCount = session.answers.filter((a, k) => a && answerOk(bank.maps[session.order[k]].levels[level]!, mode, a)).length;
  const answeredCount = session.answers.filter(Boolean).length;

  const submit = (a: Answer) => {
    if (!m || !ls) return;
    const best = bestIndex(ls);
    const ok = answerOk(ls, mode, a);
    const tags = ok || mode === "flow" || mode === "count" ? [] : ruleTags(bank, m, ls, a.path, best).map((t) => t.key);
    const answers = [...session.answers];
    answers[session.pos] = a;
    setSession({ ...session, answers });
    update({ ...stored, history: [...stored.history, { seed: m.seed, level, mode, correct: ok, tags, t: Date.now() }] });
  };

  const next = () => {
    setSession({ ...session, pos: session.pos + 1 });
    setSelected(null);
    setDrawn([]);
  };

  return (
    <div className="pt-page">
      <header className="pt-head">
        <div className="pt-title">
          <h1>Pathing trainer</h1>
          <span className="pt-muted">
            Act 1 · {bank.character} A{bank.ascension} · {bank.game_version}
          </span>
        </div>
        <div className="pt-controls">
          <Segmented
            label="Level"
            value={level}
            options={LEVEL_IDS.map((id) => ({ id, label: LEVEL_LABEL[id], title: levelHint(bank, id) }))}
            onChange={(id) => update({ ...stored, level: id as LevelId })}
          />
          <Segmented
            label="Drill"
            value={mode}
            options={[
              { id: "pick", label: "Pick 1 of 3" },
              { id: "draw", label: "Draw a path" },
              { id: "flow", label: "Flowchart" },
              { id: "count", label: "Count it" },
            ]}
            onChange={(id) => update({ ...stored, mode: id as Mode })}
          />
          <span className="pt-progress" aria-live="polite">
            {done ? "Session done" : `Spot ${session.pos + 1} / ${session.order.length}`} · {correctCount}/{answeredCount} right
          </span>
        </div>
      </header>

      {session.order.length === 0 && (
        <p className="pt-muted">No maps in the bank for this level and drill yet. Try the other drill.</p>
      )}

      {done && session.order.length > 0 && (
        <SessionEnd
          bank={bank}
          session={session}
          onReview={(k) => setSession({ ...session, pos: k })}
          onRestart={() => start(level, mode)}
        />
      )}

      {m && ls && mode === "flow" && (
        <FlowSpot
          key={`${session.pos}-${m.seed}`}
          bank={bank}
          m={m}
          level={level}
          answer={answer}
          drawn={drawn}
          onDraw={setDrawn}
          onSubmit={submit}
          onNext={next}
          last={session.pos === session.order.length - 1}
        />
      )}

      {m && ls && mode === "count" && (
        <CountSpot
          key={`${session.pos}-${m.seed}`}
          m={m}
          level={level}
          answer={answer}
          onSubmit={submit}
          onNext={next}
          last={session.pos === session.order.length - 1}
        />
      )}

      {m && ls && mode !== "flow" && mode !== "count" && (
        <Spot
          key={`${session.pos}-${m.seed}`}
          bank={bank}
          m={m}
          level={level}
          mode={mode}
          answer={answer}
          selected={selected}
          drawn={drawn}
          onSelect={setSelected}
          onDraw={setDrawn}
          onSubmit={submit}
          onNext={next}
          last={session.pos === session.order.length - 1}
        />
      )}

      <ScoringNote bank={bank} />
    </div>
  );
}

/** What a level means, from the bank: the bot's combat noise and its win rate. */
function levelHint(bank: Bank, id: LevelId): string | undefined {
  const l = bank.levels.find((x) => x.id === id);
  if (!l) return undefined;
  const who = l.eps > 0 ? `Instinct with ${Math.round(l.eps * 100)}% random combat moves` : "Instinct as is";
  return l.wr != null ? `${who}: wins ${pct(l.wr)} of A${bank.ascension} runs` : who;
}

function Segmented({ label, value, options, onChange }: {
  label: string;
  value: string;
  options: { id: string; label: string; title?: string }[];
  onChange: (id: string) => void;
}) {
  return (
    <div className="pt-seg" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          key={o.id}
          type="button"
          role="radio"
          aria-checked={o.id === value}
          className={o.id === value ? "pt-seg-on" : undefined}
          title={o.title}
          onClick={() => onChange(o.id)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

function Spot({ bank, m, level, mode, answer, selected, drawn, onSelect, onDraw, onSubmit, onNext, last }: {
  bank: Bank;
  m: BankMap;
  level: LevelId;
  mode: Mode;
  answer: Answer | null;
  selected: number | null;
  drawn: Coord[];
  onSelect: (k: number | null) => void;
  onDraw: (c: Coord[]) => void;
  onSubmit: (a: Answer) => void;
  onNext: () => void;
  last: boolean;
}) {
  const ls = m.levels[level]!;
  const best = bestIndex(ls);
  const triple = useMemo(() => (ls.pick3 ? shuffledTriple(ls.pick3, m.seed) : null), [ls.pick3, m.seed]);
  const drawnIdx = mode === "draw" ? pathIndex(m, drawn) : -1;
  const next = mode === "draw" && !answer ? nextRooms(m, drawn) : undefined;

  const routes: MapRoute[] = [];
  if (mode === "pick" && triple) {
    // All three stay on the map after the answer, in their letter colours, so
    // the reveal list below reads straight off it. Yours (or the one you are
    // hovering before lock-in) is drawn last, on top, thick and opaque.
    const mineK = answer ? answer.letter : selected;
    const order = [0, 1, 2].filter((k) => k !== mineK);
    if (mineK != null) order.push(mineK);
    for (const k of order) {
      const isMine = k === mineK;
      routes.push({
        id: `pick-${LETTERS[k]}`,
        coords: toCoords(m.paths[triple[k]]),
        color: PICK_COLORS[k],
        width: isMine ? 0.26 : mineK == null ? 0.16 : 0.14,
        opacity: isMine || mineK == null ? 0.9 : 0.7,
        emphasis: isMine ? "selected" : undefined,
      });
    }
  }
  if (mode === "draw") {
    // Once answered, the answer's own path: reviewing a missed spot later
    // (the pencil line is cleared on "Next spot") still shows what you drew.
    const mine = answer ? m.paths[answer.path].map(([col, row]) => ({ col, row })) : drawn;
    if (mine.length) routes.push({ id: "you", coords: mine, color: YOU, width: 0.22 });
    if (answer && answer.path !== best) {
      routes.push({ id: "best", coords: toCoords(m.paths[best]), color: BEST, dashed: true });
    }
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
                  if (next.has(coordKey({ col, row }))) onDraw([...drawn, { col, row }]);
                }
              : undefined
          }
        />
      </section>
      <aside className="pt-side">
        <RunState m={m} />
        {!answer && mode === "pick" && triple && (
          <div className="pt-card">
            <h2>Which plan is best at {LEVEL_LABEL[level]} level?</h2>
            <div className="pt-pick">
              {triple.map((_pi, k) => (
                <button
                  key={k}
                  type="button"
                  className={`pt-pick-btn${selected === k ? " pt-pick-on" : ""}`}
                  style={{ borderColor: PICK_COLORS[k] }}
                  aria-pressed={selected === k}
                  onClick={() => onSelect(k)}
                >
                  <span className="pt-swatch" style={{ background: PICK_COLORS[k] }} />
                  Path {LETTERS[k]}
                </button>
              ))}
            </div>
            <button type="button" className="pt-primary" disabled={selected == null}
              onClick={() => selected != null && onSubmit({ path: triple[selected], letter: selected })}>
              Lock in
            </button>
          </div>
        )}
        {!answer && mode === "draw" && (
          <div className="pt-card">
            <h2>Draw your act-1 plan</h2>
            <p className="pt-muted">
              Tap a room in the first row, then each next room up to the boss. Plan for the whole act, including where
              you would rest if HP drops.
            </p>
            <div className="pt-row">
              <button type="button" disabled={!drawn.length} onClick={() => onDraw(drawn.slice(0, -1))}>Undo</button>
              <button type="button" disabled={!drawn.length} onClick={() => onDraw([])}>Clear</button>
              <button type="button" className="pt-primary" disabled={drawnIdx < 0} onClick={() => onSubmit({ path: drawnIdx })}>
                Score my plan
              </button>
            </div>
          </div>
        )}
        {answer && <Feedback bank={bank} m={m} level={level} mode={mode} answer={answer} triple={triple} />}
        {answer && (
          <button type="button" className="pt-primary pt-next" onClick={onNext}>
            {last ? "Finish session" : "Next spot"}
          </button>
        )}
      </aside>
    </main>
  );
}

function Feedback({ bank, m, level, mode, answer, triple }: {
  bank: Bank;
  m: BankMap;
  level: LevelId;
  mode: Mode;
  answer: Answer;
  triple: [number, number, number] | null;
}) {
  const ls = m.levels[level]!;
  const best = bestIndex(ls);
  const i = answer.path;
  const ok = isCorrect(ls, i);
  const tags = ok ? [] : ruleTags(bank, m, ls, i, best);
  const margin = `±${(2 * ls.se_best[i] * 100).toFixed(1)}pp`;
  return (
    <div className={`pt-card pt-feedback ${ok ? "pt-ok" : "pt-miss"}`} role="status">
      <h2>{ok ? (i === best ? "✓ The best plan" : "✓ As good as the best plan") : "✗ Not the best plan"}</h2>
      <table className="pt-table">
        <tbody>
          <tr>
            <th scope="row">Your plan</th>
            <td>{pct(ls.mean[i])} win chance</td>
            <td>{ordinal(ls.rank[i])} of {m.paths.length}</td>
          </tr>
          {i !== best && (
            <tr>
              <th scope="row">Best plan</th>
              <td>{pct(ls.mean[best])} win chance</td>
              <td>{pp(ls.d_best[i])} {margin}</td>
            </tr>
          )}
        </tbody>
      </table>
      {ok && i !== best && (
        <p className="pt-muted">
          {ls.d_best[i] > 0
            ? `Your plan even scored a little higher than the best plan's final round (${pp(ls.d_best[i])} ${margin}); they tie.`
            : `Within 3 points of the best plan (${pp(ls.d_best[i])} ${margin}); plans this close tie.`}
        </p>
      )}
      {!ok && withinNoise(ls, i) && (
        <p className="pt-muted">
          Close call: the gap is inside the simulation's margin of error ({margin}), so this plan may be about as good.
        </p>
      )}
      {tags.length > 0 && (
        <>
          <p className="pt-label">Why it trails the best plan:</p>
          <ul className="pt-tags">
            {tags.map((t) => (
              <li key={t.key}>{t.text}</li>
            ))}
          </ul>
        </>
      )}
      {!ok && tags.length === 0 && (
        <p className="pt-muted">The room counts match the best plan; the difference is the order and the exits.</p>
      )}
      {!tags.some((t) => t.key === "exits") && (ls.bail[i] > 0 || ls.bail[best] > 0) && (
        <p className="pt-muted">
          Your plan bailed out toward a rest site in {pct(ls.bail[i])} of the rollouts
          {i !== best ? <>, the best plan in {pct(ls.bail[best])}</> : null} (HP under half with an elite ahead before
          the next rest).
        </p>
      )}
      {mode === "pick" && triple && (
        <ul className="pt-reveal">
          {triple.map((pi, k) => (
            <li key={k}>
              <span className="pt-swatch" style={{ background: PICK_COLORS[k] }} /> Path {LETTERS[k]}: {pct(ls.mean[pi])}
              {pi === best ? " · best" : ""}
              {answer?.letter === k ? " · your pick" : ""}
            </li>
          ))}
        </ul>
      )}
      {mode === "draw" && i !== best && (
        <p className="pt-muted">
          <span className="pt-swatch" style={{ background: BEST }} /> The dashed line is the best plan.
        </p>
      )}
    </div>
  );
}

function SessionEnd({ bank, session, onReview, onRestart }: {
  bank: Bank;
  session: Session;
  onReview: (k: number) => void;
  onRestart: () => void;
}) {
  const res = session.order.map((mi, k) => {
    const a = session.answers[k];
    const ls = bank.maps[mi].levels[session.level]!;
    return { k, mi, ok: !!a && answerOk(ls, session.mode, a) };
  });
  const right = res.filter((r) => r.ok).length;
  return (
    <section className="pt-card pt-end" aria-label="Session result">
      <h2>
        {right} of {res.length} right at {LEVEL_LABEL[session.level]} level
      </h2>
      {res.some((r) => !r.ok) && (
        <>
          <p className="pt-label">Review the ones you missed:</p>
          <ul className="pt-row pt-wrap">
            {res
              .filter((r) => !r.ok)
              .map((r) => (
                <li key={r.k}>
                  <button type="button" onClick={() => onReview(r.k)}>Spot {r.k + 1}</button>
                </li>
              ))}
          </ul>
        </>
      )}
      <button type="button" className="pt-primary" onClick={onRestart}>
        New session ({Math.min(SESSION_LEN, playable(bank, session.level, session.mode).length)} spots)
      </button>
    </section>
  );
}

function ScoringNote({ bank }: { bank: Bank }) {
  return (
    <footer className="pt-note">
      <details>
        <summary>How this is scored</summary>
        <p>
          Every act-1 path of each map was played many times by Instinct, the workbench's no-search Ironclad bot
          (checkpoint {bank.checkpoint}), at A{bank.ascension} on {bank.game_version}. Each rollout re-deals the hidden
          rooms, and every path of a map plays the same re-deals, so the comparison is fair. A plan follows its line
          through act 1, with one fixed rule: below half HP, with an elite coming before the next rest site, it heads
          for the nearest rest site. Rollouts stop at the start of act 2. A death in act 1 scores zero; otherwise the
          rollout scores the bot's own estimate of its win chance there, calibrated against full runs at that level.
        </p>
        <p>
          The levels are the same bot with random combat moves mixed in:
          {bank.levels.map((l) => ` ${LEVEL_LABEL[l.id]} ${Math.round(l.eps * 100)}%${l.wr != null ? ` (wins ${pct(l.wr)})` : ""}`).join(",")}.
          A weaker fighter needs safer plans, so the best plan can differ by level.
        </p>
        <p>
          The best plan is the plan with the highest score after a second, longer round of rollouts on the most
          promising plans. Its score comes from a third round of fresh rollouts, so picking it out of many noisy
          estimates does not inflate it. A plan within 3 percentage points of the best counts as right. Every gap comes with its margin of error
          (two standard errors); a miss inside it is marked as a close call. These are simulations of a bot, not
          ground truth.
        </p>
        <p>
          Flowchart drill: <i>take it</i> is right when the max-elite path gets within 3 points of the best plan,
          either played straight through or with the bail to a rest site when HP drops below half; <i>too risky</i>{" "}
          when it trails by more even with the bail. Both versions play fresh rollouts paired with the best plan. When
          the numbers sit within one standard error of that line, either call counts. Only the call is scored. The
          bail step marks the rooms where the bail can turn off: an elite comes before the path's next rest site, and
          another exit leads to one. On the chart, safety is the share of rollouts that survive act 1 and value is
          the average score of those that do; the win chance is their product.
        </p>
        <p>
          Count it: the count is a rule found by searching whole-number room points on half the maps and checking it
          on the other half. On fresh rollouts of all maps and levels, the path with the highest count wins as often
          as the best plan (within a third of a point on average), though not on every map. The reveal compares the
          count's pick with the best plan on 96 fresh rollouts that played both; a gap inside the margin of error is
          a close call. A spot is right when all three counts are right.
        </p>
        <p>
          Checked against full runs, this score ranks plans at least as well as playing every run to the end. It does
          understate act-1 elites a little (about 1.5 percentage points per elite at Pro): what an elite's relic pays
          later is not all visible at the start of act 2. When two plans are close, the one with more elites is
          usually the slightly better one.
        </p>
      </details>
    </footer>
  );
}
