// Invented per-item scores and call times for the finished hill climbs in fixtures.ts, in the shapes
// vizTypes.ts gives experiment-results' newer fields: a clear win (labeled beats the base), a
// result within noise (checklist, with one failed judge call), and an arm worse than the base.
import { timelineFromCalls, type VizCall, type VizItemScores, type VizTimelinePoint } from "./vizTypes";

type Row = [item: string, source: string, scores: Record<string, number[]>];

const rows = (table: Row[]): VizItemScores[] => table.map(([item, source, scores]) => ({ item, source, scores }));

/** labeled +0.21 over the base's 3.00, terse −0.04; i04 and i07 are the judges' widest gaps. */
export const CLEAR_WIN_ITEMS = rows([
  ["i01", "github", { base: [3, 3], labeled: [4, 3], terse: [3, 3] }],
  ["i02", "github", { base: [2, 3], labeled: [3, 3], terse: [2, 2] }],
  ["i03", "github", { base: [4, 4], labeled: [4, 4], terse: [4, 4] }],
  ["i04", "slack", { base: [2, 5], labeled: [4, 4], terse: [3, 3] }],
  ["i05", "github", { base: [3, 2], labeled: [3, 3], terse: [3, 3] }],
  ["i06", "github", { base: [3, 4], labeled: [3, 4], terse: [3, 4] }],
  ["i07", "github", { base: [3, 3], labeled: [3, 5], terse: [2, 3] }],
  ["i08", "slack", { base: [2, 2], labeled: [2, 3], terse: [2, 2] }],
  ["i09", "slack", { base: [3, 3], labeled: [3, 3], terse: [3, 3] }],
  ["i10", "slack", { base: [4, 3], labeled: [3, 4], terse: [4, 4] }],
  ["i11", "slack", { base: [3, 3], labeled: [2, 3], terse: [3, 2] }],
  ["i12", "slack", { base: [2, 3], labeled: [2, 2], terse: [3, 3] }],
]);

/** checklist +0.11 over the base on the 9 items both have; n08's checklist judge call failed. */
export const NOISE_ITEMS = rows([
  ["n01", "github", { base: [3, 3], checklist: [3, 4] }],
  ["n02", "github", { base: [4, 4], checklist: [4, 3] }],
  ["n03", "github", { base: [2, 3], checklist: [3, 3] }],
  ["n04", "github", { base: [3, 3], checklist: [3, 3] }],
  ["n05", "github", { base: [4, 3], checklist: [3, 3] }],
  ["n06", "slack", { base: [2, 2], checklist: [2, 3] }],
  ["n07", "slack", { base: [3, 4], checklist: [4, 4] }],
  ["n08", "slack", { base: [3, 3] }],
  ["n09", "slack", { base: [5, 4], checklist: [4, 4] }],
  ["n10", "slack", { base: [2, 3], checklist: [3, 3] }],
]);

/** fewer −0.38 under the base's 3.13. */
export const WORSE_ITEMS = rows([
  ["o01", "github", { base: [3, 4], fewer: [3, 3] }],
  ["o02", "github", { base: [3, 3], fewer: [2, 3] }],
  ["o03", "github", { base: [4, 4], fewer: [4, 3] }],
  ["o04", "github", { base: [3, 3], fewer: [3, 3] }],
  ["o05", "slack", { base: [2, 3], fewer: [2, 2] }],
  ["o06", "slack", { base: [4, 3], fewer: [3, 3] }],
  ["o07", "slack", { base: [3, 3], fewer: [3, 2] }],
  ["o08", "slack", { base: [3, 2], fewer: [2, 3] }],
]);

/** The most-disagreed items as experiment-results picks them: any judge gap, widest first, five at most. */
export function disagreementsOf(items: readonly VizItemScores[]) {
  return items
    .map((row) => ({
      ...row,
      spread: Math.max(0, ...Object.values(row.scores).map((scores) => (scores.length > 1 ? Math.max(...scores) - Math.min(...scores) : 0))),
    }))
    .filter((row) => row.spread > 0)
    .sort((a, b) => b.spread - a.spread || a.item.localeCompare(b.item))
    .slice(0, 5)
    .map(({ item, source, spread, scores }) => ({ item, source, spread, scores }));
}

/** A fixed stream of numbers in [0, 1), so the invented call times repeat. */
function stream(seed: number) {
  let state = seed;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296;
  };
}

/** The calls a run makes four at a time from `start`: per item and arm a draft, then its judge
 * call once the draft is done. Drafts take 18–55 s with a rare stall, judge calls 7–22 s; the
 * calls named in `failing` fail after three tries, and a few others take two. */
function simulateCalls(start: string, items: readonly VizItemScores[], arms: readonly string[], seed: number, failing: readonly string[] = []): VizCall[] {
  const random = stream(seed);
  const began = Date.parse(start);
  const slots = [0, 0, 0, 0];
  const calls: VizCall[] = [];
  const take = (ready: number, took: number) => {
    const slot = slots.indexOf(Math.min(...slots));
    const from = Math.max(slots[slot], ready);
    slots[slot] = from + took;
    return from + took;
  };
  const add = (step: string, item: string, arm: string, took: number, done: number) => {
    const call_id = `${step}-${arm}-${item}`;
    const failed = failing.includes(call_id);
    calls.push({
      call_id,
      step,
      item,
      arm,
      status: failed ? "failed" : "succeeded",
      attempt: failed ? 3 : random() < 0.08 ? 2 : 1,
      duration_ms: took,
      finished_at: new Date(began + done).toISOString(),
    });
  };
  for (const { item } of items)
    for (const arm of arms) {
      const drafting = Math.round(18_000 + random() * 37_000 + (random() < 0.04 ? 45_000 : 0));
      const drafted = take(0, drafting);
      add("draft", item, arm, drafting, drafted);
      const judging = Math.round(7_000 + random() * 15_000);
      add("judge", item, arm, judging, take(drafted, judging));
    }
  return calls.sort((a, b) => Date.parse(a.finished_at) - Date.parse(b.finished_at));
}

export interface ClimbData {
  items: VizItemScores[];
  calls_detail: VizCall[];
  timeline: VizTimelinePoint[];
}

const climb = (items: VizItemScores[], calls: VizCall[]): ClimbData => ({ items, calls_detail: calls, timeline: timelineFromCalls(calls) });

export const CLEAR_WIN = climb(CLEAR_WIN_ITEMS, simulateCalls("2026-12-04T16:01:00Z", CLEAR_WIN_ITEMS, ["base", "labeled", "terse"], 7));
export const NOISE = climb(NOISE_ITEMS, simulateCalls("2026-12-04T14:01:00Z", NOISE_ITEMS, ["base", "checklist"], 11, ["judge-checklist-n08"]));
export const WORSE = climb(WORSE_ITEMS, simulateCalls("2026-12-04T13:01:00Z", WORSE_ITEMS, ["base", "fewer"], 23));
