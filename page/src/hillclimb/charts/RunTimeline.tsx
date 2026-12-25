import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import { clock, plural } from "../../format";
import type { VizCall, VizTimelinePoint } from "../vizTypes";
import { niceStep, pressKeys, scale } from "solid-ditto/viz";
import { boxWidth, median, seconds } from "./common";

/** The widest the charts lay out; narrower, each lays out at its box's width (`boxWidth`). */
const WIDTH = 640;
const HEIGHT = 170;
const LEFT = 44;
const RIGHT = 16;
const TOP = 12;
const BOTTOM = 26;

/** Where a run starts: its first call's start, else its first point. */
function startOf(timeline: readonly VizTimelinePoint[], calls: readonly VizCall[]): number {
  const starts = calls.map((call) => Date.parse(call.finished_at) - call.duration_ms);
  const first = timeline.length ? Date.parse(timeline[0].at) : Number.NaN;
  return starts.length ? Math.min(...starts, ...(Number.isFinite(first) ? [first] : [])) : first;
}

/**
 * Calls over time, like a training curve: how many calls had succeeded, and how many failed, in
 * red with the word, from the run's start. A click on the chart reads the counts at that moment.
 */
export function CallsOverTime(props: { timeline: readonly VizTimelinePoint[]; calls: readonly VizCall[] }) {
  const [read, setRead] = createSignal<number | null>(null);
  const { width, ref } = boxWidth(WIDTH);
  const start = () => startOf(props.timeline, props.calls);
  const end = () => Math.max(start() + 60_000, ...props.timeline.map((point) => Date.parse(point.at)));
  const top = () => Math.max(1, ...props.timeline.map((point) => point.succeeded + point.failed));
  const x = (at: string) => scale(start(), end(), LEFT, width() - RIGHT)(Date.parse(at));
  const y = (count: number) => scale(0, top(), HEIGHT - BOTTOM, TOP)(count);
  const path = (count: (point: VizTimelinePoint) => number) =>
    `M${LEFT},${y(0)} ` + props.timeline.map((point) => `L${x(point.at).toFixed(1)},${y(count(point)).toFixed(1)}`).join(" ");
  const minutes = () => (end() - start()) / 60_000;
  const steps = () => {
    const step = niceStep(minutes(), 5);
    return Array.from({ length: Math.floor(minutes() / step) + 1 }, (_, at) => at * step);
  };
  /** Each point's clickable band, from halfway to the point before to halfway to the next. */
  const bands = createMemo(() =>
    props.timeline.map((point, at) => {
      const here = x(point.at);
      const before = at ? (x(props.timeline[at - 1].at) + here) / 2 : LEFT;
      const after = at < props.timeline.length - 1 ? (x(props.timeline[at + 1].at) + here) / 2 : width() - RIGHT;
      return { point, at, from: before, width: Math.max(1, after - before) };
    }),
  );
  const readPoint = () => {
    const at = read();
    return at === null ? null : (props.timeline[at] ?? null);
  };
  const last = () => props.timeline.at(-1);

  return (
    <Show when={props.timeline.length} fallback={<p class="m-quiet">No call has finished yet.</p>}>
      <div class="m-chart-body" ref={ref}>
        <p>
          {last()!.succeeded} succeeded · <span class={last()!.failed ? "m-failed" : "m-quiet"}>{last()!.failed} failed</span> · over {seconds(end() - start())}
        </p>
        <svg class="m-viz" viewBox={`0 0 ${width()} ${HEIGHT}`} role="group" aria-label="Calls succeeded and failed over time">
          <line class="m-viz-axis" x1={LEFT} x2={width() - RIGHT} y1={y(0)} y2={y(0)} />
          <text class="m-viz-tick" x={LEFT - 6} y={y(top()) + 4} text-anchor="end">
            {top()}
          </text>
          <text class="m-viz-tick" x={LEFT - 6} y={y(0) + 4} text-anchor="end">
            0
          </text>
          <For each={steps()}>
            {(minute) => (
              <text class="m-viz-tick" x={scale(0, minutes(), LEFT, width() - RIGHT)(minute)} y={HEIGHT - 8} text-anchor="middle">
                {minute} min
              </text>
            )}
          </For>
          <path class="m-viz-line" d={path((point) => point.succeeded)} />
          <text class="m-viz-note" x={x(last()!.at) - 4} y={y(last()!.succeeded) + 14} text-anchor="end">
            succeeded
          </text>
          <Show when={last()!.failed > 0}>
            <path class="m-viz-line m-viz-down" d={path((point) => point.failed)} />
            <text class="m-viz-note m-failed" x={x(last()!.at) - 4} y={y(last()!.failed) - 6} text-anchor="end">
              failed
            </text>
          </Show>
          <Show when={readPoint()}>
            {(point) => <line class="m-viz-cursor" x1={x(point().at)} x2={x(point().at)} y1={TOP} y2={y(0)} />}
          </Show>
          <For each={bands()}>
            {(band) => (
              <rect
                class="m-viz-hit"
                x={band.from}
                y={TOP}
                width={band.width}
                height={y(0) - TOP}
                role="button"
                tabindex={-1}
                aria-label={`At ${clock(band.point.at)}: ${band.point.succeeded} succeeded, ${band.point.failed} failed`}
                onClick={() => setRead(read() === band.at ? null : band.at)}
              />
            )}
          </For>
        </svg>
        <Show when={readPoint()} fallback={<p class="m-quiet">Click the chart to read the counts at that moment.</p>}>
          {(point) => (
            <p role="status">
              At {clock(point().at)}, {seconds(Date.parse(point().at) - start())} in: {point().succeeded} succeeded ·{" "}
              <span class={point().failed ? "m-failed" : "m-quiet"}>{point().failed} failed</span>
            </p>
          )}
        </Show>
      </div>
    </Show>
  );
}

interface Bin {
  from: number;
  to: number;
  calls: VizCall[];
}

/**
 * How long calls took, as a histogram like a system-metrics panel: one bar per span of seconds,
 * its failed calls in red at its foot. A click on a bar says how many calls of each step took that
 * long and the slowest of them; another click closes it.
 */
export function CallDurations(props: { calls: readonly VizCall[] }) {
  const [open, setOpen] = createSignal<number | null>(null);
  const { width: chartWidth, ref } = boxWidth(WIDTH);
  const bins = createMemo((): Bin[] => {
    if (!props.calls.length) return [];
    const slowest = Math.max(...props.calls.map((call) => call.duration_ms));
    const step = niceStep(slowest, 10);
    const count = Math.max(1, Math.ceil((slowest + 1) / step));
    const made: Bin[] = Array.from({ length: count }, (_, at) => ({ from: at * step, to: (at + 1) * step, calls: [] }));
    for (const call of props.calls) made[Math.min(count - 1, Math.floor(call.duration_ms / step))].calls.push(call);
    return made;
  });
  const tallest = () => Math.max(1, ...bins().map((bin) => bin.calls.length));
  const width = () => (chartWidth() - LEFT - RIGHT) / Math.max(1, bins().length);
  const y = (count: number) => scale(0, tallest(), HEIGHT - BOTTOM, TOP)(count);
  const slowestCall = () => props.calls.reduce((top, call) => (call.duration_ms > top.duration_ms ? call : top), props.calls[0]);
  const opened = () => {
    const at = open();
    return at === null ? null : (bins()[at] ?? null);
  };
  const steps = (bin: Bin) => {
    const counts = new Map<string, number>();
    for (const call of bin.calls) counts.set(call.step, (counts.get(call.step) ?? 0) + 1);
    return [...counts].map(([step, count]) => `${step} ${count}`).join(", ");
  };
  const range = (bin: Bin) => `${seconds(bin.from)} to ${seconds(bin.to)}`;

  return (
    <Show when={props.calls.length} fallback={<p class="m-quiet">No call has finished yet.</p>}>
      <div class="m-chart-body" ref={ref}>
        <p>
          Median {seconds(median(props.calls.map((call) => call.duration_ms)))} · slowest {seconds(slowestCall().duration_ms)} (
          <span class="m-mono">
            {slowestCall().step} {slowestCall().arm} {slowestCall().item}
          </span>
          )
        </p>
        <svg class="m-viz" viewBox={`0 0 ${chartWidth()} ${HEIGHT}`} role="group" aria-label="How long calls took">
          <line class="m-viz-axis" x1={LEFT} x2={chartWidth() - RIGHT} y1={y(0)} y2={y(0)} />
          <text class="m-viz-tick" x={LEFT - 6} y={y(tallest()) + 4} text-anchor="end">
            {tallest()}
          </text>
          <For each={bins()}>
            {(bin) => {
              // Read once: new calls make new bins, and so new bars.
              const at = untrack(() => bins().indexOf(bin));
              const failed = untrack(() => bin.calls.filter((call) => call.status === "failed").length);
              return (
                <g
                  class={{ "m-viz-bar": true, "m-viz-picked": open() === at }}
                  role="button"
                  tabindex={0}
                  aria-label={`${range(bin)}: ${plural(bin.calls.length, "call")}${failed ? `, ${failed} failed` : ""}`}
                  aria-expanded={open() === at ? "true" : "false"}
                  onClick={() => setOpen(open() === at ? null : at)}
                  onKeyDown={pressKeys(() => setOpen(open() === at ? null : at))}
                >
                  <rect class="m-viz-hit" x={LEFT + at * width()} y={TOP} width={width()} height={y(0) - TOP} />
                  <rect x={LEFT + at * width() + 1} y={y(bin.calls.length)} width={Math.max(1, width() - 2)} height={y(0) - y(bin.calls.length)} />
                  <Show when={failed}>
                    <rect class="m-viz-down" x={LEFT + at * width() + 1} y={y(failed)} width={Math.max(1, width() - 2)} height={y(0) - y(failed)} />
                  </Show>
                  <Show when={at % 2 === 0}>
                    <text class="m-viz-tick" x={LEFT + at * width()} y={HEIGHT - 8} text-anchor="middle">
                      {seconds(bin.from)}
                    </text>
                  </Show>
                </g>
              );
            }}
          </For>
        </svg>
        <Show
          when={opened()}
          fallback={
            <p class="m-quiet">
              Each bar counts the calls that took that long; red at a bar's foot is its failed calls. Click a bar for its calls.
            </p>
          }
        >
          {(bin) => (
            <p role="status">
              {plural(bin().calls.length, "call")} took {range(bin())}: {steps(bin()) || "none"}
              <Show when={bin().calls.length}>
                {" "}
                · slowest <span class="m-mono">{bin().calls.reduce((top, call) => (call.duration_ms > top.duration_ms ? call : top)).call_id}</span>
              </Show>
            </p>
          )}
        </Show>
      </div>
    </Show>
  );
}
