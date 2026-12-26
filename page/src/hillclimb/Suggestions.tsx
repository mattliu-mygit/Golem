import { For, Show } from "solid-js";
import type { ExperimentSuggestion } from "../shared/types";
import { SectionHeading } from "./Heading";

/**
 * What the experiment suggests and waits on the user for, one line each, such as leaving out
 * answer keys that look wrong; hidden while there is none. Golem has no action that applies a
 * suggestion yet, so the user answers the agent that drives the experiment in its chat.
 */
export function Suggestions(props: { suggestions: readonly ExperimentSuggestion[] }) {
  return (
    <Show when={props.suggestions.length > 0}>
      <section class="m-panel" aria-label="Suggestions">
        <SectionHeading>
          <span class="m-warning">Waiting on you</span> · Suggestions · {props.suggestions.length}
        </SectionHeading>
        <ul class="m-list">
          <For each={props.suggestions}>
            {(suggestion) => (
              <li>
                {suggestion.message} <span class="m-quiet">· {suggestion.kind.replace(/_/g, " ")}</span>
              </li>
            )}
          </For>
        </ul>
        <p class="m-quiet">Answer the agent in the chat to act on one.</p>
      </section>
    </Show>
  );
}
