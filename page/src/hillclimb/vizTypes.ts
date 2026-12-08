// The hill-climb charts' inputs. calls_detail and timeline stay local: the charts read them as
// finished calls, while api.gen.ts allows a call with no arm or finish time. item_scores, every
// item's scores, is experiment-results' own field.
import type { ArmDiff, ExperimentCard, ExperimentItemScores, ExperimentResults } from "../shared/types";

/** One model call of a step for an item and arm, once it finished. */
export interface VizCall {
  call_id: string;
  step: string;
  item: string;
  arm: string;
  /** "succeeded" or "failed". */
  status: string;
  attempt: number;
  duration_ms: number;
  finished_at: string;
}

/** How many calls had succeeded and failed by `at`, counted from the start of the run. */
export interface VizTimelinePoint {
  at: string;
  succeeded: number;
  failed: number;
}

/** One item's scores: each arm's judge scores on the primary metric, judge 1 first. */
export type VizItemScores = ExperimentItemScores;

export type VizResults = Omit<ExperimentResults, "calls_detail" | "timeline"> & {
  calls_detail?: VizCall[];
  timeline?: VizTimelinePoint[];
};

export const meanOf = (values: readonly number[]) => (values.length ? values.reduce((sum, value) => sum + value, 0) / values.length : Number.NaN);

/** Every item's scores when the result has them, else the most-disagreed items', and which. */
export function itemScoresOf(results: VizResults): { items: VizItemScores[]; every: boolean } {
  if (results.item_scores) return { items: results.item_scores, every: true };
  return { items: results.disagreements.map(({ item, source, scores }) => ({ item, source, scores })), every: false };
}

/** The base first, then every other arm in the comparison's order. */
export const armsOf = (base: string, arms: readonly ArmDiff[]) => [base, ...arms.map((arm) => arm.arm).filter((arm) => arm !== base)];

/** Running counts of succeeded and failed calls at each call's finish, oldest first. */
export function timelineFromCalls(calls: readonly VizCall[]): VizTimelinePoint[] {
  let succeeded = 0;
  let failed = 0;
  return [...calls]
    .sort((a, b) => Date.parse(a.finished_at) - Date.parse(b.finished_at))
    .map((call) => {
      if (call.status === "failed") failed++;
      else succeeded++;
      return { at: call.finished_at, succeeded, failed };
    });
}

/** The result's timeline, or one built from its calls when it has only those. */
export const timelineOf = (results: VizResults) => (results.timeline?.length ? results.timeline : timelineFromCalls(results.calls_detail ?? []));

/** One hill climb on the climb chart: its best arm against the base, and its place among the
 * climb's hill climbs, oldest first, which picks its color and number. */
export interface ClimbPoint {
  experiment_id: string;
  question: string;
  created_at: string;
  slot: number;
  arm: string;
  base: string;
  delta: number;
  lo: number;
  hi: number;
  clears: ArmDiff["clears"];
}

/** How many colors app-viz.css's categorical climb palette has. */
export const CLIMB_COLORS = 8;

/** The class that gives a hill climb its color in the climb palette, by its place in the climb; the
 * palette repeats after CLIMB_COLORS hill climbs. */
export const climbColor = (slot: number) => `m-climb-c${slot % CLIMB_COLORS}`;

/** The cards oldest first: the climb's order. */
export const oldestFirst = (cards: readonly ExperimentCard[]) => [...cards].sort((a, b) => Date.parse(a.created_at) - Date.parse(b.created_at));

const number = (text: string) => Number(text.replace("−", "-"));
// crates/eval/src/hillclimb.rs `verdict`: "labeled vs base: +0.15 (95% range −0.01 to +0.31), within noise".
const VERDICT_LINE = /^(.+?) vs (.+?): ([+−-][\d.]+) \(95% range ([+−-][\d.]+) to ([+−-][\d.]+)\), (beats|worse than|within noise)/;

/** Each arm in a card's verdict, since the experiments list carries no numbers of its own. */
export function verdictArms(verdict: string): Omit<ClimbPoint, "experiment_id" | "question" | "created_at" | "slot">[] {
  return verdict.split("\n").flatMap((line) => {
    const found = VERDICT_LINE.exec(line.trim());
    if (!found) return [];
    const [, arm, base, delta, lo, hi, state] = found;
    const clears: ArmDiff["clears"] = state === "beats" ? "up" : state === "worse than" ? "down" : "none";
    return [{ arm, base, delta: number(delta), lo: number(lo), hi: number(hi), clears }];
  });
}

/** A card's arm with the largest difference from the base, or null before it has a verdict. */
export function bestArm(card: ExperimentCard): ReturnType<typeof verdictArms>[number] | null {
  const arms = card.verdict ? verdictArms(card.verdict) : [];
  return arms.length ? arms.reduce((top, arm) => (arm.delta > top.delta ? arm : top)) : null;
}

/** Each hill climb with a verdict, oldest first, at its arm with the largest difference; its slot
 * counts every card, verdict or not, so a card keeps its color and number as the climb grows. */
export function climbPoints(cards: readonly ExperimentCard[]): ClimbPoint[] {
  return oldestFirst(cards).flatMap((card, slot) => {
    const best = bestArm(card);
    return best ? [{ experiment_id: card.experiment_id, question: card.question, created_at: card.created_at, slot, ...best }] : [];
  });
}

/** The best difference so far at each point, in the climb's order, as a sweep's best-so-far curve. */
export function bestSoFar(points: readonly ClimbPoint[]): number[] {
  let best = Number.NEGATIVE_INFINITY;
  return points.map((point) => {
    best = Math.max(best, point.delta);
    return best;
  });
}
