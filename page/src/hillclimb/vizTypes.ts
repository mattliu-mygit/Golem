// The hill-climb charts' inputs. calls_detail and timeline are fields experiment-results is
// gaining; item_scores is a field the page would need for every item's scores (today only the
// most-disagreed items carry them). They are local until api.gen.ts has them; then VizResults can
// become ExperimentResults.
import type { ArmDiff, ExperimentCard, ExperimentResults } from "../shared/types";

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
export interface VizItemScores {
  item: string;
  source: string;
  scores: Record<string, number[]>;
}

export type VizResults = Omit<ExperimentResults, "calls_detail" | "timeline" | "item_scores"> & {
  calls_detail?: VizCall[];
  timeline?: VizTimelinePoint[];
  item_scores?: VizItemScores[];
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

/** One hill climb on the climb chart: its best arm against the base. */
export interface ClimbPoint {
  experiment_id: string;
  question: string;
  created_at: string;
  arm: string;
  base: string;
  delta: number;
  lo: number;
  hi: number;
  clears: ArmDiff["clears"];
}

const number = (text: string) => Number(text.replace("−", "-"));
// crates/eval/src/hillclimb.rs `verdict`: "labeled vs base: +0.15 (95% range −0.01 to +0.31), within noise".
const VERDICT_LINE = /^(.+?) vs (.+?): ([+−-][\d.]+) \(95% range ([+−-][\d.]+) to ([+−-][\d.]+)\), (beats|worse than|within noise)/;

/** Each arm in a card's verdict, since the experiments list carries no numbers of its own. */
export function verdictArms(verdict: string): Omit<ClimbPoint, "experiment_id" | "question" | "created_at">[] {
  return verdict.split("\n").flatMap((line) => {
    const found = VERDICT_LINE.exec(line.trim());
    if (!found) return [];
    const [, arm, base, delta, lo, hi, state] = found;
    const clears: ArmDiff["clears"] = state === "beats" ? "up" : state === "worse than" ? "down" : "none";
    return [{ arm, base, delta: number(delta), lo: number(lo), hi: number(hi), clears }];
  });
}

/** Each hill climb with a verdict, oldest first, at its arm with the largest difference. */
export function climbPoints(cards: readonly ExperimentCard[]): ClimbPoint[] {
  return [...cards]
    .sort((a, b) => Date.parse(a.created_at) - Date.parse(b.created_at))
    .flatMap((card) => {
      const arms = card.verdict ? verdictArms(card.verdict) : [];
      if (!arms.length) return [];
      const best = arms.reduce((top, arm) => (arm.delta > top.delta ? arm : top));
      return [{ experiment_id: card.experiment_id, question: card.question, created_at: card.created_at, ...best }];
    });
}
