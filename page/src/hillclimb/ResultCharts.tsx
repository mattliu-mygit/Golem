import { createSignal, For, Match, Show, Switch } from "solid-js";
import type { JSX } from "@solidjs/web";
import { plural } from "../run/words";
import type { ExperimentComparison } from "../shared/types";
import { ItemArmHeatmap } from "./charts/ItemArmHeatmap";
import { JudgeAgreement } from "./charts/JudgeAgreement";
import { CallDurations, CallsOverTime } from "./charts/RunTimeline";
import { ScoreDistributions } from "./charts/ScoreDistributions";
import { Fold } from "./Fold";
import { viz } from "./vizVariant";
import { armsOf, itemScoresOf, timelineOf, type VizResults } from "./vizTypes";

/** One chart with its name and what it holds, as each layout shows it. */
interface Chart {
  id: "scores" | "items" | "judges" | "run";
  name: string;
  /** What is inside and how many, for a fold's line. */
  count: string;
  view: () => JSX.Element;
}

/**
 * The result's charts in the layout the prototype's switcher picked: A, inline under the verdict's
 * arm ranges with the less used ones folded; B, a Summary and Charts switch whose Charts view is a
 * grid of panels; C, one chart at a time, picked from a row of names. `summary` is the arm ranges
 * and the rough look per source, which every layout keeps.
 */
export function ResultCharts(props: { results: VizResults; comparison: ExperimentComparison; summary: () => JSX.Element }) {
  const scored = () => itemScoresOf(props.results);
  const arms = () => armsOf(props.comparison.base, props.comparison.arms);
  const calls = () => props.results.calls_detail ?? [];
  const answers = () => scored().items.reduce((sum, row) => sum + arms().filter((arm) => (row.scores[arm]?.length ?? 0) >= 2).length, 0);
  // Built once: rebuilding the list on each refresh re-created every chart and closed what was open.
  const charts: Chart[] = [
    {
      id: "scores",
      name: "Scores per arm",
      get count() {
        return plural(scored().items.length, "item");
      },
      view: () => <ScoreDistributions items={scored().items} comparison={props.comparison} every={scored().every} />,
    },
    {
      id: "items",
      name: "Items × arms",
      get count() {
        return `${plural(scored().items.length, "item")} × ${plural(arms().length, "arm")}`;
      },
      view: () => <ItemArmHeatmap items={scored().items} arms={arms()} every={scored().every} />,
    },
    {
      id: "judges",
      name: "Judge 1 vs judge 2",
      get count() {
        return plural(answers(), "answer");
      },
      view: () => <JudgeAgreement items={scored().items} arms={arms()} every={scored().every} />,
    },
    {
      id: "run",
      name: "Run",
      get count() {
        return plural(calls().length || props.results.calls.total, "call");
      },
      view: () => (
        <Show
          when={calls().length || props.results.timeline?.length}
          fallback={<p class="m-quiet">This result has no call times, so there is no timeline.</p>}
        >
          <CallsOverTime timeline={timelineOf(props.results)} calls={calls()} />
          <CallDurations calls={calls()} />
        </Show>
      ),
    },
  ];
  const chart = (id: Chart["id"]) => charts.find((found) => found.id === id)!;

  return (
    <Switch>
      <Match when={viz() === "B"}>
        <ChartsView charts={charts} summary={props.summary} />
      </Match>
      <Match when={viz() === "C"}>
        {props.summary()}
        <OneChart charts={charts} />
      </Match>
      <Match when={true}>
        {props.summary()}
        <ChartPanel chart={chart("scores")} />
        <ChartPanel chart={chart("items")} />
        <Fold label={`${chart("judges").name} · ${chart("judges").count}`}>{chart("judges").view()}</Fold>
        <Fold label={`${chart("run").name} · ${chart("run").count}`}>{chart("run").view()}</Fold>
      </Match>
    </Switch>
  );
}

function ChartPanel(props: { chart: Chart }) {
  return (
    <section class="m-chart-panel" aria-label={props.chart.name}>
      <h4>
        {props.chart.name} <span class="m-quiet">· {props.chart.count}</span>
      </h4>
      {props.chart.view()}
    </section>
  );
}

/** B: two views in a switch, Summary (the arm ranges) and Charts (every chart in a grid). */
function ChartsView(props: { charts: Chart[]; summary: () => JSX.Element }) {
  const [shown, setShown] = createSignal<"summary" | "charts">("summary");
  return (
    <>
      <div class="m-viz-views" role="group" aria-label="Result view">
        <button type="button" aria-pressed={shown() === "summary" ? "true" : "false"} onClick={() => setShown("summary")}>
          Summary
        </button>
        <button type="button" aria-pressed={shown() === "charts" ? "true" : "false"} onClick={() => setShown("charts")}>
          Charts · {props.charts.length}
        </button>
      </div>
      <Show when={shown() === "charts"} fallback={props.summary()}>
        <div class="m-chart-grid">
          <For each={props.charts}>{(chart) => <ChartPanel chart={chart} />}</For>
        </div>
      </Show>
    </>
  );
}

/** C: one chart at a time, under a row of the charts' names. */
function OneChart(props: { charts: Chart[] }) {
  const [picked, setPicked] = createSignal<Chart["id"]>("scores");
  const chart = () => props.charts.find((found) => found.id === picked()) ?? props.charts[0];
  return (
    <section class="m-chart-panel" aria-label="Charts">
      <div class="m-viz-views" role="group" aria-label="Chart">
        <For each={props.charts}>
          {(option) => (
            <button type="button" aria-pressed={picked() === option.id ? "true" : "false"} onClick={() => setPicked(option.id)}>
              {option.name}
            </button>
          )}
        </For>
      </div>
      <p class="m-quiet">{chart().count}</p>
      {chart().view()}
    </section>
  );
}
