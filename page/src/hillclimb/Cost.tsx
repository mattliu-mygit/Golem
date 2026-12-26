import { For, Show } from "solid-js";
import type { ExperimentCostActual, ExperimentCostEstimate, ExperimentCostSpan } from "../shared/types";
import { plural } from "../format";
import { Fold } from "./Fold";
import { SectionHeading } from "./Heading";

/** A token count in words, as Golem's summaries write them: 850, 3k, 3.1k, 31k, 1.2M. */
export function tokenWords(value: number): string {
  if (value < 1000) return value.toFixed(0);
  if (value < 10_000) return `${(value / 1000).toFixed(1).replace(/\.0$/, "")}k`;
  if (value < 1_000_000) return `${(value / 1000).toFixed(0)}k`;
  return `${(value / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
}

/** Dollars in words: under $0.01, $0.42, $120. */
export function dollarWords(value: number): string {
  if (value < 0.005) return "under $0.01";
  return value < 100 ? `$${value.toFixed(2)}` : `$${value.toFixed(0)}`;
}

/** "a–b", or one value when both ends read the same. */
function span(range: ExperimentCostSpan, words: (value: number) => string): string {
  const [low, high] = [words(range.low), words(range.high)];
  return low === high ? low : `${low}–${high}`;
}

/**
 * What the hill climb may spend: the estimate Golem made from the plan (a draft's from its
 * current plan, a started one's as the start confirmed it), labeled as an estimate, and, once
 * calls finish, what the calls that reported usage spent. A fold holds each step's estimate beside
 * its actual, why a step has no dollar figure, and the assumptions. `folded`, once the experiment
 * starts, puts it all in one dim line that says what was spent. It never blocks a start.
 */
export function CostSection(props: { estimate: ExperimentCostEstimate | null; actual: ExperimentCostActual | null; folded?: boolean }) {
  const actualOf = (step: string) => props.actual?.steps.find((found) => found.step === step) ?? null;
  const actualWords = (step: string) => {
    const found = actualOf(step);
    if (!found || found.calls === 0) return "no calls yet";
    if (found.reported === 0) return "not reported";
    const tokens = `${tokenWords(found.input_tokens + found.output_tokens)} tokens`;
    return found.usd === null ? tokens : `${dollarWords(found.usd)}, ${tokens}`;
  };
  const summaries = () => (
    <>
      <Show when={props.estimate}>{(estimate) => <p>{estimate().summary}</p>}</Show>
      <Show when={props.actual}>{(actual) => <p>{actual().summary}</p>}</Show>
    </>
  );
  return (
    <Show
      when={props.folded}
      fallback={
        <section class="m-panel" aria-label="Cost">
          <SectionHeading>Cost</SectionHeading>
          {summaries()}
          <Details estimate={props.estimate} actual={props.actual} actualWords={actualWords} />
        </section>
      }
    >
      <section class="m-hc-line" aria-label="Cost">
        <Fold label={costLine(props.estimate, props.actual)}>
          {summaries()}
          <Details estimate={props.estimate} actual={props.actual} actualWords={actualWords} />
        </Fold>
      </section>
    </Show>
  );
}

/** Once the experiment starts, the cost's one line: what the calls reported spending, and the estimate. */
function costLine(estimate: ExperimentCostEstimate | null, actual: ExperimentCostActual | null): string {
  const parts = ["Cost"];
  if (actual?.usd != null) parts.push(actual.reported === actual.calls ? `${dollarWords(actual.usd)} spent` : `${dollarWords(actual.usd)} for the ${actual.reported} of ${plural(actual.calls, "call")} that reported it`);
  else if (actual && actual.reported > 0) parts.push(`${tokenWords(actual.input_tokens + actual.output_tokens)} tokens`);
  if (estimate?.usd) parts.push(`estimate ${span(estimate.usd, dollarWords)}`);
  return parts.join(" · ");
}

/** Each step's estimate beside its actual, why a step has no dollar figure, and the assumptions, in a fold. */
function Details(props: { estimate: ExperimentCostEstimate | null; actual: ExperimentCostActual | null; actualWords: (step: string) => string }) {
  return (
    <Show when={props.estimate}>
      {(estimate) => (
        <Fold label="Estimate by step, and its assumptions">
          <div class="m-table-wrap">
            <table class="m-table">
              <caption>Each step's estimate{props.actual ? " and what it spent" : ""}</caption>
              <thead>
                <tr>
                  <th scope="col">Step</th>
                  <th scope="col">Model</th>
                  <th scope="col">Calls</th>
                  <th scope="col">Input tokens</th>
                  <th scope="col">Output tokens</th>
                  <th scope="col">Estimate</th>
                  <Show when={props.actual}>
                    <th scope="col">Actual</th>
                  </Show>
                </tr>
              </thead>
              <tbody>
                <For each={estimate().steps} keyed={(step) => step.step}>
                  {(step) => (
                    <tr>
                      <th scope="row" class="m-mono">
                        {step().step}
                      </th>
                      <td>
                        {step().provider} {step().model}
                      </td>
                      <td>{step().calls}</td>
                      <td>{step().input_tokens ? span(step().input_tokens!, tokenWords) : "not estimated"}</td>
                      <td>{step().output_tokens ? span(step().output_tokens!, tokenWords) : "not estimated"}</td>
                      <td>{step().usd ? span(step().usd!, dollarWords) : "no dollar figure"}</td>
                      <Show when={props.actual}>
                        <td>{props.actualWords(step().step)}</td>
                      </Show>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
          <ul class="m-cost-notes" aria-label="Pricing">
            <For each={estimate().steps} keyed={(step) => step.step}>
              {(step) => (
                <li>
                  <span class="m-mono">{step().step}</span>: {step().billing}. Output: {step().output_basis}.
                </li>
              )}
            </For>
          </ul>
          <ul class="m-cost-notes" aria-label="Assumptions">
            <For each={estimate().assumptions}>{(line) => <li>{line}</li>}</For>
          </ul>
        </Fold>
      )}
    </Show>
  );
}
