import { createSignal, createUniqueId, For, Show } from "solid-js";
import { Button, NumberField, Select, Textarea } from "solid-ditto";
import { CallError } from "solid-ditto/plugin-page";
import { plural } from "../format";
import type { Experiment, ExperimentPlan } from "../shared/types";
import type { PageStore } from "../store";
import { Fold } from "./Fold";
import { readPlan, safeguardWords, type PlanFacts } from "./words";
import { SectionHeading } from "./Heading";

const SPLITS = ["tune", "dev", "test"].map((split) => ({ value: split, label: split }));

/** What the plan editor holds, as its fields show it. */
interface PlanForm {
  question: string;
  split: string;
  pilot: string;
  judges: string;
  metric: string;
}

const whole = (value: string) => /^\d+$/.test(value.trim()) && Number(value) >= 1;

/** The plan in F's words: the question, the data, what is tried and what it is compared with, the
 * steps, how it is judged, the pilot, and the safeguards it runs without. */
function Facts(props: { facts: PlanFacts; ranWithout: Experiment["ran_without"] }) {
  const base = () => props.facts.arms[0];
  const judge = () => props.facts.steps.find((step) => step.type === "judge");
  return (
    <dl class="m-kv">
      <dt>Question</dt>
      <dd>{props.facts.question || <span class="m-quiet">not set yet</span>}</dd>
      <dt>Data</dt>
      <dd>
        <span class="m-mono m-break">{props.facts.dataset || "no dataset yet"}</span> · {props.facts.split || "no"} split
      </dd>
      {/* A study of steps compares them on every arm, so no arm is tried against a base. */}
      <Show
        when={props.facts.compared_steps}
        fallback={
          <>
            <dt>Try</dt>
            <dd>
              <For each={props.facts.arms.slice(1)} fallback={<span class="m-quiet">no arm to compare yet</span>}>
                {(arm) => (
                  <div>
                    <span class="m-mono">{arm.id}</span> <span class="m-quiet m-break">{arm.skill_dir ?? "no skill"}</span>
                  </div>
                )}
              </For>
            </dd>
            <dt>Compare with</dt>
            <dd>
              <Show when={base()} fallback={<span class="m-quiet">no base arm yet</span>}>
                {(arm) => (
                  <>
                    <span class="m-mono">{arm().id}</span> <span class="m-quiet m-break">{arm().skill_dir ?? "no skill"}</span>
                  </>
                )}
              </Show>
            </dd>
          </>
        }
      >
        {(compared) => (
          <>
            <dt>Compare</dt>
            <dd>
              <Show when={compared().length} fallback={<span class="m-quiet">the steps that give the scored field</span>}>
                <span class="m-mono">{compared().join(", ")}</span>
              </Show>
            </dd>
            <dt>On arms</dt>
            <dd>
              <span class="m-mono">{props.facts.arms.map((arm) => arm.id).join(", ") || "no arms yet"}</span>
            </dd>
          </>
        )}
      </Show>
      <dt>Steps</dt>
      <dd>
        <For each={props.facts.steps} fallback={<span class="m-quiet">no steps yet</span>}>
          {(step) => (
            <div>
              <span class="m-mono">{step.name}</span> · {step.type} · {step.provider || "no provider"} {step.model || "(no model yet)"}
              {step.tools ? " · uses tools in a VM" : ""}
            </div>
          )}
        </For>
      </dd>
      <dt>Judged by</dt>
      <dd>
        <Show when={judge()} fallback={<span class="m-quiet">no judge step yet</span>}>
          {(step) => (
            <>
              {plural(step().judges ?? 0, "judge")} per item, side by side and blind, on {step().metrics.join(", ") || "no metrics"}
              <Show when={props.facts.primary_metric}>; {props.facts.primary_metric} decides</Show>
            </>
          )}
        </Show>
      </dd>
      <dt>Pilot</dt>
      <dd>
        the first {plural(props.facts.pilot_items ?? 0, "item")} run every step first, and a failure stops the run there
      </dd>
      <Show when={props.ranWithout.length > 0}>
        <dt>Runs without</dt>
        <dd>
          <For each={props.ranWithout}>
            {(exception) => (
              <div>
                <strong>{safeguardWords(exception.safeguard)}</strong>: {exception.reason}
              </div>
            )}
          </For>
        </dd>
      </Show>
    </dl>
  );
}

/**
 * The plan. While the experiment is a draft it shows whole, with the problems that keep it from
 * starting, and Edit plan changes the question, split, pilot, judges, and deciding metric in the
 * same saved plan the agent writes, naming the revision the page read; when the plan changed since,
 * Golem refuses (exit 10) and the page shows the saved plan again. `onEditing` hears whether the
 * form is open. Once the experiment starts, its plan is pinned and folds to one line.
 */
export function PlanSection(props: { store: PageStore; detail: Experiment; plan: ExperimentPlan | null; onEditing?: (editing: boolean) => void }) {
  const facts = () => readPlan(props.detail.plan);
  const draft = () => props.detail.status === "draft";
  const judge = () => facts().steps.find((step) => step.type === "judge") ?? null;
  const [form, setFormSignal] = createSignal<PlanForm | null>(null);
  const setForm = (next: PlanForm | null) => {
    setFormSignal(next);
    props.onEditing?.(next !== null);
  };
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  // A study of judges says how many it compares; its arms are only the fixtures they score.
  const summary = () => {
    const { arms, split, steps, compared_steps: compared } = facts();
    const where = `${split || "no"} split`;
    if (compared) {
      // As Golem's views name them: judges, unless a draft step is among them.
      const noun = compared.some((name) => steps.find((step) => step.name === name)?.type === "draft") ? "step" : "judge";
      return `Plan · ${compared.length ? plural(compared.length, noun) : `${noun}s`} compared · ${where}`;
    }
    const tried = arms.slice(1).map((arm) => arm.id).join(", ") || "no arm";
    return `Plan · ${tried} vs ${arms[0]?.id ?? "no base"} · ${where} · ${plural(steps.length, "step")}`;
  };
  // The plan and revision the form opened on, which Save sends, so a plan the agent saved since is
  // refused rather than overwritten.
  let opened: { plan: Experiment["plan"]; revision: number } | null = null;
  const questionId = createUniqueId();
  const startEditing = () => {
    const now = facts();
    opened = { plan: props.detail.plan, revision: props.detail.plan_revision };
    setError(null);
    setForm({ question: now.question, split: now.split, pilot: String(now.pilot_items ?? ""), judges: String(judge()?.judges ?? ""), metric: now.primary_metric });
  };
  const edit = (field: keyof PlanForm, value: string) => setFormSignal({ ...form()!, [field]: value });
  const fits = () => {
    const now = form();
    return !!now && now.question.trim() !== "" && whole(now.pilot) && (!judge() || whole(now.judges));
  };
  const save = async () => {
    const now = form();
    if (!now || !opened || props.store.heldNow()) return;
    const { plan, revision } = opened;
    // Only the fields the form shows change; the rest of the plan stays as the agent saved it.
    const steps = Array.isArray(plan.steps)
      ? plan.steps.map((step) => (typeof step === "object" && step !== null && (step as { type?: unknown }).type === "judge" ? { ...step, judges: Number(now.judges) } : step))
      : plan.steps;
    const next = { ...plan, question: now.question.trim(), split: now.split, pilot_items: Number(now.pilot), primary_metric: now.metric, steps };
    setSaving(true);
    setError(null);
    try {
      await props.store.experimentAction("experiment-plan", props.detail.experiment_id, ["--revision", String(revision), JSON.stringify(next)]);
      setForm(null);
    } catch (failure) {
      if (failure instanceof CallError && failure.failure.exit_code === 10) {
        setForm(null);
        setError("The plan changed since you opened it, so nothing was saved. This is the saved plan now; edit it again.");
      } else setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setSaving(false);
    }
  };
  const problems = () => props.plan?.problems ?? [];

  return (
    <Show
      when={draft()}
      fallback={
        <section class="m-hc-line" aria-label="Plan">
          <Fold label={summary()}>
            <Facts facts={facts()} ranWithout={props.detail.ran_without} />
          </Fold>
        </section>
      }
    >
      <section class="m-panel" aria-label="Plan">
        <SectionHeading>Plan</SectionHeading>
        <Show when={error()}>
          {(message) => (
            <p class="m-error" role="alert">
              {message()}
            </p>
          )}
        </Show>
        <Show
          when={form()}
          fallback={
            <>
              <Facts facts={facts()} ranWithout={props.detail.ran_without} />
              <Show when={problems().length > 0}>
                <div class="m-sub">
                  <p>
                    <span class="m-warning">Needs fixing before it can start</span> · Problems · {problems().length}
                  </p>
                  <ul class="m-list">
                    <For each={problems()}>
                      {(problem) => (
                        <li>
                          {problem.message} <span class="m-quiet m-mono">{problem.code}</span>
                        </li>
                      )}
                    </For>
                  </ul>
                </div>
              </Show>
              <div class="m-actions">
                <Button disabled={props.store.held()} onClick={startEditing}>
                  Edit plan
                </Button>
              </div>
            </>
          }
        >
          {(now) => (
            <div class="m-hc-form">
              {/* Ditto's Textarea names itself without a visible label, so the form draws one as its fields do. */}
              <div class="pt-field">
                <label class="pt-field-label" for={questionId}>
                  Question
                </label>
                <div class="pt-field-control">
                  <Textarea id={questionId} label="Question" rows={2} grow value={now().question} onInput={(event) => edit("question", event.currentTarget.value)} />
                </div>
              </div>
              <Select label="Split" options={SPLITS} value={now().split} onChange={(event) => edit("split", event.currentTarget.value)} />
              <NumberField label="Pilot items" min={1} step={1} value={now().pilot} onInput={(event) => edit("pilot", event.currentTarget.value)} />
              <Show when={judge()}>
                {(step) => (
                  <>
                    <NumberField label="Judges per item" min={1} step={1} value={now().judges} onInput={(event) => edit("judges", event.currentTarget.value)} />
                    <Show when={step().metrics.length > 0}>
                      <Select
                        label="Deciding metric"
                        options={step().metrics.map((metric) => ({ value: metric, label: metric }))}
                        value={now().metric}
                        onChange={(event) => edit("metric", event.currentTarget.value)}
                      />
                    </Show>
                  </>
                )}
              </Show>
              <div class="m-actions">
                {/* Plain, as Start in the header stays the screen's one primary action. */}
                <Button disabled={saving() || props.store.held() || !fits()} onClick={() => void save()}>
                  Save plan
                </Button>
                <Button onClick={() => setForm(null)}>Cancel editing</Button>
              </div>
            </div>
          )}
        </Show>
      </section>
    </Show>
  );
}
