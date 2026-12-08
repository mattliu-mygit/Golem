import { For, Show } from "solid-js";
import { shortTime, signed } from "../../format";
import { plural } from "../../run/words";
import type { ClimbPoint } from "../vizTypes";
import { clearsWords, pressKeys, scale } from "./common";

const WIDTH = 640;
const HEIGHT = 190;
const LEFT = 52;
const RIGHT = 20;
const TOP = 22;
const BOTTOM = 30;

/**
 * The climb so far, like a sweep's leaderboard: each finished hill climb in the order it was made,
 * as its best arm's difference from the base with its 95% range, green when it beats the base, red
 * when worse, gray within noise, with the words in the legend under it. Zero is the base. A click
 * on a hill climb opens it.
 */
export function ClimbHistory(props: { points: readonly ClimbPoint[]; onOpen: (experimentId: string) => void }) {
  const reach = () => Math.max(0.5, Math.ceil(Math.max(...props.points.flatMap((point) => [Math.abs(point.lo), Math.abs(point.hi)])) * 10) / 10);
  const y = (value: number) => scale(-reach(), reach(), HEIGHT - BOTTOM, TOP)(value);
  const x = (at: number) => (props.points.length === 1 ? (LEFT + WIDTH - RIGHT) / 2 : scale(0, props.points.length - 1, LEFT + 24, WIDTH - RIGHT - 24)(at));
  const kinds = () => {
    const seen = new Set(props.points.map((point) => point.clears));
    return (["up", "none", "down"] as const).filter((clears) => seen.has(clears));
  };

  return (
    <Show when={props.points.length} fallback={<p class="m-quiet">No hill climb has a result yet.</p>}>
      <div class="m-chart-body">
        <svg class="m-viz" viewBox={`0 0 ${WIDTH} ${HEIGHT}`} role="group" aria-label="Each hill climb's best arm against its base, oldest first">
          <line class="m-viz-base" x1={LEFT} x2={WIDTH - RIGHT} y1={y(0)} y2={y(0)} />
          <text class="m-viz-tick" x={LEFT - 6} y={y(0) + 4} text-anchor="end">
            0
          </text>
          <text class="m-viz-tick" x={LEFT - 6} y={y(reach()) + 4} text-anchor="end">
            {signed(reach())}
          </text>
          <text class="m-viz-tick" x={LEFT - 6} y={y(-reach()) + 4} text-anchor="end">
            {signed(-reach())}
          </text>
          <For each={props.points}>
            {(point, index) => {
              const at = index();
              const words = clearsWords(point.clears, point.base);
              return (
                <g
                  class="m-viz-climb"
                  role="button"
                  tabindex={0}
                  data-clears={point.clears}
                  aria-label={`${at + 1}. ${point.question || point.experiment_id}: ${point.arm} ${signed(point.delta)}, ${words.words}. Open it`}
                  onClick={() => props.onOpen(point.experiment_id)}
                  onKeyDown={pressKeys(() => props.onOpen(point.experiment_id))}
                >
                  <rect class="m-viz-hit" x={x(at) - 22} y={TOP - 18} width={44} height={HEIGHT - TOP} />
                  <line class={`m-viz-range m-viz-${point.clears}`} x1={x(at)} x2={x(at)} y1={y(point.lo)} y2={y(point.hi)} />
                  <circle class={`m-viz-mark m-viz-${point.clears}`} cx={x(at)} cy={y(point.delta)} r={5} />
                  <text class={`m-viz-note ${words.class}`} x={x(at)} y={y(point.hi) - 6} text-anchor="middle">
                    {signed(point.delta)}
                  </text>
                  <text class="m-viz-tick" x={x(at)} y={HEIGHT - 10} text-anchor="middle">
                    {at + 1}
                  </text>
                </g>
              );
            }}
          </For>
        </svg>
        <p class="m-viz-legend">
          <For each={kinds()}>
            {(clears) => (
              <span>
                <i class={`m-viz-swatch m-viz-${clears}`} aria-hidden="true" /> <span class={clearsWords(clears, "base").class}>{clearsWords(clears, "base").words}</span>
              </span>
            )}
          </For>
          <span class="m-quiet">
            {plural(props.points.length, "hill climb")}, oldest first, each at its best arm with its 95% range; from{" "}
            {shortTime(props.points[0].created_at)}. Click one to open it.
          </span>
        </p>
      </div>
    </Show>
  );
}
