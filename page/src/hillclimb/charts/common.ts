// What the hill-climb charts share beyond solid-ditto/viz's scale, niceStep, and pressKeys: number
// words and the one color mapping. Green beats the base, red is worse than the base or failed,
// everything else is neutral; each color sits beside its word.
import type { ArmDiff } from "../../shared/types";

export function median(values: readonly number[]): number {
  if (!values.length) return Number.NaN;
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

/** "18 s", or "2.5 min" from a minute on. */
export const seconds = (ms: number) => (ms < 60_000 ? `${Math.round(ms / 1000)} s` : `${(ms / 60_000).toFixed(1)} min`);

/** "3.5", or "—" for no score. */
export const one = (value: number) => (Number.isFinite(value) ? value.toFixed(1) : "—");

/** An arm's words and color against the base: green beats it, red worse, else neutral. */
export function clearsWords(clears: ArmDiff["clears"], base: string): { words: string; class: string } {
  if (clears === "up") return { words: `beats ${base}`, class: "m-good" };
  if (clears === "down") return { words: `worse than ${base}`, class: "m-failed" };
  return { words: "within noise", class: "m-quiet" };
}
