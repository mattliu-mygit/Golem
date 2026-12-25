import { For, Show } from "solid-js";
import { plural, shortTime, signed } from "../../format";
import { bestSoFar, climbColor, type ClimbPoint } from "../vizTypes";
import { pressKeys, scale } from "solid-ditto/viz";
import { boxWidth, clearsWords } from "./common";

const WIDTH = 640;
const HEIGHT = 210;
const LEFT = 52;
const RIGHT = 20;
const TOP = 40;
const BOTTOM = 30;

/** A point's state in one word, written above it so its meaning doesn't rest on color. */
const SHORT_WORDS: Record<ClimbPoint["clears"], string> = { up: "beats", none: "within", down: "worse" };

/**
 * The climb so far, like a sweep's leaderboard: each finished hill climb in the order it was made,
 * as its best arm's difference from the base with its 95% range, each hill climb in its own color
 * from the climb palette, with its number under it and its words, beats, within (noise), or worse,
 * above it. A line joins the hill climbs in order, and a dashed step line is the best difference so
 * far, as in a sweep's best-so-far curve. Zero is the base. A click on a hill climb calls `onOpen`,
 * whose words `action` gives ("Open it" unless told); `picked` marks the one shown now. It lays out
 * at its box's width, up to WIDTH (`boxWidth`).
 */
export function ClimbHistory(props: { points: readonly ClimbPoint[]; onOpen: (experimentId: string) => void; picked?: string | null; action?: string }) {
  const action = () => props.action ?? "Open it";
  const { width, ref } = boxWidth(WIDTH);
  const reach = () => Math.max(0.5, Math.ceil(Math.max(...props.points.flatMap((point) => [Math.abs(point.lo), Math.abs(point.hi)])) * 10) / 10);
  const y = (value: number) => scale(-reach(), reach(), HEIGHT - BOTTOM, TOP)(value);
  const x = (at: number) => (props.points.length === 1 ? (LEFT + width() - RIGHT) / 2 : scale(0, props.points.length - 1, LEFT + 24, width() - RIGHT - 24)(at));
  const trend = () => props.points.map((point, index) => `${index ? "L" : "M"}${x(index).toFixed(1)},${y(point.delta).toFixed(1)}`).join(" ");
  // Flat until a hill climb beats the best so far, then up to it.
  const best = () =>
    bestSoFar(props.points)
      .map((value, index) => (index ? `H${x(index).toFixed(1)} V${y(value).toFixed(1)}` : `M${x(0).toFixed(1)},${y(value).toFixed(1)}`))
      .join(" ");

  return (
    <Show when={props.points.length} fallback={<p class="m-quiet">No hill climb has a result yet.</p>}>
      <div class="m-chart-body" ref={ref}>
        <svg class="m-viz" viewBox={`0 0 ${width()} ${HEIGHT}`} role="group" aria-label="Each hill climb's best arm against its base, oldest first">
          <line class="m-viz-base" x1={LEFT} x2={width() - RIGHT} y1={y(0)} y2={y(0)} />
          <text class="m-viz-tick" x={LEFT - 6} y={y(0) + 4} text-anchor="end">
            0
          </text>
          <text class="m-viz-tick" x={LEFT - 6} y={y(reach()) + 4} text-anchor="end">
            {signed(reach())}
          </text>
          <text class="m-viz-tick" x={LEFT - 6} y={y(-reach()) + 4} text-anchor="end">
            {signed(-reach())}
          </text>
          <Show when={props.points.length > 1}>
            <path class="m-viz-trend" d={trend()} />
            <path class="m-viz-best" d={best()} />
          </Show>
          {/* Keyed by hill climb, so a read again keeps each mark and the focus on it. */}
          <For each={props.points} keyed={(point) => point.experiment_id}>
            {(point, index) => {
              const words = () => clearsWords(point().clears, point().base);
              const picked = () => props.picked === point().experiment_id;
              const open = () => props.onOpen(point().experiment_id);
              const here = () => x(index());
              return (
                <g
                  class={{ "m-viz-climb": true, "m-viz-picked": picked() }}
                  role="button"
                  tabindex={0}
                  data-clears={point().clears}
                  data-slot={point().slot}
                  aria-pressed={props.picked === undefined ? undefined : picked() ? "true" : "false"}
                  aria-label={`${point().slot + 1}. ${point().question || point().experiment_id}: ${point().arm} ${signed(point().delta)}, ${words().words}. ${action()}`}
                  onClick={open}
                  onKeyDown={pressKeys(open)}
                >
                  <rect class="m-viz-hit" x={here() - 22} y={TOP - 30} width={44} height={HEIGHT - TOP + 12} />
                  <line class={`m-viz-range ${climbColor(point().slot)}`} x1={here()} x2={here()} y1={y(point().lo)} y2={y(point().hi)} />
                  <circle class={`m-viz-mark ${climbColor(point().slot)}`} cx={here()} cy={y(point().delta)} r={picked() ? 7 : 5} />
                  <text class={`m-viz-note ${words().class}`} x={here()} y={y(point().hi) - 20} text-anchor="middle">
                    {SHORT_WORDS[point().clears]}
                  </text>
                  <text class="m-viz-note" x={here()} y={y(point().hi) - 7} text-anchor="middle">
                    {signed(point().delta)}
                  </text>
                  <text class="m-viz-tick" x={here()} y={HEIGHT - 10} text-anchor="middle">
                    {point().slot + 1}
                  </text>
                </g>
              );
            }}
          </For>
        </svg>
        <p class="m-viz-legend">
          <Show when={props.points.length > 1}>
            <span>
              <i class="m-viz-key" aria-hidden="true" /> each hill climb in order
            </span>
            <span>
              <i class="m-viz-key m-viz-key-best" aria-hidden="true" /> best so far
            </span>
          </Show>
          <span class="m-quiet">
            {plural(props.points.length, "hill climb")}, oldest first, each in its own color at its best arm with its 95% range; from{" "}
            {shortTime(props.points[0].created_at)}. Click one to {action()[0].toLowerCase() + action().slice(1)}.
          </span>
        </p>
      </div>
    </Show>
  );
}
