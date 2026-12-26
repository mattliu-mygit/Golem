// What the hill-climb charts share beyond solid-ditto/viz's scale, niceStep, and pressKeys: the
// width they lay out at, number words, and the one color mapping. Green beats the base, red is
// worse than the base or failed, everything else is neutral; each color sits beside its word.
import { createEffect, createSignal, type Accessor } from "solid-js";
import type { ArmDiff } from "../../shared/types";

/**
 * The width a chart lays out at: its box's, measured, up to `widest`, and `widest` until it is
 * measured (or where ResizeObserver is missing). A chart draws at this width rather than scaling a
 * fixed drawing, so its text stays 12 px in a narrow plugin pane. Give `ref` to the chart's box; a
 * box drawn again, as under a Show, is watched in place of the one before, and the watch ends with
 * the chart (Solid allows no cleanup in a ref callback, so a box that goes stays watched till then).
 */
export function boxWidth(widest: number): { width: Accessor<number>; box: Accessor<HTMLElement | null>; ref: (box: HTMLElement) => void } {
  const [width, setWidth] = createSignal(widest);
  const [box, setBox] = createSignal<HTMLElement | null>(null);
  createEffect(box, (element) => {
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      const seen = Math.round(entries[0]?.contentRect.width ?? 0);
      if (seen > 0) setWidth(Math.min(widest, seen));
    });
    observer.observe(element);
    return () => observer.disconnect();
  });
  return { width, box, ref: (element) => setBox(element) };
}

/**
 * How wide a text draws in a chart's 12 px notes (`.m-viz`'s size) in `box`'s font, measured on a
 * canvas before the chart draws it. Where nothing can measure (a box not yet on the page, whose font
 * isn't known, or jsdom, which has no OffscreenCanvas), it estimates `perChar` pixels a character,
 * which text of wide letters (W, M) can run over. The chart lays out again once its box is measured
 * (`boxWidth`), by which time the box is on the page.
 */
export function noteWidths(box: HTMLElement | null, perChar: number): (text: string) => number {
  const context = box?.isConnected && typeof OffscreenCanvas !== "undefined" ? new OffscreenCanvas(1, 1).getContext("2d") : null;
  if (!context) return (text) => text.length * perChar;
  context.font = `12px ${getComputedStyle(box!).fontFamily}`;
  return (text) => context.measureText(text).width;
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
