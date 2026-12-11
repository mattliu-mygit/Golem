import { createSignal, For, Show, untrack } from "solid-js";
import { Button, CopyButton, Select, TextField } from "solid-ditto";
import { ViewBlock, type View } from "solid-ditto/viz";
import { createFeedback, FeedbackLine } from "../feedback";
import { signed } from "../format";
import { plural } from "../run/words";
import type { ArmDiff, Experiment, ExperimentComparison, ExperimentResults, ExperimentView } from "../shared/types";
import type { PageStore } from "../store";
import { Fold } from "./Fold";
import { ResultCharts } from "./ResultCharts";
import type { VizResults } from "./vizTypes";
import { folderName, readPlan, safeguardWords } from "./words";

/** What skill-install prints: the SKILL.md it wrote, the backup of the folder it replaced (none
 * when there was no folder), and a shell command that undoes the install. */
interface Installed {
  skill: string;
  backup: string | null;
  undo: string;
}

/** The names skill-install takes for --name and --label, as crates/golem/src/experiments/plan.rs
 * `ID` checks them. */
const NAME = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/;

/** Each arm's words and color beside its interval: green beats the base, red worse, else neutral. */
function clearsWords(arm: ArmDiff, base: string): { words: string; class: string } {
  if (arm.clears === "up") return { words: `beats ${base}`, class: "m-good" };
  if (arm.clears === "down") return { words: `worse than ${base}`, class: "m-failed" };
  return { words: "within noise", class: "m-quiet" };
}

/** One row per arm: its difference from the base with its 95% range, gray unless the range clears
 * zero, on an axis wide enough for every range. */
function DiffChart(props: { comparison: ExperimentComparison }) {
  const reach = () => Math.max(0.5, Math.ceil(Math.max(...props.comparison.arms.flatMap((arm) => [Math.abs(arm.lo), Math.abs(arm.hi)])) * 10) / 10);
  const at = (value: number) => ((value + reach()) / (2 * reach())) * 100;
  return (
    <div class="m-chart">
      <div class="m-chart-axis" aria-hidden="true">
        <span>{signed(-reach())}</span>
        <span>0 = same as {props.comparison.base}</span>
        <span>{signed(reach())}</span>
      </div>
      <ul class="m-chart-rows" aria-label={`Each arm against ${props.comparison.base}`}>
        <For each={props.comparison.arms}>
          {(arm) => (
            <li class="m-chart-row">
              <span class="m-mono">{arm.arm}</span>
              <span class="m-chart-track" aria-hidden="true">
                <i class="m-chart-zero" />
                <i class={`m-chart-range m-chart-${arm.clears}`} style={{ left: `${at(arm.lo)}%`, width: `${at(arm.hi) - at(arm.lo)}%` }} />
                <i class={`m-chart-dot m-chart-${arm.clears}`} style={{ left: `${at(arm.delta)}%` }} />
              </span>
              <span class={clearsWords(arm, props.comparison.base).class}>
                {signed(arm.delta)} ({signed(arm.lo)} to {signed(arm.hi)}) {clearsWords(arm, props.comparison.base).words}
                {arm.accepted ? " · accepted" : ""}
              </span>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

/**
 * Install: writes the SKILL.md an accepted arm was tested with to ~/.claude/skills/<name>/, after
 * Prompting Time's confirmation, which shows the backup path; then says where the backup went and
 * the command that undoes it.
 */
function Install(props: { store: PageStore; detail: Experiment; results: ExperimentResults }) {
  const skillDir = (arm: string) => readPlan(props.detail.plan).arms.find((found) => found.id === arm)?.skill_dir ?? "";
  // The form starts on the first accepted arm, and keeps what the user typed while the result is
  // read again.
  const [arm, setArm] = createSignal(untrack(() => props.results.accepted[0] ?? ""));
  const [name, setName] = createSignal(untrack(() => folderName(skillDir(arm()))));
  const [label, setLabel] = createSignal(untrack(arm));
  const [installed, setInstalled] = createSignal<Installed | null>(null);
  const feedback = createFeedback();
  const pick = (next: string) => {
    setArm(next);
    setName(folderName(skillDir(next)));
    setLabel(next);
  };
  const install = () => {
    if (props.store.heldNow() || feedback.busy()) return;
    void feedback.run(`Installing ${arm()}…`, async () => {
      const done = (await props.store.experimentAction("skill-install", props.detail.experiment_id, ["--arm", arm(), "--name", name(), "--label", label()])) as Installed;
      setInstalled(done);
      return {};
    });
  };
  return (
    <div class="m-sub">
      <h4>Install</h4>
      <Show
        when={installed()}
        fallback={
          <>
            <Show when={props.results.accepted.length > 1}>
              <Select
                label="Arm"
                options={props.results.accepted.map((accepted) => ({ value: accepted, label: accepted }))}
                value={arm()}
                onChange={(event) => pick(event.currentTarget.value)}
              />
            </Show>
            <div class="m-grid">
              <TextField label="Skill name" hint="the folder under ~/.claude/skills" value={name()} onInput={(event) => setName(event.currentTarget.value)} />
              <TextField label="Backup label" hint="names the backup folder" value={label()} onInput={(event) => setLabel(event.currentTarget.value)} />
            </div>
            <p class="m-quiet">
              Writes {arm()}'s SKILL.md to <span class="m-mono m-break">~/.claude/skills/{name() || "<name>"}/</span> after copying the folder there to{" "}
              <span class="m-mono m-break">~/.claude/skill-backups/&lt;date&gt;-before-{label() || "<label>"}/</span>.
            </p>
            <div class="m-actions">
              <Button variant="primary" disabled={props.store.held() || feedback.pending() || !NAME.test(name()) || !NAME.test(label())} onClick={install}>
                Install
              </Button>
            </div>
          </>
        }
      >
        {(done) => (
          <>
            <p>
              <span class="m-good">Installed</span> {arm()} as <span class="m-mono m-break">{done().skill}</span>
            </p>
            <p class="m-quiet">
              <Show when={done().backup} fallback="There was no skill by that name, so nothing was backed up.">
                {(backup) => (
                  <>
                    Backup of the skill it replaced: <span class="m-mono m-break">{backup()}</span>
                  </>
                )}
              </Show>
            </p>
            <p class="m-actions">
              <span>
                Undo: <code class="m-mono m-break">{done().undo}</code>
              </span>
              <CopyButton content={done().undo} label="Copy undo command" />
            </p>
          </>
        )}
      </Show>
      <FeedbackLine feedback={feedback} />
    </div>
  );
}

/**
 * Chart views in Ditto's format, each checked as it is drawn: one an agent attached that Ditto
 * can't draw shows its problems instead. They draw compact, since the chat page's side panel is
 * narrow; `onOpenLarger` draws a view full in the page's own larger place, and without it
 * Maximize opens Ditto's dialog.
 */
function Views(props: { views: ExperimentView[]; onOpenLarger?: (view: View) => void }) {
  return (
    <For each={props.views} keyed={(entry) => entry.id}>
      {(entry) => <ViewBlock source={JSON.stringify(entry().view)} mode="compact" onOpenLarger={props.onOpenLarger} />}
    </For>
  );
}

/**
 * The result. When the plan ranks steps, the answer is the views Golem built from the
 * leaderboard (the ranking, and the ladder against a known order), in place of the arms'
 * difference from the base, whose arms are then fixtures. When it compares arms, the verdict in
 * words comes first, what it was measured on, then each arm's difference from the base (Golem's
 * intervals view when the result has it), a rough look per source, and the charts. Then the
 * views the agent attached, the items the judges disagreed on most in a fold, and, for a finished
 * experiment whose arms could be installed, Install for an arm the accept rule took.
 */
export function ResultSection(props: { store: PageStore; detail: Experiment; results: ExperimentResults; onOpenLarger?: (view: View) => void }) {
  const results = () => props.results;
  const views = (source: ExperimentView["source"]) => (results().views ?? []).filter((entry) => entry.source === source);
  const bySource = () =>
    (results().comparison?.by_source ?? [])
      .map((source) => `${source.source}: ${source.arms.map((arm) => `${arm.arm} ${signed(arm.delta)} (n=${arm.n})`).join(", ")}`)
      .join(" · ");
  const measured = () => (
    <>
      <p class="m-quiet">
        On {results().primary_metric} · {results().split} split · {results().calls.succeeded} of {plural(results().calls.total, "call")} succeeded
        <Show when={results().status === "failed"}> · partial: the experiment stopped before every call finished</Show>
      </p>
      <Show when={results().ran_without.length > 0}>
        <p>
          Ran without{" "}
          {results()
            .ran_without.map((exception) => `${safeguardWords(exception.safeguard)} (${exception.reason})`)
            .join("; ")}
        </p>
      </Show>
    </>
  );
  const arms = () => (
    <Show when={results().comparison} fallback={<p>No comparison: {results().error ?? "the judges scored no item for both an arm and the base"}.</p>}>
      {(comparison) => (
        <>
          <p class="m-hc-verdict">{comparison().verdict}</p>
          {measured()}
          <ResultCharts
            results={results() as VizResults}
            comparison={comparison()}
            summary={() => (
              <>
                <Show when={views("golem").length > 0} fallback={<DiffChart comparison={comparison()} />}>
                  <Views views={views("golem")} onOpenLarger={props.onOpenLarger} />
                </Show>
                <Show when={bySource()}>{(text) => <p class="m-quiet">By source, a rough look: {text()}</p>}</Show>
              </>
            )}
          />
        </>
      )}
    </Show>
  );
  return (
    <section class="m-panel" aria-label="Result">
      <h3>Result</h3>
      <Show when={results().compare?.subject === "steps"} fallback={arms()}>
        <Show when={views("golem").length > 0} fallback={<p>No ranking: {results().error ?? `no step has a score on ${results().primary_metric} yet`}.</p>}>
          <Views views={views("golem")} onOpenLarger={props.onOpenLarger} />
        </Show>
        {measured()}
      </Show>
      <Show when={views("agent").length > 0}>
        <section class="m-sub" aria-label="Added by the agent">
          <h4>Added by the agent</h4>
          <Views views={views("agent")} onOpenLarger={props.onOpenLarger} />
        </section>
      </Show>
      <Show when={results().disagreements.length > 0}>
        <Fold label={`Most disagreed items · ${results().disagreements.length}`}>
          <ul class="m-list">
            <For each={results().disagreements}>
              {(item) => (
                <li>
                  <span class="m-mono">{item.item}</span>
                  <span class="m-quiet">
                    {" "}
                    · {item.source} · judges differ by {item.spread}
                  </span>
                  <div class="m-quiet">
                    {Object.entries(item.scores)
                      .map(([arm, scores]) => `${arm} ${scores.join(", ")}`)
                      .join(" · ")}
                  </div>
                </li>
              )}
            </For>
          </ul>
        </Fold>
      </Show>
      {/* A result from before install_relevant existed compared arms, so Install applies. */}
      <Show when={results().status === "done" && results().install_relevant !== false}>
        <Show
          when={results().accepted.length > 0}
          fallback={<p class="m-quiet">No arm cleared the accept rule on {results().primary_metric}, so there is nothing to install.</p>}
        >
          <Install store={props.store} detail={props.detail} results={results()} />
        </Show>
      </Show>
    </section>
  );
}
