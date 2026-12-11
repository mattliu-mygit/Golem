import type {
  ArmDiff,
  Experiment,
  ExperimentCard,
  ExperimentComparison,
  ExperimentCostActual,
  ExperimentCostEstimate,
  ExperimentPlan,
  ExperimentView,
  JudgingAttemptSummary,
  JudgingPlan,
  JudgingProgress,
  ReflectingProgress,
  ReflectionResult,
  ReviewAttempt,
} from "./shared/types";
import type { ChatCard, ChatDetail, ChatItem } from "./hillclimb/chatTypes";
import builtViews from "./hillclimb/golem-views.gen.json";
import { CLEAR_WIN, disagreementsOf, NOISE, WORSE, type ClimbData } from "./hillclimb/vizFixtures";
import type { VizResults } from "./hillclimb/vizTypes";
import type { Analysis, Card, Catalog, ModelDescriptor, ProviderCheck, RunDetail, SessionEstimates, SessionList } from "./protocol";

// Invented runs in the shapes `bin/golem runs` and `run` print, for development and tests.

const judges = [
  { id: "wandb:DeepSeek-V4.1-Flash", label: "DeepSeek V4.1 Flash", provider: "wandb" },
  { id: "codex:gpt-5.6-sol", label: "GPT-5.6 Sol", provider: "codex" },
];

const base = {
  session_count: 1,
  turns: 114,
  judges,
  rated: 0,
  mean_score: null,
  progress: null,
  failure: null,
  review_state: "none",
  proposal: null,
  deletable: true,
  next_stage: null,
} satisfies Partial<Card>;

export function cards(): Card[] {
  return [
    {
      ...base,
      run_id: "run-review01",
      status: "complete",
      label: "Review needed",
      dot: "attention",
      group: "review",
      created_at: "2026-11-26T16:14:29+00:00",
      updated_at: "2026-11-26T16:22:18+00:00",
      title: "Lets pause after scoring editing the skill copies",
      rated: 6,
      mean_score: 0.7083,
      review_state: "review-needed",
      proposal: {
        current: 0.15,
        proposed: 0.35,
        change: 0.2,
        candidates: 3,
        check: { status: "incomplete", winner: "tie", reason: "Sandbox preflight failed" },
        recommended: false,
        note: "Targets outcome.command and outcome.test.",
      },
    },
    {
      ...base,
      run_id: "run-failed01",
      status: "failed",
      label: "Failed at judging",
      dot: "error",
      group: "failed",
      created_at: "2026-11-05T22:00:56+00:00",
      updated_at: "2026-11-05T22:14:06+00:00",
      title: "Session 0190aaaa-000",
      turns: 351,
      failure: {
        stage: "judging",
        stopped_at: "Session Outcome Quality",
        cause: "Session Outcome Quality failed: DeepSeek V4.1 Flash failed ValueError after 28 provider requests.",
      },
    },
    {
      ...base,
      run_id: "run-running1",
      status: "judging",
      label: "Judging",
      dot: "running",
      group: "running",
      created_at: "2026-11-26T17:00:00+00:00",
      updated_at: "2026-11-26T17:05:00+00:00",
      title: "Fix the flaky login test",
      progress: "Judging 2 of 6 rubrics",
      deletable: false,
    },
    {
      ...base,
      run_id: "run-waiting1",
      status: "scoring",
      label: "Waiting to judge",
      dot: "attention",
      group: "waiting",
      created_at: "2026-11-26T16:00:00+00:00",
      updated_at: "2026-11-26T16:05:00+00:00",
      title: "Speed up the session list",
      progress: "Scoring complete: 12 scores written.",
      deletable: false,
      next_stage: "judging",
    },
  ];
}

/** Tasks the invented runs of `manyCards` take their titles from. */
const TASKS = [
  "Fix the flaky login test",
  "Speed up the session list",
  "Add a retry to the upload client",
  "Rename the cache flag",
  "Split the settings page",
  "Explain the failing build",
  "Port the parser tests",
  "Trim the release notes",
];

/** One invented run of `group`, the nth of its kind, for many-run lists; `group` null is a draft. */
export function runCard(group: Card["group"], n: number, created_at: string): Card {
  const run_id = `run-${group ?? "draft"}-${String(n).padStart(3, "0")}`;
  const title = `${TASKS[n % TASKS.length]} (${n})`;
  const updated_at = created_at;
  const common = { ...base, run_id, title, created_at, updated_at };
  switch (group) {
    case "failed": {
      const stage = (["scoring", "judging", "reflecting"] as const)[n % 3];
      return {
        ...common,
        status: "failed",
        label: `Failed at ${stage}`,
        dot: "error",
        group,
        failure: { stage, stopped_at: stage === "judging" ? "Session Outcome Quality" : stage[0].toUpperCase() + stage.slice(1), cause: `The ${stage} stage stopped: provider 503.` },
      };
    }
    case "review":
      return { ...common, status: "complete", label: "Review needed", dot: "attention", group, rated: 6, mean_score: 0.71, review_state: "review-needed" };
    case "waiting": {
      const next = n % 2 === 0 ? "judging" : "reflecting";
      return {
        ...common,
        status: next === "judging" ? "scoring" : "judging",
        label: next === "judging" ? "Waiting to judge" : "Waiting to reflect",
        dot: "attention",
        group,
        deletable: false,
        next_stage: next,
      };
    }
    case "running":
      return { ...common, status: "judging", label: "Judging", dot: "running", group, progress: `Judging ${1 + (n % 5)} of 6 rubrics`, deletable: false };
    case "done": {
      const label = ["Promoted", "No change", "Complete", "Cancelled", "Dismissed"][n % 5];
      return { ...common, status: label === "Cancelled" ? "cancelled" : "complete", label, dot: label === "Cancelled" ? "idle" : "success", group, rated: 6, mean_score: 0.64 };
    }
    default:
      return { ...common, status: "created", label: "Draft", dot: "idle", group: null, turns: null };
  }
}

/**
 * 150 invented runs before `now`, newest first, for the dev page's ?runs=many and the list's paging
 * tests: 22 from today (3 failed, 1 waiting for review, 2 waiting for Continue, 2 running, and 14
 * done), and 128 from the 40 days before, 13 of them not done (9 failed, 2 waiting for review, 1
 * waiting for Continue, 1 running since yesterday) and 115 done.
 */
export function manyCards(now = new Date()): Card[] {
  const midnight = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const today: Card["group"][] = ["failed", "failed", "failed", "review", "waiting", "waiting", "running", "running", ...Array<Card["group"]>(14).fill("done")];
  const older: Card["group"][] = [
    "running",
    ...Array<Card["group"]>(9).fill("failed"),
    "review",
    "review",
    "waiting",
    ...Array<Card["group"]>(115).fill("done"),
  ];
  const counts = new Map<Card["group"], number>();
  const next = (group: Card["group"]) => {
    const n = (counts.get(group) ?? 0) + 1;
    counts.set(group, n);
    return n;
  };
  // Today's runs spread from midnight to now, newest first, the groups mixed; the older ones one
  // every 7.5 hours back from midnight, so 40 days hold them, with yesterday's running run first.
  const span = Math.max(now.getTime() - midnight, 60_000);
  const mixed = today.map((group, i) => ({ group, at: i })).sort((a, b) => ((a.at * 7) % today.length) - ((b.at * 7) % today.length));
  const recent = mixed.map(({ group }, i) => runCard(group, next(group), new Date(now.getTime() - ((i + 1) * span) / (today.length + 1)).toISOString()));
  const earlier = older.map((group, i) => runCard(group, next(group), new Date(midnight - (i + 1) * 7.5 * 3_600_000).toISOString()));
  return [...recent, ...earlier];
}

const SESSION = "0190aaaa-0000-7000-8000-000000000001";
const RUBRICS = [
  { id: "judge.verification", label: "Verification Discipline", version: "1", content_digest: "sha256:0", evaluation_unit: "session" as const, pass_threshold: 0.7 },
  { id: "judge.session_outcome", label: "Session Outcome Quality", version: "1", content_digest: "sha256:1", evaluation_unit: "session" as const, pass_threshold: 0.7 },
];
const CONTEXT = { contract_version: "4", digest_max_tokens: 1_000, finding_max_tokens: 10_000, large_model_threshold_tokens: 200000, max_chunks: 40, overlap_turns: 1 } as const;

function attempt(position: number, requested_model: string, status: ReviewAttempt["status"], extra: Partial<ReviewAttempt> = {}): ReviewAttempt {
  return {
    position,
    role: "judge",
    trigger: "panel",
    requested_model,
    requested_family: "deepseek",
    requested_backend: "wandb",
    resolved_model: requested_model,
    resolved_family: "deepseek",
    status,
    score: null,
    rationale: null,
    behavioral_feedback: null,
    error_type: null,
    message: null,
    evidence_ids: [],
    output_mode: "json_schema",
    schema_name: "session_verdict",
    verdict_schema_version: 2,
    schema_fallback_reason: null,
    raw_output_digest: null,
    transport_request_count: 1,
    usage: { input_tokens: 41_000, output_tokens: 900 },
    steps: [],
    ...extra,
  };
}

/** Judging that rated Verification Discipline 0.75 and failed Session Outcome Quality when
 * DeepSeek V4.1 Flash cited evidence IDs that don't exist. */
function judging(failed: boolean): JudgingProgress {
  const rated = attempt(1, "wandb:DeepSeek-V4.1-Flash", "succeeded", {
    score: 0.75,
    rationale: "Ran the tests after each change.",
    behavioral_feedback: { success: "Verified every fix with the test suite.", problem: null, desired_behavior: null },
    steps: [
      {
        phase: "window",
        reused: false,
        schema_name: "window_findings",
        artifact_id: "artifact-1",
        requested_model: "wandb:DeepSeek-V4.1-Flash",
        resolved_model: "wandb:DeepSeek-V4.1-Flash",
        transport_request_count: 1,
        usage: { input_tokens: 30_000 },
      },
    ],
  });
  const broken = attempt(1, "wandb:DeepSeek-V4.1-Flash", "failed", {
    error_type: "ValueError",
    message: 'unknown evidence IDs: ["e224"]',
    transport_request_count: 28,
  });
  const summaries: JudgingAttemptSummary[] = [
    { rubric: "judge.verification", scope: "session" as const, conversation_id: SESSION, rating: 0.75, review_status: "complete" as const, attempt_count: 1, successful_reviewer_count: 1, attempts: [rated] },
    ...(failed
      ? [{ rubric: "judge.session_outcome", scope: "session" as const, conversation_id: SESSION, rating: null, review_status: "failed" as const, attempt_count: 1, successful_reviewer_count: 0, attempts: [broken] }]
      : []),
  ];
  return {
    plan_id: "plan-1",
    phase: failed ? "judging_failed" : "judging_complete",
    status_message: failed ? "Session Outcome Quality failed" : "Judging complete",
    started_at: "2026-11-05T22:02:00+00:00",
    planned_rubrics: 2,
    rubrics_completed: failed ? 1 : 2,
    rated_rubrics: 1,
    not_evaluable_rubrics: 0,
    minimum_reviewer_attempts: 2,
    maximum_reviewer_attempts: 4,
    reviewer_attempts_completed: 2,
    digest_steps_completed: 3,
    maximum_digest_steps: 3,
    window_steps_completed: 5,
    maximum_window_steps: 6,
    merge_steps_completed: 1,
    maximum_merge_steps: 2,
    scores_written: 0,
    failure_count: failed ? 1 : 0,
    write_failure_count: 0,
    coverage_complete: !failed,
    events: [
      { id: 1, at: "2026-11-05T22:02:00+00:00", phase: "judging_started", message: "Judging started" },
      { id: 2, at: "2026-11-05T22:03:10+00:00", phase: "transport_retry", message: "Retrying DeepSeek V4.1 Flash", model: "wandb:DeepSeek-V4.1-Flash", request_attempt: 2, max_attempts: 3, provider_status: 429 },
      { id: 3, at: "2026-11-05T22:14:06+00:00", phase: "rubric_failed", message: "Session Outcome Quality failed", rubric: "judge.session_outcome" },
    ],
    attempt_summary_count: summaries.length,
    attempt_summaries_truncated: false,
    attempt_summaries: summaries,
    failure_detail_count: failed ? 1 : 0,
    failure_details_truncated: false,
    failure_details: failed
      ? [{ rubric: "judge.session_outcome", scope: "session", conversation_id: SESSION, error_type: "ReviewFailed", message: "1 judge failed", attempt_count: 1, attempts: [broken] }]
      : [],
  };
}

function judge(position: number, id: string, label: string, provider: string, family: string) {
  return { ...model(id, label, provider, family, ["judge"]), position, role: "judge" as const };
}

const planJudge = () => judge(1, "wandb:DeepSeek-V4.1-Flash", "DeepSeek V4.1 Flash", "wandb", "deepseek");

/** A plan of two windows over a five-turn session: turns 1–3, and 4–5 with turn 3 for context. */
function plan(): JudgingPlan {
  const turns = [1, 2, 3, 4, 5].map((position) => ({ trace_id: `t${position}`, position, estimated_tokens: 9_000, raw_digest: `d${position}` }));
  return {
    plan_id: "plan-1",
    cohort_id: "sha256:cohort",
    schema_version: "1",
    panel_size: 1,
    protocol: {},
    input_policy: CONTEXT,
    requested_rubrics: RUBRICS,
    totals: { sessions_planned: 1, turns_considered: 5, windows_planned: 2, planned_rubrics: 2, minimum_reviewer_attempts: 2, maximum_reviewer_attempts: 4, maximum_digest_calls: 3, maximum_window_calls: 6, maximum_merge_calls: 2 },
    sessions: [
      {
        conversation_id: SESSION,
        turn_count: 5,
        raw_coverage_trace_ids: turns.map((turn) => turn.trace_id),
        rubrics: [],
        reviewers: [
          {
            ordinal: 1,
            judge: planJudge(),
            status: "planned",
            skip_reason: null,
            work_bounds: { digest_calls: 3, window_calls_per_rubric: 2, merge_calls_per_rubric: 1 },
            window_plan: {
              plan_id: "window-plan-1",
              contract_version: "3",
              conversation_id: SESSION,
              token_counter: "utf8_bytes_div_3",
              input_cap_tokens: 200_000,
              capacity_reserve_tokens: 4_000,
              raw_budget_tokens: 120_000,
              target_raw_tokens: 27_000,
              merge_input_tokens: 20_000,
              overlap_turns: 1,
              chunk_count: 2,
              raw_coverage_trace_ids: turns.map((turn) => turn.trace_id),
              raw_turns: turns,
              windows: [
                { window_id: "w1", index: 1, core_trace_ids: ["t1", "t2", "t3"], raw_trace_ids: ["t1", "t2", "t3"], raw_tokens: 27_000, raw_turn_digests: [] },
                { window_id: "w2", index: 2, core_trace_ids: ["t4", "t5"], raw_trace_ids: ["t3", "t4", "t5"], raw_tokens: 27_000, raw_turn_digests: [] },
              ],
            },
          },
        ],
      },
    ],
  };
}

function bundle(revision: string, content: string) {
  return {
    revision,
    scope: null,
    targets: [{ locator: "outcome/CLAUDE.md", display_name: "CLAUDE.md", kind: "file", path: "CLAUDE.md", exists: true, content, revision }],
  };
}

const evaluation = (target: string, score: number, rationale: string) => ({
  evaluation_id: `eval-${target}`,
  target_revision: target,
  score,
  rationale,
  requested_model: "wandb:DeepSeek-V4.1-Flash",
  requested_family: "deepseek",
  requested_backend: "wandb",
  resolved_model: "wandb:DeepSeek-V4.1-Flash",
  resolved_family: "deepseek",
  resolved_backend: "wandb",
  usage: { input_tokens: 12_000 },
});

/** Reflection whose best proposal was predicted 0.35 against the current 0.15, but whose A/B
 * check stopped when the sandbox's preflight failed. */
function reflection(): { reflecting_progress: ReflectingProgress; reflecting_result: ReflectionResult } {
  const writer = model("wandb:GLM-5.3", "GLM 5.3", "wandb", "glm", ["proposal_writer"]);
  const candidate = (id: string, score: number, rationale: string) => ({
    candidate_id: id,
    generation_attempt_id: `attempt-${id}`,
    bundle: bundle(`rev-${id}`, "Run the tests."),
    evaluation: evaluation(`rev-${id}`, score, rationale),
    rationale,
    requested_writer: writer,
    resolved_writer_model: "wandb:GLM-5.3",
    resolved_writer_family: "glm",
    resolved_writer_backend: "wandb",
    score,
    score_delta: Number((score - 0.15).toFixed(4)),
  });
  return {
    reflecting_progress: {
      phase: "complete",
      status_message: "Reflection complete",
      started_at: "2026-11-26T16:16:00+00:00",
      proposal_writer: "GLM 5.3",
      proposal_evaluator: "DeepSeek V4.1 Flash",
      no_improvement_patience: 2,
      total_attempts: 3,
      attempted: 3,
      valid: 2,
      rejected: 1,
      scored: 2,
      events: [
        { id: 1, at: "2026-11-26T16:16:00+00:00", phase: "reflection_started", message: "Reflection started" },
        { id: 2, at: "2026-11-26T16:18:00+00:00", phase: "candidate_rejected", message: "Proposal attempt 2 was rejected", candidate: 2, changed_paths: ["outcome/AGENTS.md"], response_excerpt: "I edited a file outside the scope." },
        { id: 3, at: "2026-11-26T16:21:00+00:00", phase: "candidate_scored", message: "Proposal 1 scored", candidate: 1, score: 0.35 },
      ],
    },
    reflecting_result: {
      score_basis: "predicted_evaluator",
      baseline: bundle("rev-base", "Be careful."),
      baseline_score: 0.15,
      baseline_evaluation: evaluation("rev-base", 0.15, "The current bundle is long."),
      baseline_won: true,
      reason: null,
      recommended_candidate_id: null,
      provisional_candidate_id: "candidate-a",
      candidates: [candidate("candidate-a", 0.35, "Targets outcome.command and outcome.test."), candidate("candidate-b", 0.2, "Small gain.")],
      generation_attempts: [
        {
          attempt_id: "attempt-2",
          number: 2,
          status: "failed",
          candidate_revision: null,
          changed_paths: ["outcome/AGENTS.md"],
          error_type: "ScopeViolation",
          error: "changed a file outside the managed scope",
          requested_writer: writer,
          resolved_model: "wandb:GLM-5.3",
          resolved_family: "glm",
          resolved_backend: "wandb",
          response_digest: null,
          response_excerpt: "I edited a file outside the scope.",
          usage: {},
        },
      ],
      challenge: {
        challenge_id: "challenge-1",
        schema_version: "1",
        candidate_id: "candidate-a",
        status: "incomplete",
        winner: "tie",
        reason: "Sandbox preflight failed",
        task: null,
        baseline: null,
        candidate: null,
        judges: [],
        execution: {
          execution_id: "exec-1",
          schema_version: "1",
          command: ["codex", "exec"],
          effort: null,
          environment: [],
          harness: "codex",
          harness_version: "0.98",
          image: "golem-sandbox",
          image_digest: "sha256:image",
          model: "gpt-5.6-sol",
          model_family: "openai",
          network_enabled: false,
          runtime_files: [],
          timeout_seconds: 900,
          workspace_digest: "sha256:workspace",
        },
      },
    },
  };
}

/** The run `run --item` prints for a card: the card, its stage summary, and the run's stages. */
export function detail(card: Card): RunDetail {
  const failed = card.status === "failed";
  const reflected = card.status === "complete";
  const configured = card.status !== "created";
  return {
    ...card,
    shortened: false,
    current_stage_succeeded: !failed && card.group !== "running",
    auto_run: true,
    error: failed ? "1 rubric(s) failed and 0 were not evaluable" : null,
    data_selection: { session_ids: [SESSION], since: null, until: null, timezone: null },
    run_config: {
      model_catalog_version: "models-1",
      rubric_catalog_version: "rubrics-1",
      judge_models: judges.map((judge) => judge.id),
      challenge_judge_models: [judges[0].id],
      proposal_model: "wandb:GLM-5.3",
      proposal_evaluator_model: judges[0].id,
      rubrics: [],
      candidate_budget: 3,
      force: false,
    },
    effective_config: configured
      ? {
          model_catalog_version: "models-1",
          rubric_catalog_version: "rubrics-1",
          pipeline_version: "7",
          candidate_budget: 3,
          force: false,
          judging_context: CONTEXT,
          schema_version: "5",
          rubrics: RUBRICS,
          selection_warnings: [],
          models: {
            judges: [planJudge(), judge(2, "codex:gpt-5.6-sol", "GPT-5.6 Sol", "codex", "openai")],
            challenge_judges: [planJudge()],
            proposal_writer: model("wandb:GLM-5.3", "GLM 5.3", "wandb", "glm", ["proposal_writer"]),
            proposal_evaluator: model("wandb:DeepSeek-V4.1-Flash", "DeepSeek V4.1 Flash", "wandb", "deepseek", ["proposal_evaluator"]),
          },
        }
      : null,
    turn_cohort: configured ? { cohort_id: "sha256:cohort", pinned_at: "2026-11-05T22:01:00+00:00", turn_count: card.turns, session_count: 1 } : null,
    judging_plan: card.status === "scoring" ? null : plan(),
    scoring_progress: null,
    scoring_result: {
      turns_scored: 2,
      sessions_scored: 1,
      scores_written: 12,
      errors: 0,
      status_message: "Scoring complete: 12 scores written.",
      turn_details: [
        { trace_id: "t1", conversation_id: SESSION, user_input: card.title, model: "claude-sonnet-5", tokens: 18_000, tool_count: 14, tools_used: ["Bash"], errors: 0, denials: 0, steering: 0, scores: { "outcome.tests_passed": 1, efficiency: 0.62 } },
      ],
    },
    judging_progress: card.group === "running" ? { ...judging(false), status_message: "Judging 2 of 6 rubrics", attempt_summaries: [], rubrics_completed: 0 } : null,
    judging_result: card.group === "running" || card.status === "scoring" ? null : judging(failed),
    ...(reflected ? reflection() : { reflecting_progress: null, reflecting_result: null }),
    reflection_review: reflected ? { status: "pending", selected_candidate_id: "candidate-a", draft: null } : null,
    reflection_review_revision: reflected ? 1 : 0,
    stages: [
      { stage: "scoring", state: "done", message: "Scoring complete: 12 scores written." },
      { stage: "judging", state: failed ? "failed" : card.group === "running" ? "running" : card.status === "scoring" ? "not_started" : "done", message: card.failure?.cause ?? null },
      { stage: "reflecting", state: reflected ? "done" : "not_started", message: null },
    ],
    rubrics: [{ rubric: "judge.verification", label: "Verification Discipline", conversation_id: SESSION, rating: 0.75, review_status: "complete" }],
    models: { proposal_writer: "GLM 5.3", proposal_evaluator: "DeepSeek V4.1 Flash" },
  };
}

/** The analysis: tests passing fell from 0.90 to 0.70 over the last week. */
export function analysis(): Analysis {
  return {
    summary: [
      { scorer: "efficiency", count: 120, mean: 0.62, ci: [0.58, 0.66], binary: false, pass_rate: null, tag_counts: {}, confident: true },
      { scorer: "outcome.tests_passed", count: 40, mean: 0.8, ci: [0.7, 0.9], binary: true, pass_rate: 0.8, tag_counts: {}, confident: true },
      { scorer: "judge.verification", count: 4, mean: 0.75, ci: [0.4, 1], binary: false, pass_rate: null, tag_counts: {}, confident: false },
    ],
    ab_leaderboard: [
      { config_version: "a1b2c3d4e5", evaluated_target_count: 30, scores: { efficiency: { mean: 0.6, count: 60 }, "outcome.tests_passed": { mean: 0.9, count: 20 } } },
      { config_version: "f6e5d4c3b2", evaluated_target_count: 28, scores: { efficiency: { mean: 0.64, count: 60 }, "outcome.tests_passed": { mean: 0.7, count: 20 } } },
    ],
    trends: [{ scorer: "outcome.tests_passed", direction: "regression", older_mean: 0.9, recent_mean: 0.7, delta: -0.2, significant: true, sample_count: 40 }],
    coaching_markdown: "Tests passed less often this week. Run the suite before ending a turn.",
  };
}

type Role = ModelDescriptor["supported_roles"][number];
const model = (id: string, label: string, provider: string, family: string, roles: Role[], maxInput = 200_000): ModelDescriptor => ({
  id,
  label,
  provider,
  provider_model: id.split(":")[1],
  family,
  supported_roles: roles,
  max_input_tokens: maxInput,
  token_counter: "utf8_bytes_div_3",
  window_budget_tokens: Math.round(maxInput * 0.6),
  merge_budget_tokens: 20_000,
  question_budget_tokens: 4_000,
  whole_budget_tokens: null,
});

export function catalog(): Catalog {
  const all: Role[] = ["judge", "proposal_writer", "proposal_evaluator"];
  return {
    format: 1,
    models: {
      catalog_version: "models-2",
      available_models: [
        model("wandb:DeepSeek-V4.1-Flash", "DeepSeek V4.1 Flash", "wandb", "deepseek", all),
        // A small context, which the large session doesn't fit.
        model("codex:gpt-5.6-sol", "GPT-5.6 Sol", "codex", "openai", ["judge"], 64_000),
        model("wandb:GLM-5.3", "GLM 5.3", "wandb", "glm", all),
        model("wandb:Kimi-K2.6", "Kimi K2.6", "wandb", "kimi", all),
      ],
      judging_context: {
        contract_version: "4",
        large_model_threshold_tokens: 200000,
        digest_max_tokens: 1_000,
        finding_max_tokens: 10_000,
        overlap_turns: 1,
        max_chunks: 40,
      },
      recommended_proposal_model: "wandb:Kimi-K2.6",
      // GPT-5.6 Sol is recommended, as the real catalog recommends Codex, but the large session
      // doesn't fit it.
      recommended_judges: ["wandb:Kimi-K2.6", "codex:gpt-5.6-sol"],
      recommended_challenge_judges: ["wandb:Kimi-K2.6"],
      proposal_evaluator_preferences: ["wandb:GLM-5.3"],
    },
    rubrics: {
      catalog_version: "rubrics-2",
      rubrics: [
        { id: "judge.verification", label: "Verification Discipline", version: "1", content_digest: "sha256:0", evaluation_unit: "session", pass_threshold: 0.7 },
      ],
    },
  };
}

/** Judging token estimates for the two sessions: the review stack has one turn larger than GPT-5.6
 * Sol's whole context. */
export function sessionEstimates(): SessionEstimates {
  const estimate = (turns: number[]) => ({
    utf8_bytes_div_3: { turn_tokens: turns, largest_turn_tokens: Math.max(...turns), total_tokens: turns.reduce((a, b) => a + b, 0) },
  });
  return {
    "conv-review-stack": estimate([20_000, 90_000, 15_000]),
    "0190aaaa-0000-7000-8000-000000000001": estimate([4_000, 6_000]),
  };
}

export function sessions(): SessionList {
  return {
    sessions: [
      { conversation_id: "conv-review-stack", turn_count: 114, last_activity: "2026-11-26T16:00:00+00:00", input_preview: "Review this stack of PRs" },
      { conversation_id: "0190aaaa-0000-7000-8000-000000000001", turn_count: 351, last_activity: "2026-11-05T22:00:00+00:00", input_preview: null },
    ],
    total: 2,
    truncated: false,
    shortened: false,
  };
}

export function providerCheck(): ProviderCheck {
  return {
    format: 1,
    checked_at: "2026-11-26T18:00:00+00:00",
    providers: [
      { id: "claude", title: "Claude", state: "signed_in", detail: null },
      { id: "codex", title: "Codex", state: "signed_out", detail: "Not logged in" },
      { id: "devin", title: "Devin", state: "signed_in", detail: null },
      { id: "wandb", title: "W&B Inference", state: "signed_in", detail: null },
      { id: "openai", title: "OpenAI", state: "no_key", detail: "OPENAI_API_KEY is not set" },
    ],
  };
}

/** What get-settings prints with nothing saved but a target registry. */
export function settings(): Record<string, unknown> {
  return {
    run_db: "",
    target_registry: "/Users/me/registry.json",
    sandbox_runtime: "",
    alert_webhook: "",
    port: 8787,
    ces: { url: "", scope_ref: "", dataset_id: "" },
    models: { judges: [], ab_judges: [], proposal_writer: "", proposal_evaluator: "" },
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
 * every call's time and outcome, the running counts, and every item's scores. */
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
    calls_detail: climb.calls_detail,
    timeline: climb.timeline,
    item_scores: climb.items,
  };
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

const at = (time: string) => `2026-12-04T${time}+00:00`;

/** What the agent and the user said in the chat so far. */
export function chatItems(card: ChatCard): ChatItem[] {
  if (card.chat_id === "chat-000ask1")
    return [
      { seq: 1, at: at("18:30:00"), kind: "user", text: card.title },
      {
        seq: 2,
        at: at("18:30:40"),
        kind: "agent",
        text: "I found 2,410 past situations where you replied, and two skills that shape replies. I planned a first test on the right: stating the point before drafting, on 12 dev items.",
      },
      { seq: 3, at: at("18:31:00"), kind: "tool", tool_call_id: "call-1", title: "bin/golem experiment-new", tool_kind: "execute", status: "completed" },
      { seq: 4, at: at("18:31:05"), kind: "tool", tool_call_id: "call-2", title: "Read ~/notes/voice-corpus/answers", tool_kind: "read", status: "failed" },
      {
        seq: 5,
        at: at("18:31:10"),
        kind: "permission",
        request_id: "req-7",
        title: "Run bin/golem experiment-start --item exp-0000run1",
        options: [
          { option_id: "allow-once", name: "Allow once", kind: "allow_once" },
          { option_id: "allow-always", name: "Always allow", kind: "allow_always" },
          { option_id: "reject-once", name: "Reject", kind: "reject_once" },
        ],
        status: "waiting",
      },
    ];
  if (card.chat_id === "chat-000done")
    return [
      { seq: 1, at: at("15:30:00"), kind: "user", text: card.title },
      { seq: 2, at: at("15:31:00"), kind: "tool", tool_call_id: "call-1", title: "bin/golem experiment-start --item exp-0000done", tool_kind: "execute", status: "completed" },
      { seq: 3, at: at("16:06:10"), kind: "agent", text: "Done: labeled beat the base, +0.22 (range +0.05 to +0.40). Install it from the result on the right." },
      { seq: 4, at: at("16:07:00"), kind: "error", text: "claude-code-acp exited with status 1; the next message starts it again." },
    ];
  return [];
}

export function chatDetail(card: ChatCard, items = chatItems(card)): ChatDetail {
  return { format: 1, chat_id: card.chat_id, created_at: card.created_at, error: null, harness: card.harness, status: card.status, items, experiments: card.experiments, queue: 0, queue_held: false };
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
    { seq: 1, at: at("19:30:00"), kind: "user", text: card.title },
    {
      seq: 2,
      at: at("19:30:50"),
      kind: "agent",
      text: "I'll judge your rung ladder (best, mid, worst) with Opus at low, medium, and high thinking, plus the panel of all three, and rank them by how many rung pairs each scores in the known order. 2 tune items, about $1.40.",
    },
    { seq: 3, at: at("19:31:00"), kind: "tool", tool_call_id: "call-1", title: "bin/golem experiment-new", tool_kind: "execute", status: "completed" },
    { seq: 4, at: at("19:40:10"), kind: "tool", tool_call_id: "call-2", title: "bin/golem experiment-start --item exp-think001", tool_kind: "execute", status: "completed" },
    {
      seq: 5,
      at: at("19:52:30"),
      kind: "agent",
      text: "Done. More thinking helps: opus-high orders every rung pair right, and low and medium trail it. The panel ties every rung, so averaging the three throws the order away. Want me to check whether opus-high still leads on the dev split?",
    },
  ];
}
