import { For, Show } from "solid-js";
import { clock, plural } from "../format";
import type { Experiment, ExperimentProgress } from "../shared/types";
import { Fold } from "./Fold";
import { SectionHeading } from "./Heading";

/** The event phases that name a failure, whose words are red. */
const failed = (phase: string) => phase === "failed" || phase.endsWith("_failed");

/** What the experiment does now, in words. */
function doing(detail: Experiment, progress: ExperimentProgress): string {
  switch (detail.status) {
    case "done":
      return "Finished";
    case "failed":
      return "Stopped";
    case "cancelled":
      return "Cancelled";
    default:
      return progress.phase === "pilot" ? `Pilot on the first ${plural(progress.pilot_items, "item")}` : "Full run";
  }
}

/** The event log, newest last, in a fold that says how many messages Golem keeps. */
function Log(props: { detail: Experiment }) {
  return (
    <Fold label={`Log · ${plural(props.detail.event_count, "message")}`}>
      <Show when={props.detail.event_count > props.detail.events.length}>
        <p class="m-quiet">The newest {props.detail.events.length}:</p>
      </Show>
      <ol class="m-events" aria-label="Log">
        <For each={props.detail.events}>
          {(event) => (
            <li>
              <time class="m-mono m-quiet" datetime={event.at}>
                {clock(event.at)}
              </time>
              <div class={{ "m-failed": failed(event.phase) }}>{event.message}</div>
            </li>
          )}
        </For>
      </ol>
    </Fold>
  );
}

/**
 * The run's progress in counts, not a spinner: what it does now, how many of its calls succeeded
 * and failed (red when any did), a bar, and the log in a fold. Once the experiment is done, the
 * section folds to one dim line with its counts.
 */
export function ProgressSection(props: { detail: Experiment }) {
  const active = () => props.detail.status === "pilot" || props.detail.status === "running";
  const counts = (progress: ExperimentProgress) => `${progress.succeeded} of ${plural(progress.total_calls, "call")} succeeded`;
  const body = () => (
    <>
      <Show when={props.detail.progress}>
        {(progress) => (
          <>
            <p role="status">
              {doing(props.detail, progress())} · {counts(progress())} ·{" "}
              <span class={progress().failed > 0 ? "m-failed" : "m-quiet"}>{progress().failed} failed</span>
            </p>
            <div
              class="m-progress"
              role="progressbar"
              aria-label="Calls finished"
              aria-valuemin={0}
              aria-valuemax={progress().total_calls}
              aria-valuenow={progress().succeeded + progress().failed}
            >
              <i
                style={{
                  width: `${progress().total_calls ? Math.round(Math.min(1, (progress().succeeded + progress().failed) / progress().total_calls) * 100) : 0}%`,
                }}
              />
            </div>
          </>
        )}
      </Show>
      <Show when={active()}>
        <p class="m-quiet">You can close this; Golem's daemon keeps running it.</p>
      </Show>
      <Log detail={props.detail} />
    </>
  );
  return (
    <Show
      when={props.detail.status === "done" ? props.detail.progress : null}
      fallback={
        <section class="m-panel" aria-label="Progress">
          <SectionHeading>Progress</SectionHeading>
          {body()}
        </section>
      }
    >
      {(progress) => (
        <section class="m-hc-line" aria-label="Progress">
          <Fold label={`Progress · ${counts(progress())}, ${progress().failed} failed`}>{body()}</Fold>
        </section>
      )}
    </Show>
  );
}
