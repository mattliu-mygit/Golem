// What the hill-climb charts share: scales, number words, and the one color mapping. Green beats
// the base, red is worse than the base or failed, everything else is neutral; each color sits
// beside its word.
import type { ArmDiff } from "../../shared/types";

/** Maps [d0, d1] onto [r0, r1]. */
export const scale = (d0: number, d1: number, r0: number, r1: number) => (value: number) => r0 + ((value - d0) / (d1 - d0 || 1)) * (r1 - r0);

/** A step of 1, 2, or 5 × 10ⁿ that splits span into about count parts. */
export function niceStep(span: number, count: number): number {
  const raw = span / Math.max(1, count) || 1;
  const power = 10 ** Math.floor(Math.log10(raw));
  const unit = raw / power;
  return (unit <= 1 ? 1 : unit <= 2 ? 2 : unit <= 5 ? 5 : 10) * power;
}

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

/** Enter or Space on a focused SVG mark acts as its click, as on a button. */
export const pressKeys = (act: () => void) => (event: KeyboardEvent) => {
  if (event.key !== "Enter" && event.key !== " ") return;
  event.preventDefault();
  act();
};
