import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import { plural, signed } from "../../format";
import type { ExperimentComparison } from "../../shared/types";
import { armsOf, meanOf, type VizItemScores } from "../vizTypes";
import { pressKeys, scale } from "solid-ditto/viz";
import { boxWidth, clearsWords, one } from "./common";

/** The widest the chart lays out, and the room the notes take beside the rows. */
const WIDTH = 640;
const NOTES = 188;
/** Narrower than this, the notes go under each row, on one line, and the labels' column narrows. */
const NARROW = 480;
const LEFT = 92;
const NARROW_LEFT = 64;
/** The room the notes take under a row in a narrow box, and the room a second line of them takes. */
const NOTES_UNDER = 20;
const NOTE_LINE = 16;
/**
 * About the widest an average character of the 12 px notes draws. The chart can't measure its text
 * before drawing it, so it estimates whether the mean and the difference fit on one line; a note of
 * wide letters (W, M) can run over the estimate, which would then need measuring the drawn text.
 */
const NOTE_CHAR = 7;
/** The room kept between the mean and the difference when they share a line. */
const NOTE_GAP = 12;
const DOT = 10;
const AXIS = 26;

interface Dot {
  item: string;
  score: number;
  bin: number;
  stack: number;
}

/**
 * Scores per arm, as a dotplot: one row per arm, the base first, each dot one item's mean judge
 * score, stacked where items share a half point. Each arm's mean is a tick, and under it a bar
 * shows its 95% range against the base, green when it beats the base, red when worse, gray within
 * noise, with those words at the row's end. The base's mean is a dashed line through every row. A
 * click on a dot picks that item in every row and says its scores; another click lets it go.
 * It lays out at its box's width, up to WIDTH (`boxWidth`); in a narrow box the notes move under
 * each row, the mean at the row's left edge and the difference ending where the axis ends, so a
 * long one grows leftward rather than past the box, or, when the two wouldn't fit on one line, the
 * difference on a line of its own under the mean.
 */
export function ScoreDistributions(props: { items: readonly VizItemScores[]; comparison: ExperimentComparison; every: boolean }) {
  const [picked, setPicked] = createSignal<string | null>(null);
  const { width, ref } = boxWidth(WIDTH);
  const narrow = () => width() < NARROW;
  const left = () => (narrow() ? NARROW_LEFT : LEFT);
  const right = () => width() - (narrow() ? 12 : NOTES);
  const base = () => props.comparison.base;
  const arms = () => armsOf(base(), props.comparison.arms);
  const scaled = createMemo(() => scale(1, 5, left(), right()));
  const x = (value: number) => scaled()(value);
  const baseMean = () => {
    const first = props.comparison.arms[0];
    return first ? first.mean - first.delta : meanOf(props.items.map((row) => meanOf(row.scores[base()] ?? [])).filter(Number.isFinite));
  };
  const rows = createMemo(() => {
    let top = 0;
    return arms().map((arm) => {
      const bins = new Map<number, Dot[]>();
      for (const row of props.items) {
        const score = meanOf(row.scores[arm] ?? []);
        if (!Number.isFinite(score)) continue;
        const bin = Math.round(score * 2) / 2;
        const stacked = bins.get(bin) ?? [];
        stacked.push({ item: row.item, score, bin, stack: stacked.length });
        bins.set(bin, stacked);
      }
      const tallest = Math.max(1, ...[...bins.values()].map((stacked) => stacked.length));
      const diff = props.comparison.arms.find((found) => found.arm === arm) ?? null;
      const mean = `mean ${(diff ? diff.mean : baseMean()).toFixed(2)}`;
      const words = diff ? clearsWords(diff.clears, base()) : null;
      const against = diff ? `${signed(diff.delta)} ${words!.words}` : "the base, dashed";
      // In a narrow box, the difference goes on a line of its own, under the mean, when the two
      // wouldn't fit side by side, as with a long base name in a box under ~200 px.
      const twoLines = narrow() && (mean.length + against.length) * NOTE_CHAR + NOTE_GAP > right();
      const under = narrow() ? NOTES_UNDER + (twoLines ? NOTE_LINE : 0) : 0;
      const height = Math.max(46, tallest * DOT + 36) + under;
      // Where the row's axis runs, above the room for its range and, in a narrow box, its notes.
      const floor = top + height - 22 - under;
      const placed = { arm, top, height, floor, dots: [...bins.values()].flat(), diff, mean, against, words, twoLines };
      top += height;
      return placed;
    });
  });
  const height = () => rows().reduce((sum, row) => sum + row.height, 0) + AXIS;
  const pickedRow = () => props.items.find((row) => row.item === picked()) ?? null;
  const pick = (item: string) => setPicked(picked() === item ? null : item);

  return (
    <div class="m-chart-body" ref={ref}>
      <svg class="m-viz" viewBox={`0 0 ${width()} ${height()}`} role="group" aria-label={`Each item's score per arm against ${base()}`}>
        <line class="m-viz-base" x1={x(baseMean())} x2={x(baseMean())} y1={4} y2={height() - AXIS} />
        <For each={rows()}>
          {(row) => {
            const floor = row.floor;
            // Read once: a new comparison makes new rows, and so new groups.
            const mean = untrack(() => (row.diff ? row.diff.mean : baseMean()));
            return (
              <g aria-label={`${row.arm}: ${plural(row.dots.length, "item")}`} data-arm={row.arm}>
                <text class="m-viz-label m-mono" x={0} y={floor - 4}>
                  {row.arm}
                </text>
                <line class="m-viz-axis" x1={left()} x2={right()} y1={floor} y2={floor} />
                <For each={row.dots}>
                  {(dot) => (
                    <circle
                      class={{ "m-viz-dot": true, "m-viz-picked": picked() === dot.item }}
                      cx={x(dot.bin)}
                      cy={floor - 6 - dot.stack * DOT}
                      r={4.2}
                      role="button"
                      tabindex={0}
                      aria-label={`${dot.item}: ${row.arm} ${one(dot.score)}`}
                      aria-pressed={picked() === dot.item ? "true" : "false"}
                      onClick={() => pick(dot.item)}
                      onKeyDown={pressKeys(() => pick(dot.item))}
                    />
                  )}
                </For>
                <line class="m-viz-mean" x1={x(mean)} x2={x(mean)} y1={row.top + 6} y2={floor + 4} />
                <Show when={row.diff}>
                  {(diff) => (
                    <line
                      class={`m-viz-range m-viz-${diff().clears}`}
                      data-range={`${diff().lo} ${diff().hi}`}
                      x1={x(baseMean() + diff().lo)}
                      x2={x(baseMean() + diff().hi)}
                      y1={floor + 9}
                      y2={floor + 9}
                    />
                  )}
                </Show>
                <text class="m-viz-note" x={narrow() ? 0 : right() + 14} y={narrow() ? floor + 28 : floor - 14}>
                  {row.mean}
                </text>
                <text
                  class={`m-viz-note ${row.words?.class ?? "m-quiet"}`}
                  x={narrow() && !row.twoLines ? right() : narrow() ? 0 : right() + 14}
                  y={narrow() ? floor + 28 + (row.twoLines ? NOTE_LINE : 0) : floor + 2}
                  text-anchor={narrow() && !row.twoLines ? "end" : "start"}
                >
                  {row.against}
                </text>
              </g>
            );
          }}
        </For>
        <For each={[1, 2, 3, 4, 5]}>
          {(tick) => (
            <text class="m-viz-tick" x={x(tick)} y={height() - 8} text-anchor="middle">
              {tick}
            </text>
          )}
        </For>
      </svg>
      <Show
        when={pickedRow()}
        fallback={
          <p class="m-quiet">
            Each dot is one item's mean judge score; the tick is the arm's mean and the bar under it its 95% range against {base()}. Click a dot to find
            that item in every row.
            <Show when={!props.every}> Only the {plural(props.items.length, "item")} the judges disagreed on most have dots: the result doesn't list every item's scores yet.</Show>
          </p>
        }
      >
        {(row) => (
          <p role="status">
            <span class="m-mono">{row().item}</span> · {row().source}:{" "}
            {arms()
              .map((arm) => `${arm} ${one(meanOf(row().scores[arm] ?? []))}`)
              .join(" · ")}
          </p>
        )}
      </Show>
    </div>
  );
}
