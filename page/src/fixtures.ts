import type {
  ArmDiff,
  Experiment,
  ExperimentCallList,
  ExperimentCard,
  ExperimentComparison,
  ExperimentCostActual,
  ExperimentCostEstimate,
  ExperimentPlan,
  ExperimentView,
} from "./shared/types";
import type { ChatItem, ChatState, ContextUsage } from "solid-ditto/chat";

type QueueItem = ChatState["queue"][number];
import type { ChatCard, ChatDetail } from "./hillclimb/chatTypes";
import builtViews from "./hillclimb/golem-views.gen.json";
import { CLEAR_WIN, disagreementsOf, NOISE, WORSE, type ClimbData } from "./hillclimb/vizFixtures";
import type { VizResults } from "./hillclimb/vizTypes";
import type { ProviderCheck } from "./actions";

// Invented provider checks, settings, hill climbs, and chats in the shapes `bin/golem` prints, for
// development and tests.

export function providerCheck(): ProviderCheck {
  return {
    format: 1,
    checked_at: "2026-11-26T18:00:00+00:00",
    providers: [
      { id: "claude", title: "Claude", state: "signed_in", detail: null },
      { id: "codex", title: "Codex", state: "signed_out", detail: "Not logged in" },
      { id: "devin", title: "Devin", state: "signed_in", detail: null },
      { id: "cursor", title: "Cursor", state: "not_installed", detail: "agent is not on PATH" },
    ],
  };
}

/** What get-settings prints with nothing saved but a sandbox runtime: the schema's defaults. */
export function settings(): Record<string, unknown> {
  return {
    run_db: "",
    sandbox_runtime: "/Users/me/smol-runtime.json",
    otel_export: "off",
    otel_export_content: "off",
    chat_harness: "devin",
    chat_level: "full",
    chat_harness_model: "",
    chat_harness_command: [],
  };
}

// Invented hill climbs in the shapes `experiments`, `experiment-status`, `experiment-plan`, and
// `experiment-results` print (crates/golem/src/experiments/actions.rs).

const EXPERIMENTS = "/Users/me/.local/state/golem/experiments";

const VERDICT = "labeled vs base: +0.22 (95% range +0.05 to +0.40), beats base\nterse vs base: −0.05 (95% range −0.20 to +0.10), within noise";
const NOISE_VERDICT = "checklist vs base: +0.11 (95% range −0.08 to +0.30), within noise";
const WORSE_VERDICT = "fewer vs base: −0.38 (95% range −0.56 to −0.19), worse than base";

/** A running hill climb, a draft, a finished one that beats the base, one whose pilot failed, and
 * two older finished ones, within noise and worse than the base, newest first. */
export function experimentCards(): ExperimentCard[] {
  return [
    { experiment_id: "exp-0000run1", status: "running", created_at: "2026-12-04T18:00:00+00:00", question: "Does stating the point first help drafts?", split: "dev", verdict: null },
    { experiment_id: "exp-000draft", status: "draft", created_at: "2026-12-04T17:00:00+00:00", question: "Do labeled examples help drafts reach your point?", split: "tune", verdict: null },
    { experiment_id: "exp-0000done", status: "done", created_at: "2026-12-04T16:00:00+00:00", question: "Do past replies help drafts sound like you?", split: "tune", verdict: VERDICT },
    { experiment_id: "exp-0000fail", status: "failed", created_at: "2026-12-04T15:00:00+00:00", question: "Does a shorter skill keep the gain?", split: "tune", verdict: null },
    { experiment_id: "exp-00noise1", status: "done", created_at: "2026-12-04T14:00:00+00:00", question: "Does a checklist help drafts reach your point?", split: "tune", verdict: NOISE_VERDICT },
    { experiment_id: "exp-00worse1", status: "done", created_at: "2026-12-04T13:00:00+00:00", question: "Do fewer rules keep drafts in your voice?", split: "tune", verdict: WORSE_VERDICT },
  ];
}

/** Each hill climb's arms after the base, with the skill folder each was tested with. */
const ARMS: Record<string, [string, string][]> = {
  "exp-00noise1": [["checklist", "checklist"]],
  "exp-00worse1": [["fewer", "fewer-rules"]],
};

/** A valid plan: a base and two arms (one for the older finished ones), a draft step, and two
 * judges on reasoning and wording. */
export function experimentPlan(card: ExperimentCard): Record<string, unknown> {
  const folder = `${EXPERIMENTS}/${card.experiment_id}`;
  if (card.experiment_id === "exp-think001") return thinkingStudyPlan(card, folder);
  const arms = ARMS[card.experiment_id] ?? [
    ["labeled", "matt-voice"],
    ["terse", "terse"],
  ];
  return {
    question: card.question,
    dataset: `${folder}/data`,
    split: card.split,
    arms: [{ id: "base", skill_dir: `${folder}/skills/base` }, ...arms.map(([id, dir]) => ({ id, skill_dir: `${folder}/skills/${dir}` }))],
    steps: [
      { name: "draft", type: "draft", provider: "claude", model: "claude-sonnet-5" },
      { name: "judge", type: "judge", provider: "devin", model: "claude-opus-5-5-medium", judges: 2, metrics: ["reasoning", "wording"] },
    ],
    primary_metric: "reasoning",
    pilot_items: 2,
  };
}

const armDiff = (arm: string, delta: number, lo: number, hi: number, accepted: boolean, n = 12, baseMean = 3): ArmDiff => ({
  arm,
  n,
  mean: baseMean + delta,
  delta,
  lo,
  hi,
  clears: lo > 0 ? "up" : hi < 0 ? "down" : "none",
  accepted,
});

/** exp-0000done: labeled beats the base on reasoning and is accepted; terse is within noise.
 * exp-00noise1: checklist is within noise. exp-00worse1: fewer is worse than the base. */
function comparison(card: ExperimentCard): ExperimentComparison {
  const compared = (arms: ArmDiff[], by_source: ExperimentComparison["by_source"], verdict: string) => ({ metric: "reasoning", base: "base", arms, by_source, verdict });
  if (card.experiment_id === "exp-00noise1")
    return compared(
      [armDiff("checklist", 0.11, -0.08, 0.3, false, 9, 3.17)],
      [
        { source: "github", arms: [armDiff("checklist", 0, -0.3, 0.3, false, 5, 3.2)] },
        { source: "slack", arms: [armDiff("checklist", 0.25, -0.05, 0.55, false, 4, 3.13)] },
      ],
      NOISE_VERDICT,
    );
  if (card.experiment_id === "exp-00worse1") return compared([armDiff("fewer", -0.38, -0.56, -0.19, false, 8, 3.13)], [], WORSE_VERDICT);
  return compared(
    [armDiff("labeled", 0.22, 0.05, 0.4, true), armDiff("terse", -0.05, -0.2, 0.1, false)],
    [
      { source: "github", arms: [armDiff("labeled", 0.3, 0.02, 0.55, true, 6), armDiff("terse", -0.1, -0.35, 0.15, false, 6)] },
      { source: "slack", arms: [armDiff("labeled", 0.14, -0.1, 0.38, false, 6), armDiff("terse", 0, -0.2, 0.2, false, 6)] },
    ],
    VERDICT,
  );
}

/** A finished hill climb's per-item scores and call times. */
const climbOf = (card: ExperimentCard): ClimbData => (card.experiment_id === "exp-00noise1" ? NOISE : card.experiment_id === "exp-00worse1" ? WORSE : CLEAR_WIN);

/** How many of a finished hill climb's calls succeeded and failed. */
function callCounts(card: ExperimentCard) {
  const calls = climbOf(card).calls_detail;
  const failed = calls.filter((call) => call.status === "failed").length;
  return { succeeded: calls.length - failed, failed, total: calls.length };
}

const event = (sequence: number, at: string, phase: string, message: string) => ({ sequence, at: `2026-12-04T${at}+00:00`, phase, message });

/** What experiment-status prints for the card: the running one has 10 of 24 calls succeeded and 1
 * failed, the finished ones their comparison and their calls' counts, and the failed one the
 * pilot's failure. */
export function experiment(card: ExperimentCard, plan = experimentPlan(card), plan_revision = 1): Experiment {
  const counts = callCounts(card);
  const progress =
    card.status === "running"
      ? { phase: "running", total_calls: 24, pilot_items: 2, succeeded: 10, failed: 1 }
      : card.status === "done"
        ? { phase: "running", total_calls: counts.total, pilot_items: 2, succeeded: counts.succeeded, failed: counts.failed }
        : card.status === "failed"
          ? { phase: "pilot", total_calls: 24, pilot_items: 2, succeeded: 3, failed: 1 }
          : null;
  const pilot = [event(1, "18:00:05", "pilot_started", "Pilot: 2 of 8 items through every step and arm")];
  const events =
    card.status === "running"
      ? [
          ...pilot,
          event(2, "18:01:10", "pilot_passed", "Pilot passed"),
          event(3, "18:01:11", "running", "Full run: 6 more items"),
          event(4, "18:02:40", "call_failed", "draft terse i05 failed: the answer didn't match its schema after 3 tries"),
        ]
      : card.status === "done"
        ? [...pilot, event(2, "18:01:10", "pilot_passed", "Pilot passed"), event(3, "18:01:11", "running", "Full run: 6 more items"), event(4, "18:06:00", "done", `Done: ${counts.succeeded} calls succeeded`)]
        : card.status === "failed"
          ? [...pilot, event(2, "18:00:50", "pilot_failed", "The pilot failed, so the full run didn't start: judge i01: provider error (spend cap)")]
          : [];
  return {
    format: 1,
    experiment_id: card.experiment_id,
    status: card.status,
    created_at: card.created_at,
    question: card.question,
    plan_revision,
    plan,
    progress,
    error: card.status === "failed" ? "The pilot failed, so the full run didn't start: judge i01: provider error (spend cap)" : null,
    events,
    event_count: events.length,
    comparison: card.status === "done" ? comparison(card) : null,
    ran_without: [],
    suggestions: [],
    cost_estimate: card.status === "draft" ? null : costEstimate(),
    cost_actual: costActual(card),
  };
}

/** What experiment-plan prints for the card's plan: valid, with no problems, and its cost estimate. */
export function experimentPlanView(card: ExperimentCard, plan = experimentPlan(card), plan_revision = 1): ExperimentPlan {
  return { format: 1, experiment_id: card.experiment_id, status: card.status, folder: `${EXPERIMENTS}/${card.experiment_id}`, plan_revision, plan, valid: true, problems: [], cost_estimate: costEstimate() };
}

/** The cost estimate of a three-arm plan over 8 items: the Claude draft's 24 calls priced, the
 * Devin judges' 16 calls billed by Devin. */
export function costEstimate(): ExperimentCostEstimate {
  return {
    summary: "Estimate, not a quote: 40 model calls, about 62k–310k tokens; $0.31–$1.42 at API list prices for 24 of them; 16 are billed by Devin in ACUs, not estimated.",
    calls: 40,
    tokens: { low: 62000, high: 310000 },
    usd: { low: 0.31, high: 1.42 },
    priced_calls: 24,
    steps: [
      {
        step: "draft",
        provider: "claude",
        model: "claude-sonnet-5",
        calls: 24,
        input_tokens: { low: 36000, high: 45000 },
        output_tokens: { low: 7200, high: 90000 },
        output_basis: "300–3k per call, Golem's default for a draft or custom answer until past calls record usage",
        usd: { low: 0.31, high: 1.42 },
        billing: "API list price $2 in, $10 out per million tokens (anthropic, checked 2026-12-09)",
      },
      {
        step: "judge",
        provider: "devin",
        model: "claude-opus-5-5-medium",
        calls: 16,
        input_tokens: { low: 17200, high: 135000 },
        output_tokens: { low: 1600, high: 40000 },
        output_basis: "100–2k per call, Golem's default for a judge answer until past calls record usage",
        usd: null,
        billing: "billed by Devin in ACUs, not estimated",
      },
    ],
    assumptions: [
      "Calls: every item through every arm for draft and custom steps, and every item once per judge for the judge step. The pilot's items are part of the full run, not extra.",
      "Dollars are API list prices. Claude Code or Codex signed in with a subscription bills that plan instead, so then this is what the same calls would cost on the API.",
    ],
  };
}

/** What a started card's finished calls spent: the Claude drafts reported usage, the Devin judges
 * none; a running one counts so far. */
export function costActual(card: ExperimentCard): ExperimentCostActual | null {
  if (card.status === "draft") return null;
  const running = card.status === "running";
  const drafts = running ? 10 : 24;
  const usd = running ? 0.24 : 0.58;
  const tokens = running ? 21000 : 50400;
  const judges = running ? 1 : 16;
  return {
    summary: `${running ? "Actual so far" : "Actual"}: $${usd.toFixed(2)} (Claude Code's figure at API prices) and ${Math.round(tokens / 1000)}k tokens for the ${drafts} of ${drafts + judges} finished calls that reported usage; only Claude reports it to Golem.`,
    calls: drafts + judges,
    reported: drafts,
    input_tokens: tokens - drafts * 600,
    output_tokens: drafts * 600,
    usd,
    steps: [
      { step: "draft", calls: drafts, reported: drafts, input_tokens: tokens - drafts * 600, output_tokens: drafts * 600, usd },
      { step: "judge", calls: judges, reported: 0, input_tokens: 0, output_tokens: 0, usd: null },
    ],
  };
}

/** What experiment-results prints for the finished card, with the newer fields the charts read:
 * every item's scores. */
export function experimentResults(card: ExperimentCard): VizResults {
  const shown = comparison(card);
  const climb = climbOf(card);
  return {
    format: 1,
    experiment_id: card.experiment_id,
    status: card.status,
    question: card.question,
    split: card.split,
    base: "base",
    primary_metric: "reasoning",
    comparison: shown,
    accepted: shown.arms.filter((arm) => arm.accepted).map((arm) => arm.arm),
    // exp-0000done keeps the two items its tests name; the others pick theirs as the server does.
    disagreements:
      climb === CLEAR_WIN
        ? [
            { item: "i04", source: "slack", spread: 3, scores: { base: [2, 5], labeled: [4, 4], terse: [3, 3] } },
            { item: "i07", source: "github", spread: 2, scores: { base: [3, 3], labeled: [3, 5], terse: [2, 3] } },
          ]
        : disagreementsOf(climb.items),
    calls: callCounts(card),
    ran_without: [],
    skill_snapshots: { base: "4f".repeat(32), labeled: "a1".repeat(32), terse: "c7".repeat(32) },
    error: null,
    item_scores: climb.items,
  };
}

/** What experiment-calls prints for the finished card: every call's time and outcome. */
export function experimentCalls(card: ExperimentCard): ExperimentCallList {
  return { format: 1, experiment_id: card.experiment_id, calls: climbOf(card).calls_detail as ExperimentCallList["calls"] };
}

/** A finished judge study: the plan ranks three judge steps by how many rung pairs of a known
 * order they score in order, so the arms are fixtures and nothing installs. */
export function judgeStudyCard(): ExperimentCard {
  return { experiment_id: "exp-judges01", status: "done", created_at: "2026-12-04T20:00:00+00:00", question: "Which judge orders the rungs best?", split: "tune", verdict: VERDICT };
}

/** A view an agent attached with experiment-view-add. */
export const AGENT_TABLE_VIEW: ExperimentView = {
  id: "view-1a2b3c4d",
  source: "agent",
  view: {
    ditto_view: 1,
    kind: "table",
    title: "Ties per judge",
    summary: "Only the panel ties every rung.",
    data: { columns: [{ label: "Judge" }, { label: "Ties" }], rows: [["m (j_a)", 1], ["m (j_b)", 0], ["panel", 10]] },
  },
};

/** What experiment-results prints for judgeStudyCard: the leaderboard with one metric (a plan
 * listing `metrics: ["pairwise_order"]`), the views Golem builds for it
 * (crates/golem/src/experiments/views.rs, as its pairwise-order test ranks them), and the
 * agent's table. These fixture views are `ditto_view` 1; the `ditto_view` 2 views Golem builds now
 * are in hillclimb/golem-views.gen.json, which views.test.tsx checks with Ditto's validator. */
export function judgeStudyResults(card: ExperimentCard): VizResults {
  const note = "95% ranges come from resampling items (4,000 resamples); agreement's from the Wilson interval.";
  const metric = { label: "rung pairs ordered right", unit: "share", better: "higher" as const };
  const order = [["best", "same"], ["mid"], ["worst"]];
  return {
    ...experimentResults(card),
    accepted: [],
    compare: { subject: "steps", subjects: ["judge", "j_a", "j_b"], against: { kind: "known_order", order }, metric: "pairwise_order", metrics: ["pairwise_order"], score_field: "closeness" },
    leaderboard: {
      subject: "steps",
      metric: { id: "pairwise_order", ...metric },
      metrics: [{ id: "pairwise_order", ...metric }],
      metric_default: "pairwise_order",
      reference: { kind: "known_order", label: "the known order", value: null },
      rows: [
        { id: "j_a", label: "m (j_a)", provider: "devin", model: "m", value: 0.93, interval: [0.8, 1], n: 2, verdict: "good", words: "best", detail: { right: 9, ties: 1, wrong: 0 }, by_metric: { pairwise_order: { value: 0.93, interval: [0.8, 1], n: 2, rank_range: [1, 2], tone: "inconclusive" } } },
        { id: "j_b", label: "m (j_b)", provider: "devin", model: "m", value: 0.9, interval: [0.8, 1], n: 2, verdict: "good", words: "within noise of the best", detail: { right: 9, ties: 0, wrong: 1 }, by_metric: { pairwise_order: { value: 0.9, interval: [0.8, 1], n: 2, rank_range: [1, 2], tone: "inconclusive" } } },
        { id: "judge", label: "panel", provider: "devin", model: "panel", value: 0, interval: [0, 0], n: 2, verdict: "bad", words: "behind the best", detail: { right: 0, ties: 10, wrong: 0 }, by_metric: { pairwise_order: { value: 0, interval: [0, 0], n: 2, rank_range: [3, 3], tone: "worse" } } },
      ],
    },
    ladder: {
      field: "closeness",
      arms: ["best", "same", "mid", "worst"],
      order,
      rows: [
        { id: "j_a", label: "m (j_a)", values: { best: 4.5, same: 5, mid: 3.5, worst: 1 } },
        { id: "j_b", label: "m (j_b)", values: { best: 5, same: 4.5, mid: 2, worst: 1.5 } },
        { id: "judge", label: "panel", values: { best: 3, same: 3, mid: 3, worst: 3 } },
      ],
    },
    views: [
      {
        id: "golem-ranking",
        source: "golem",
        view: {
          ditto_view: 1,
          kind: "ranking",
          title: "Steps by rung pairs ordered right",
          summary: "m (j_a) ranks first at 0.93 and panel last at 0.00. 2 of 3 steps are within noise of the best, over 2 items.",
          metric,
          note,
          data: {
            rows: [
              { id: "j_a", label: "m (j_a)", value: 0.93, n: 2, tone: "good", words: "best", lo: 0.8, hi: 1 },
              { id: "j_b", label: "m (j_b)", value: 0.9, n: 2, tone: "good", words: "within noise of the best", lo: 0.8, hi: 1 },
              { id: "judge", label: "panel", value: 0, n: 2, tone: "bad", words: "behind the best", lo: 0, hi: 0 },
            ],
          },
        },
      },
      {
        id: "golem-ladder",
        source: "golem",
        view: {
          ditto_view: 1,
          kind: "ladder",
          title: "Each step's mean closeness per rung of the known order",
          summary: "Mean closeness per arm, best rung first; a lower rung scored above a higher one is out of order. m (j_a) leads by rung pairs ordered right.",
          metric: { label: "closeness", better: "higher" },
          data: {
            order,
            members: [
              { id: "j_a", values: { best: 4.5, same: 5, mid: 3.5, worst: 1 }, label: "m (j_a)" },
              { id: "j_b", values: { best: 5, same: 4.5, mid: 2, worst: 1.5 }, label: "m (j_b)" },
              { id: "judge", values: { best: 3, same: 3, mid: 3, worst: 3 }, label: "panel" },
            ],
          },
        },
      },
      AGENT_TABLE_VIEW,
    ],
    install_relevant: false,
  };
}

// Invented chats with the orchestrator agent in the shapes `chats` and `chat-read` print
// (crates/golem/src/chat/actions.rs).

/** A new chat with nothing in it yet, a chat waiting on a permission answer beside its running hill
 * climb, and an older chat whose three hill climbs are done, worse than the base, within noise,
 * and beating it, newest first. The failed hill climb is from no chat. */
export function chatCards(): ChatCard[] {
  return [
    { chat_id: "chat-0000new", created_at: "2026-12-04T19:00:00+00:00", harness: "devin", status: "idle", title: "", experiments: [] },
    {
      chat_id: "chat-000ask1",
      created_at: "2026-12-04T18:30:00+00:00",
      harness: "devin",
      status: "needs_you",
      title: "Make agents reply in Slack and on GitHub the way I would",
      experiments: ["exp-0000run1", "exp-000draft"],
    },
    {
      chat_id: "chat-000done",
      created_at: "2026-12-04T12:30:00+00:00",
      harness: "claude",
      status: "idle",
      title: "Do past replies help drafts sound like me?",
      experiments: ["exp-0000done", "exp-00noise1", "exp-00worse1"],
    },
  ];
}

/** Milliseconds since the epoch of `time` on the fixtures' day, as eevee-chat's items carry it. */
const at = (time: string) => Date.parse(`2026-12-04T${time}+00:00`);

/** What the agent and the user said in the chat so far, in eevee-chat's format. */
export function chatItems(card: ChatCard): ChatItem[] {
  if (card.chat_id === "chat-000ask1")
    return [
      { kind: "user", id: "u1", text: card.title, at: at("18:30:00") },
      {
        kind: "assistant",
        id: "a1",
        text: "I found 2,410 past situations where you replied, and two skills that shape replies. I planned a first test on the right: stating the point before drafting, on 12 dev items.",
        streaming: false,
      },
      { kind: "step", id: "s1", tool: "other", title: "mcp__golem__experiment_new", detail: null, status: "completed", started_at: at("18:31:00") },
      { kind: "step", id: "s2", tool: "read", title: "Read ~/notes/voice-corpus/answers", detail: null, status: "failed", started_at: at("18:31:05") },
      {
        kind: "approval",
        id: "req-7",
        title: "Run gh api repos/acme/app/pulls/12/comments",
        detail: null,
        options: [
          { option_id: "allow-once", label: "Allow once", kind: "allow_once" },
          { option_id: "allow-always", label: "Always allow", kind: "allow_always" },
          { option_id: "reject-once", label: "Reject", kind: "reject_once" },
        ],
        status: "waiting",
        answer: null,
      },
    ];
  if (card.chat_id === "chat-000done")
    return [
      { kind: "user", id: "u1", text: card.title, at: at("15:30:00") },
      { kind: "step", id: "s1", tool: "other", title: "mcp__golem__experiment_status", detail: null, status: "completed", started_at: at("15:31:00") },
      { kind: "assistant", id: "a1", text: "Done: labeled beat the base, +0.22 (range +0.05 to +0.40). Install it from the result on the right.", streaming: false },
      { kind: "ended", id: "e1", reason: "completed", error: null },
      { kind: "note", id: "n1", text: "Golem restarted during this turn, so it stopped." },
    ];
  return [];
}

/** How full the first chat's agent's context is, with its last turn's and the chat's tokens, as
 * eevee-chat's `context` says them (Ditto's ContextUsage; its ChatState names only the first three). */
const ASK1_CONTEXT: ContextUsage = {
  used: 53_000,
  window: 1_000_000,
  compacts_at: 500_000,
  last_turn: { input: 120, cache_read: 40_000, cache_write: 900, output: 300 },
  turns_total: { input: 5_000, cache_read: 90_000, cache_write: 2_000, output: 1_200 },
};

/** What chat-read prints for the chat with `items` and `queue`. */
export function chatDetail(card: ChatCard, items = chatItems(card), queue: QueueItem[] = [], queueHeld = false): ChatDetail {
  const first = items.find((entry) => entry.kind === "user");
  return {
    chat_id: card.chat_id,
    title: first?.kind === "user" ? first.text.split(/\s+/).filter(Boolean).join(" ") : "",
    created_at: card.created_at,
    harness: card.harness,
    choice: card.harness === "devin" || card.harness === "claude" || card.harness === "codex" ? { ai: card.harness } : null,
    level: card.harness === "devin" || card.harness === "claude" ? "full" : null,
    experiments: card.experiments,
    chat: { format: 1, id: `000000000000000000000000${card.chat_id.slice(5)}`, status: card.status, items, queue, queue_held: queueHeld, context: card.chat_id === "chat-000ask1" ? ASK1_CONTEXT : null },
  };
}

// A judge study the dev host adds, so its chat pages show a result Golem draws as ditto_view 2
// views (hillclimb/golem-views.gen.json, which Golem built for its step-study test) beside the arm
// comparisons above. Tests leave it out.

/** A finished study of three Opus thinking levels and the panel as judges. */
export function thinkingStudyCard(): ExperimentCard {
  return {
    experiment_id: "exp-think001",
    status: "done",
    created_at: "2026-12-04T19:40:00+00:00",
    question: "Does more thinking make Opus a better judge?",
    split: "tune",
    verdict: "opus-high orders every rung pair right; the panel orders none",
  };
}

/** thinkingStudyCard's plan: Opus at three thinking levels and the panel judge the rung ladder,
 * ranked against its known order; the arms are the rungs they score. */
function thinkingStudyPlan(card: ExperimentCard, folder: string): Record<string, unknown> {
  const judge = (name: string, level: string) => ({ name, type: "custom", provider: "devin", model: `opus-${level}`, prompt: "Score {{draft.reply}}", schema: { type: "object", properties: { closeness: {} } } });
  return {
    question: card.question,
    dataset: `${folder}/data`,
    split: card.split,
    arms: ["best", "mid", "worst"].map((id) => ({ id })),
    steps: [
      { name: "draft", type: "draft", provider: "devin", model: "m" },
      { name: "judge", type: "judge", provider: "devin", model: "panel", judges: 1, metrics: ["closeness"] },
      judge("j_low", "low"),
      judge("j_medium", "medium"),
      judge("j_high", "high"),
    ],
    primary_metric: "closeness",
    pilot_items: 1,
    compare: { subject: "steps", subjects: ["j_low", "j_medium", "j_high", "judge"], metric: "pairwise_order", against: { kind: "known_order", order: [["best"], ["mid"], ["worst"]] }, score_field: "closeness" },
  };
}

/** What experiment-results prints for thinkingStudyCard: judgeStudyResults' step comparison, over
 * these four steps, with Golem's ditto_view 2 views. */
export function thinkingStudyResults(card: ExperimentCard): VizResults {
  const study = judgeStudyResults(card);
  const steps = ["j_low", "j_medium", "j_high", "judge"];
  return {
    ...study,
    primary_metric: "closeness",
    compare: { ...study.compare!, subjects: steps },
    leaderboard: undefined,
    ladder: undefined,
    views: (builtViews as ExperimentView[]).filter((entry) => entry.source === "golem"),
  };
}

/** The chat whose agent ran thinkingStudyCard. */
export function thinkingStudyChat(): ChatCard {
  return {
    chat_id: "chat-0think1",
    created_at: "2026-12-04T19:30:00+00:00",
    harness: "devin",
    status: "idle",
    title: "Does more thinking make Opus a better judge? Use my rung ladder.",
    experiments: ["exp-think001"],
  };
}

/** What the user and the agent said in thinkingStudyChat: the plan, the run, and the answer. */
export function thinkingStudyChatItems(card: ChatCard): ChatItem[] {
  return [
    { kind: "user", id: "u1", text: card.title, at: at("19:30:00") },
    {
      kind: "assistant",
      id: "a1",
      text: "I'll judge your rung ladder (best, mid, worst) with Opus at low, medium, and high thinking, plus the panel of all three, and rank them by how many rung pairs each scores in the known order. 2 tune items, about $1.40.",
      streaming: false,
    },
    { kind: "step", id: "s1", tool: "other", title: "mcp__golem__experiment_new", detail: null, status: "completed", started_at: at("19:31:00") },
    { kind: "ended", id: "e1", reason: "completed", error: null },
    { kind: "user", id: "u2", text: "Started it.", at: at("19:40:10") },
    {
      kind: "assistant",
      id: "a2",
      text: "Done. More thinking helps: opus-high orders every rung pair right, and low and medium trail it. The panel ties every rung, so averaging the three throws the order away. Want me to check whether opus-high still leads on the dev split?",
      streaming: false,
    },
    { kind: "ended", id: "e2", reason: "completed", error: null },
  ];
}
