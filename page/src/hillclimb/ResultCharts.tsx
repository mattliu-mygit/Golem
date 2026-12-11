import { Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { plural } from "../run/words";
import type { ExperimentComparison } from "../shared/types";
import { ItemArmHeatmap } from "./charts/ItemArmHeatmap";
import { JudgeAgreement } from "./charts/JudgeAgreement";
import { CallDurations, CallsOverTime } from "./charts/RunTimeline";
import { ScoreDistributions } from "./charts/ScoreDistributions";
import { Fold } from "./Fold";
import { armsOf, itemScoresOf, timelineOf, type VizResults } from "./vizTypes";

/**
 * The result's charts under the verdict's arm ranges: scores per arm and items × arms in panels,
 * and the judges' agreement and the run folded with their counts. `summary` is the arm ranges and
 * the rough look per source.
 */
export function ResultCharts(props: { results: VizResults; comparison: ExperimentComparison; summary: () => JSX.Element }) {
  const scored = () => itemScoresOf(props.results);
  const arms = () => armsOf(props.comparison.base, props.comparison.arms);
  const calls = () => props.results.calls_detail ?? [];
  const answers = () => scored().items.reduce((sum, row) => sum + arms().filter((arm) => (row.scores[arm]?.length ?? 0) >= 2).length, 0);
  return (
    <>
      {props.summary()}
      <ChartPanel name="Scores per arm" count={plural(scored().items.length, "item")}>
        <ScoreDistributions items={scored().items} comparison={props.comparison} every={scored().every} />
      </ChartPanel>
      <ChartPanel name="Items × arms" count={`${plural(scored().items.length, "item")} × ${plural(arms().length, "arm")}`}>
        <ItemArmHeatmap items={scored().items} arms={arms()} every={scored().every} />
      </ChartPanel>
      <Fold label={`Judge 1 vs judge 2 · ${plural(answers(), "answer")}`}>
        <JudgeAgreement items={scored().items} arms={arms()} every={scored().every} />
      </Fold>
      <Fold label={`Run · ${plural(calls().length || props.results.calls.total, "call")}`}>
        <Show when={calls().length || props.results.timeline?.length} fallback={<p class="m-quiet">This result has no call times, so there is no timeline.</p>}>
          <CallsOverTime timeline={timelineOf(props.results)} calls={calls()} />
          <CallDurations calls={calls()} />
        </Show>
      </Fold>
    </>
  );
}

function ChartPanel(props: { name: string; count: string; children: JSX.Element }) {
  return (
    <section class="m-chart-panel" aria-label={props.name}>
      <h4>
        {props.name} <span class="m-quiet">· {props.count}</span>
      </h4>
      {props.children}
    </section>
  );
}
