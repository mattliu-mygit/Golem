import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import { signed } from "../../format";
import { plural } from "../../run/words";
import type { ExperimentComparison } from "../../shared/types";
import { armsOf, meanOf, type VizItemScores } from "../vizTypes";
import { clearsWords, one, pressKeys, scale } from "./common";

const WIDTH = 640;
const LEFT = 92;
const PLOT = 360;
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
 */
export function ScoreDistributions(props: { items: readonly VizItemScores[]; comparison: ExperimentComparison; every: boolean }) {
  const [picked, setPicked] = createSignal<string | null>(null);
  const base = () => props.comparison.base;
  const arms = () => armsOf(base(), props.comparison.arms);
  const x = scale(1, 5, LEFT, LEFT + PLOT);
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
      const height = Math.max(46, tallest * DOT + 36);
      const placed = { arm, top, height, dots: [...bins.values()].flat(), diff: props.comparison.arms.find((found) => found.arm === arm) ?? null };
      top += height;
      return placed;
    });
  });
  const height = () => rows().reduce((sum, row) => sum + row.height, 0) + AXIS;
  const pickedRow = () => props.items.find((row) => row.item === picked()) ?? null;
  const pick = (item: string) => setPicked(picked() === item ? null : item);

  return (
    <div class="m-chart-body">
      <svg class="m-viz" viewBox={`0 0 ${WIDTH} ${height()}`} role="group" aria-label={`Each item's score per arm against ${base()}`}>
        <line class="m-viz-base" x1={x(baseMean())} x2={x(baseMean())} y1={4} y2={height() - AXIS} />
        <For each={rows()}>
          {(row) => {
            const floor = row.top + row.height - 22;
            // Read once: a new comparison makes new rows, and so new groups.
            const mean = untrack(() => (row.diff ? row.diff.mean : baseMean()));
            const words = untrack(() => (row.diff ? clearsWords(row.diff.clears, base()) : null));
            return (
              <g aria-label={`${row.arm}: ${plural(row.dots.length, "item")}`} data-arm={row.arm}>
                <text class="m-viz-label m-mono" x={0} y={floor - 4}>
                  {row.arm}
                </text>
                <line class="m-viz-axis" x1={LEFT} x2={LEFT + PLOT} y1={floor} y2={floor} />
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
                <text class="m-viz-note" x={LEFT + PLOT + 14} y={floor - 14}>
                  mean {mean.toFixed(2)}
                </text>
                <text class={`m-viz-note ${words?.class ?? "m-quiet"}`} x={LEFT + PLOT + 14} y={floor + 2}>
                  {row.diff ? `${signed(row.diff.delta)} ${words!.words}` : "the base, dashed"}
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
