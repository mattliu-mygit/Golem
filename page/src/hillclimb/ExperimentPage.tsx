import { createSignal, createUniqueId, Show } from "solid-js";
import { Button, createFeedback, FeedbackLine } from "solid-ditto";
import { shortTime } from "../format";
import { PageHeader } from "../PageHeader";
import { CallError } from "solid-ditto/plugin-page";
import type { HillClimb, PageStore } from "../store";
import { CostSection } from "./Cost";
import { PlanSection } from "./Plan";
import { ProgressSection } from "./Progress";
import { ResultSection } from "./Result";
import { Suggestions } from "./Suggestions";
import { STATUS_WORDS } from "./words";
import { SectionHeading, SectionLevel } from "./Heading";

/** One hill climb, once experiment-status for it is read: on its own page, or `embedded` beside
 * the chat whose agent made it, where the chat's panel shows a failed read above it. */
export function ExperimentPage(props: { store: PageStore; experimentId: string; embedded?: boolean }) {
  const store = props.store;
  return (
    <Show
      when={store.state.experiment?.detail.experiment_id === props.experimentId ? store.state.experiment : null}
      fallback={
        <div class={props.embedded ? "m-hc-pane" : "m-column"}>
          <Show
            when={props.embedded ? null : store.state.loadError}
            fallback={
              <Show when={!(props.embedded && store.state.chatPanelError)}>
                <p class="m-hint" role="status">Reading the hill climb…</p>
              </Show>
            }
          >
            {(error) => <NotRead store={store} error={error()} />}
          </Show>
        </div>
      }
    >
      {(shown) => <ExperimentBody store={store} shown={shown()} embedded={props.embedded ?? false} />}
    </Show>
  );
}

/** Why a chat or hill climb's page couldn't be read, such as one deleted since, and the way back. */
export function NotRead(props: { store: PageStore; error: string }) {
  return (
    <>
      <p class="m-error" role="alert">
        {props.error}
      </p>
      <div class="m-actions">
        <Button onClick={() => props.store.open("/hillclimbs")}>Back to hill climbs</Button>
      </div>
    </>
  );
}

/**
 * Prototype F's right side from the saved experiment: why it stopped, if it did, then the result
 * once there is one, the plan, its cost estimate and what it spent, progress, and suggestions,
 * which refresh as Prompting Time reports changes. Once the experiment starts, the plan and the
 * cost fold to one dim line each, and progress does once it is done. The header's one action fits the
 * status: Start a draft whose plan has no problems, Cancel a running one, or Resume a failed or
 * cancelled one; Prompting Time confirms Start and Resume first. While the plan is being edited,
 * Start stays off and says to save or discard the edits first, so starting never drops them. Beside a chat, the header is the
 * pane's own, and its action is plain, since the chat's Send is that screen's primary action.
 */
function ExperimentBody(props: { store: PageStore; shown: HillClimb; embedded: boolean }) {
  const detail = () => props.shown.detail;
  const status = () => detail().status;
  const feedback = createFeedback();
  const busy = () => props.store.held() || feedback.pending();
  // Whether the Plan section's form is open: Start would run the saved plan, not the edits.
  const [editingPlan, setEditingPlan] = createSignal(false);
  const editsWaitId = createUniqueId();
  const act = (doing: string, did: string, action: string, args: () => string[]) => () => {
    if (props.store.heldNow() || feedback.busy() || editingPlan()) return;
    void feedback.run(`${doing}…`, async () => {
      try {
        await props.store.experimentAction(action, detail().experiment_id, args());
      } catch (failure) {
        if (failure instanceof CallError && failure.failure.exit_code === 10)
          throw new Error("The plan changed since the page read it, so nothing started. Check the plan the page shows now and start again.");
        throw failure;
      }
      return { text: `${did}.` };
    });
  };
  const start = act("Starting the hill climb", "Started the hill climb", "experiment-start", () => ["--revision", String(detail().plan_revision)]);
  const cancel = act("Cancelling the hill climb", "Cancelled the hill climb", "experiment-cancel", () => []);
  const resume = act("Resuming the hill climb", "Resumed the hill climb", "experiment-resume", () => []);
  const onMenu = (value: string) => {
    if (value === "back") props.store.open("/hillclimbs");
    else props.store.refresh();
  };
  const primary = (): "primary" | "plain" => (props.embedded ? "plain" : "primary");
  // A draft's estimate follows its current plan; a started one keeps the estimate its start confirmed.
  const costEstimate = () => (status() === "draft" ? (props.shown.plan?.cost_estimate ?? null) : detail().cost_estimate);

  const meta = () => (
    <>
      <span class={{ "m-failed": status() === "failed" }}>{STATUS_WORDS[status()]}</span>
      <span class="m-mono">
        {" "}
        · {detail().experiment_id} · {shortTime(detail().created_at)}
      </span>
    </>
  );
  const actions = () => (
    <>
      <Show when={status() === "draft"}>
        <Button variant={primary()} disabled={busy() || !props.shown.plan?.valid || editingPlan()} aria-describedby={editingPlan() ? editsWaitId : undefined} onClick={start}>
          Start
        </Button>
      </Show>
      <Show when={status() === "pilot" || status() === "running"}>
        <Button disabled={busy()} onClick={cancel}>
          Cancel
        </Button>
      </Show>
      <Show when={status() === "failed" || status() === "cancelled"}>
        <Button variant={primary()} disabled={busy()} onClick={resume}>
          Resume
        </Button>
      </Show>
    </>
  );
  const sections = () => (
    <>
      <FeedbackLine line={feedback.line()} onDismiss={feedback.clear} />
      <Show when={status() === "draft" && editingPlan()}>
        <p id={editsWaitId} class="m-hint">
          Save or discard your edits first
        </p>
      </Show>
      <Show when={detail().error}>
        {(error) => (
          <section class="m-verdict" aria-label="Why the hill climb stopped">
            <SectionHeading class="m-failed">{status() === "failed" ? "Failed" : "Stopped"}</SectionHeading>
            <p>{error()}</p>
          </section>
        )}
      </Show>
      {/* With a result, it comes first; the plan, cost, and progress that led to it follow as one dim line each. */}
      <Show when={props.shown.results}>{(results) => <ResultSection store={props.store} detail={detail()} results={results()} />}</Show>
      <PlanSection store={props.store} detail={detail()} plan={props.shown.plan} onEditing={setEditingPlan} />
      <Show when={costEstimate() || detail().cost_actual}>
        <CostSection estimate={costEstimate()} actual={detail().cost_actual} folded={status() !== "draft"} />
      </Show>
      <Show when={detail().progress || detail().event_count > 0}>
        <ProgressSection detail={detail()} />
      </Show>
      <Suggestions suggestions={detail().suggestions} />
    </>
  );

  return (
    <Show
      when={props.embedded}
      fallback={
        <article class="m-run">
          <PageHeader
            title={detail().question || "Untitled hill climb"}
            menuLabel={`More actions for ${detail().experiment_id}`}
            meta={meta()}
            menu={[
              { value: "back", label: "Back to hill climbs" },
              { value: "refresh", label: "Read again" },
            ]}
            onMenu={onMenu}
          >
            {actions()}
          </PageHeader>
          <div class="m-column">
            <SectionLevel value={2}>{sections()}</SectionLevel>
          </div>
        </article>
      }
    >
      <article class="m-hc-pane" aria-label="Hill climb">
        <header class="m-hc-pane-head">
          <div class="m-header-title">
            <h2>{detail().question || "Untitled hill climb"}</h2>
            <div class="m-meta">{meta()}</div>
          </div>
          <div class="m-actions">{actions()}</div>
        </header>
        <SectionLevel value={3}>{sections()}</SectionLevel>
      </article>
    </Show>
  );
}
