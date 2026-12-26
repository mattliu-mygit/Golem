import { createEffect, createSignal, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { plural } from "../format";
import type { ExperimentCallList, ExperimentComparison } from "../shared/types";
import { ItemArmHeatmap } from "./charts/ItemArmHeatmap";
import { JudgeAgreement } from "./charts/JudgeAgreement";
import { CallDurations, CallsOverTime } from "./charts/RunTimeline";
import { ScoreDistributions } from "./charts/ScoreDistributions";
import { Fold } from "./Fold";
import { armsOf, itemScoresOf, timelineFromCalls, type VizCall, type VizResults } from "./vizTypes";
import { SectionHeading } from "./Heading";

/**
 * The result's charts under the verdict's arm ranges: scores per arm and items × arms in panels,
 * and the judges' agreement and the run folded with their counts. `summary` is the arm ranges and
 * the rough look per source. `readCalls` reads experiment-calls, which the Run fold charts.
 */
export function ResultCharts(props: { results: VizResults; comparison: ExperimentComparison; summary: () => JSX.Element; readCalls: (experimentId: string) => Promise<ExperimentCallList> }) {
  const scored = () => itemScoresOf(props.results);
  const arms = () => armsOf(props.comparison.base, props.comparison.arms);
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
      <Fold label={`Run · ${plural(props.results.calls.total, "call")}`}>
        <RunCharts read={props.readCalls} experimentId={props.results.experiment_id} version={`${props.results.status} ${props.results.calls.total}`} />
      </Fold>
    </>
  );
}

/**
 * The run's calls over time and how long they took, from experiment-calls, which the fold reads
 * as it opens rather than with the result, since a run of thousands of calls is most of a megabyte
 * the rest of the page doesn't draw. It reads them again when `version`, the result's status and
 * call count, changes, as when a resumed experiment ends again.
 */
function RunCharts(props: { read: (experimentId: string) => Promise<ExperimentCallList>; experimentId: string; version: string }) {
  const [calls, setCalls] = createSignal<VizCall[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  let reads = 0;
  createEffect(
    () => ({ read: props.read, experimentId: props.experimentId, version: props.version }),
    ({ read, experimentId }) => {
      const number = ++reads;
      read(experimentId).then(
        (listed) => {
          if (number !== reads) return;
          // Every call experiment-calls lists has finished: Golem records a call as it ends.
          setCalls(listed.calls as VizCall[]);
          setError(null);
        },
        (failure: unknown) => number === reads && setError(failure instanceof Error ? failure.message : String(failure)),
      );
    },
  );
  return (
    <Show when={calls()} fallback={<p class={error() ? "m-failed" : "m-quiet"}>{error() ? `Can't read the calls: ${error()}` : "Reading the calls…"}</p>}>
      {(shown) => (
        <Show when={shown().length} fallback={<p class="m-quiet">This result has no call times, so there is no timeline.</p>}>
          <CallsOverTime timeline={timelineFromCalls(shown())} calls={shown()} />
          <CallDurations calls={shown()} />
        </Show>
      )}
    </Show>
  );
}

function ChartPanel(props: { name: string; count: string; children: JSX.Element }) {
  return (
    <section class="m-chart-panel" aria-label={props.name}>
      <SectionHeading sub>
        {props.name} <span class="m-quiet">· {props.count}</span>
      </SectionHeading>
      {props.children}
    </section>
  );
}
