import { For, Show } from "solid-js";
import { shortTime } from "../format";
import { PageHeader } from "../PageHeader";
import { plural } from "../run/words";
import type { PageStore } from "../store";
import { AGENT_NOTE, STATUS_WORDS } from "./words";

/**
 * Every hill climb, newest first, as `experiments` lists them: its question, which opens it, its ID,
 * when it was created, and its split, its status in words, red when it failed, and its verdict once
 * it has one.
 */
export function HillClimbs(props: { store: PageStore }) {
  const store = props.store;
  const list = () => store.state.experiments;
  return (
    <section class="m-tab">
      <PageHeader
        title="Hill climbs"
        meta={list() ? plural(list()!.experiments.length, "hill climb") : undefined}
        menu={[{ value: "refresh", label: "Read again" }]}
        onMenu={() => store.refresh()}
      />
      <div class="m-column">
        <p class="m-hint">{AGENT_NOTE}</p>
        <Show
          when={list()}
          fallback={
            <Show when={store.state.loadError} fallback={<p class="m-hint" role="status">Reading hill climbs…</p>}>
              {(error) => (
                <p class="m-error" role="alert">
                  {error()}
                </p>
              )}
            </Show>
          }
        >
          {(shown) => (
            <ul class="m-runs" aria-label="Hill climbs">
              <For each={shown().experiments} fallback={<li class="m-hint">No hill climbs yet.</li>}>
                {(card) => (
                  <li class="m-card m-hc-card">
                    <div class="m-card-body">
                      <button type="button" class="m-title" onClick={() => store.open(`/hillclimbs/${encodeURIComponent(card.experiment_id)}`)}>
                        {card.question || "Untitled hill climb"}
                      </button>
                      <span class="m-facts">
                        <span class="m-mono">{card.experiment_id}</span> · {shortTime(card.created_at)}
                        <Show when={card.split}> · {card.split} split</Show>
                      </span>
                      <Show when={card.verdict}>{(verdict) => <span class="m-hc-verdict-text m-quiet">{verdict()}</span>}</Show>
                    </div>
                    <span class={{ "m-status": true, "m-failed": card.status === "failed" }}>{STATUS_WORDS[card.status]}</span>
                  </li>
                )}
              </For>
            </ul>
          )}
        </Show>
      </div>
    </section>
  );
}
