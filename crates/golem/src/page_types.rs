//! The TypeScript types of the JSON the plugin's actions print and `create-run` reads, which the
//! page imports from page/src/shared/api.gen.ts. ts-rs renders them; the test below fails when
//! that file is stale, and `GOLEM_WRITE_PAGE_TYPES=1 cargo test -p golem --bin golem
//! page_types` (the page's `npm run generate:types`) rewrites it. Each type also deserializes,
//! rejecting unknown fields, so tests check the actions' real output against it.
#![allow(dead_code)]

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;
use ts_rs::TS;

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ABEntryResponse {
    pub config_version: String,
    pub evaluated_target_count: f64,
    pub scores: HashMap<String, MeanCountResponse>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisResponse {
    pub ab_leaderboard: Vec<ABEntryResponse>,
    pub coaching_markdown: String,
    pub summary: Vec<ScoreSummaryResponse>,
    pub trends: Vec<TrendEntryResponse>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmResult {
    #[ts(type = r#""baseline" | "candidate""#)]
    pub arm: String,
    pub artifact_changes: Vec<ArtifactChange>,
    pub artifact_digests: HashMap<String, String>,
    pub duration_seconds: f64,
    pub exit_code: Option<f64>,
    pub final_workspace_digest: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub infrastructure_error: Option<String>,
    pub initial_workspace_digest: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub session_transcript: Option<String>,
    #[ts(type = r#""exited" | "timed_out" | "infrastructure_failed""#)]
    pub status: String,
    pub transcript: String,
    pub transcript_digest: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactChange {
    #[ts(type = r#""added" | "modified" | "deleted""#)]
    pub action: String,
    pub after_digest: Option<String>,
    pub before_digest: Option<String>,
    pub diff: String,
    pub path: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoredTask {
    pub author_backend: String,
    pub author_model: String,
    pub goal: String,
    pub judging_criteria: Vec<String>,
    pub materials: Vec<TaskMaterial>,
    pub prompt: String,
    pub required_executables: Vec<String>,
    pub required_files: Vec<String>,
    pub requires_git_metadata: bool,
    #[ts(type = r#""3""#)]
    pub schema_version: String,
    #[ts(type = r#""prepared_workspace" | "agent_bootstrap""#)]
    pub setup_mode: String,
    pub start_checks: Vec<String>,
    pub task_id: String,
    pub workspace_digest: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BehavioralFeedbackResponse {
    pub desired_behavior: Option<String>,
    pub problem: Option<String>,
    pub success: Option<String>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleSnapshotResponse {
    pub revision: String,
    pub scope: Option<ScopeDescriptorResponse>,
    pub targets: Vec<TargetSnapshotResponse>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeCesRecord {
    pub baseline_case_id: String,
    pub candidate_case_id: String,
    pub comparison_id: String,
    pub verdict_score_id: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeResult {
    pub baseline: Option<ArmResult>,
    pub candidate: Option<ArmResult>,
    pub candidate_id: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub ces_record: Option<ChallengeCesRecord>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub ces_error: Option<String>,
    pub challenge_id: String,
    pub execution: ExecutionIdentity,
    pub judges: Vec<JudgeVerdict>,
    pub reason: Option<String>,
    #[ts(type = r#""1""#)]
    pub schema_version: String,
    #[ts(type = r#""complete" | "incomplete" | "invalid_task""#)]
    pub status: String,
    pub task: Option<AuthoredTask>,
    #[ts(type = r#""baseline" | "candidate" | "tie""#)]
    pub winner: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatCardResponse {
    pub chat_id: String,
    pub created_at: String,
    pub harness: String,
    #[ts(type = r#""idle" | "waiting" | "running" | "needs_you" | "cancelling""#)]
    pub status: String,
    pub title: String,
    pub experiments: Vec<String>,
}

// One chat item: `seq`, `at`, and `kind`, and the fields its kind has (the `chat` module lists
// them).
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatItemResponse {
    #[ts(optional)]
    #[serde(default)]
    pub answer: Option<String>,
    pub at: String,
    #[ts(
        type = r#""user" | "agent" | "tool" | "permission" | "question" | "plan" | "error" | "queued""#
    )]
    pub kind: String,
    #[ts(optional)]
    #[serde(default)]
    pub options: Option<Vec<ChatPermissionOptionResponse>>,
    #[ts(optional)]
    #[serde(default)]
    pub queue_id: Option<String>,
    #[ts(optional)]
    #[serde(default)]
    pub request_id: Option<String>,
    pub seq: f64,
    #[ts(optional)]
    #[serde(default)]
    pub status: Option<String>,
    #[ts(optional)]
    #[serde(default)]
    pub text: Option<String>,
    #[ts(optional)]
    #[serde(default)]
    pub title: Option<String>,
    #[ts(optional)]
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[ts(optional)]
    #[serde(default)]
    pub tool_kind: Option<String>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatListResponse {
    pub chats: Vec<ChatCardResponse>,
    #[ts(type = "1")]
    pub format: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatPermissionOptionResponse {
    pub kind: String,
    pub name: String,
    pub option_id: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatResponse {
    pub chat_id: String,
    pub created_at: String,
    pub error: Option<String>,
    pub experiments: Vec<String>,
    #[ts(type = "1")]
    pub format: f64,
    pub harness: String,
    pub items: Vec<ChatItemResponse>,
    // How many `queued` items close `items`.
    pub queue: f64,
    pub queue_held: bool,
    #[ts(type = r#""idle" | "waiting" | "running" | "needs_you" | "cancelling""#)]
    pub status: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataSelectionResponse {
    pub session_ids: Vec<String>,
    pub since: Option<String>,
    pub timezone: Option<String>,
    pub until: Option<String>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectiveModelSelection {
    pub challenge_judges: Vec<PositionedJudge>,
    pub judges: Vec<PositionedJudge>,
    pub proposal_evaluator: ModelDescriptor,
    pub proposal_writer: ModelDescriptor,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectiveRunConfig {
    pub candidate_budget: f64,
    pub force: bool,
    pub judging_context: JudgingContextPolicy,
    pub model_catalog_version: String,
    pub models: EffectiveModelSelection,
    pub pipeline_version: String,
    pub rubric_catalog_version: String,
    pub rubrics: Vec<RubricDescriptor>,
    #[ts(type = r#""5""#)]
    pub schema_version: String,
    pub selection_warnings: Vec<SelectionWarning>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyReflectionResultResponse {
    pub candidates: Vec<ReflectionCandidateResponse>,
    pub reason: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluatorRecordResponse {
    pub evaluation_id: String,
    pub rationale: String,
    pub requested_backend: String,
    pub requested_family: String,
    pub requested_model: String,
    pub resolved_backend: String,
    pub resolved_family: String,
    pub resolved_model: String,
    pub score: f64,
    pub target_revision: String,
    pub usage: HashMap<String, f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionIdentity {
    pub command: Vec<String>,
    pub effort: Option<String>,
    pub environment: Vec<NamedDigest>,
    pub execution_id: String,
    #[ts(type = r#""codex" | "claude""#)]
    pub harness: String,
    pub harness_version: String,
    pub image: String,
    pub image_digest: String,
    pub model: String,
    pub model_family: String,
    pub network_enabled: bool,
    pub runtime_files: Vec<NamedDigest>,
    #[ts(type = r#""1""#)]
    pub schema_version: String,
    pub timeout_seconds: f64,
    pub workspace_digest: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentArmDiffResponse {
    pub accepted: bool,
    pub arm: String,
    #[ts(type = r#""up" | "down" | "none""#)]
    pub clears: String,
    pub delta: f64,
    pub hi: f64,
    pub lo: f64,
    pub mean: f64,
    pub n: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCallDetailResponse {
    pub arm: Option<String>,
    pub attempt: f64,
    pub call_id: String,
    pub duration_ms: Option<f64>,
    pub finished_at: Option<String>,
    pub item: String,
    #[ts(type = r#""succeeded" | "failed""#)]
    pub status: String,
    pub step: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCallsResponse {
    pub failed: f64,
    pub succeeded: f64,
    pub total: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCardResponse {
    pub created_at: String,
    pub experiment_id: String,
    pub question: String,
    pub split: String,
    #[ts(type = r#""draft" | "pilot" | "running" | "done" | "failed" | "cancelled""#)]
    pub status: String,
    pub verdict: Option<String>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentComparisonResponse {
    pub arms: Vec<ExperimentArmDiffResponse>,
    pub base: String,
    pub by_source: Vec<ExperimentSourceComparisonResponse>,
    pub metric: String,
    pub verdict: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCostActualResponse {
    pub calls: f64,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub reported: f64,
    pub steps: Vec<ExperimentStepActualResponse>,
    pub summary: String,
    pub usd: Option<f64>,
}

// An experiment's cost estimate (`experiments::cost`): low-high ranges of tokens and dollars.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCostEstimateResponse {
    pub assumptions: Vec<String>,
    pub calls: f64,
    pub priced_calls: f64,
    pub steps: Vec<ExperimentStepEstimateResponse>,
    pub summary: String,
    pub tokens: Option<ExperimentCostSpanResponse>,
    pub usd: Option<ExperimentCostSpanResponse>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCostSpanResponse {
    pub high: f64,
    pub low: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentDisagreementResponse {
    pub item: String,
    pub scores: HashMap<String, Vec<f64>>,
    pub source: String,
    pub spread: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentEventResponse {
    pub at: String,
    #[ts(type = "{ [key in string]: unknown }")]
    #[ts(optional)]
    #[serde(default)]
    pub details: Option<HashMap<String, Value>>,
    pub message: String,
    pub phase: String,
    pub sequence: f64,
}

// One item's judge scores on the primary metric per arm, judge 1 first.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentItemScoresResponse {
    pub item: String,
    pub scores: HashMap<String, Vec<f64>>,
    pub source: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentListResponse {
    pub experiments: Vec<ExperimentCardResponse>,
    #[ts(type = "1")]
    pub format: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentPlanResponse {
    pub cost_estimate: Option<ExperimentCostEstimateResponse>,
    pub experiment_id: String,
    pub folder: String,
    #[ts(type = "1")]
    pub format: f64,
    #[ts(type = "{ [key in string]: unknown }")]
    pub plan: HashMap<String, Value>,
    pub plan_revision: f64,
    pub problems: Vec<ExperimentProblemResponse>,
    #[ts(type = r#""draft" | "pilot" | "running" | "done" | "failed" | "cancelled""#)]
    pub status: String,
    pub valid: bool,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentProblemResponse {
    pub code: String,
    pub message: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentProgressResponse {
    pub failed: f64,
    pub phase: String,
    pub pilot_items: f64,
    pub succeeded: f64,
    pub total_calls: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentResponse {
    pub comparison: Option<ExperimentComparisonResponse>,
    pub cost_actual: Option<ExperimentCostActualResponse>,
    pub cost_estimate: Option<ExperimentCostEstimateResponse>,
    pub created_at: String,
    pub error: Option<String>,
    pub event_count: f64,
    pub events: Vec<ExperimentEventResponse>,
    pub experiment_id: String,
    #[ts(type = "1")]
    pub format: f64,
    #[ts(type = "{ [key in string]: unknown }")]
    pub plan: HashMap<String, Value>,
    pub plan_revision: f64,
    pub progress: Option<ExperimentProgressResponse>,
    pub question: String,
    pub ran_without: Vec<SafeguardExceptionResponse>,
    #[ts(type = r#""draft" | "pilot" | "running" | "done" | "failed" | "cancelled""#)]
    pub status: String,
    pub suggestions: Vec<ExperimentSuggestionResponse>,
}

// What a result ranks: the plan's `compare` block with its defaults filled in.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCompareResponse {
    #[ts(
        type = r#"{ kind: "base_arm" } | { kind: "known_order"; order: string[][] } | { kind: "labels"; field: string } | { kind: "step"; step: string }"#
    )]
    pub against: HashMap<String, Value>,
    #[ts(
        type = r#""mean_diff" | "pairwise_order" | "separation" | "rank_correlation" | "exact_order" | "mean_abs_error" | "agreement" | "correlation""#
    )]
    pub metric: String,
    #[ts(
        type = r#"("mean_diff" | "pairwise_order" | "separation" | "rank_correlation" | "exact_order" | "mean_abs_error" | "agreement" | "correlation")[]"#
    )]
    pub metrics: Vec<String>,
    pub score_field: String,
    #[ts(type = r#""arms" | "steps""#)]
    pub subject: String,
    pub subjects: Vec<String>,
}

// Each ranked step's mean score per arm, arms best first when the order is known.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLadderResponse {
    pub arms: Vec<String>,
    pub field: String,
    pub order: Option<Vec<Vec<String>>>,
    pub rows: Vec<ExperimentLadderRowResponse>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLadderRowResponse {
    pub id: String,
    pub label: String,
    pub values: HashMap<String, f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLeaderboardMetricResponse {
    #[ts(type = r#""higher" | "lower""#)]
    pub better: String,
    #[ts(
        type = r#""mean_diff" | "pairwise_order" | "separation" | "rank_correlation" | "exact_order" | "mean_abs_error" | "agreement" | "correlation""#
    )]
    pub id: String,
    pub label: String,
    pub unit: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLeaderboardReferenceResponse {
    #[ts(type = r#""base_arm" | "known_order" | "labels" | "step""#)]
    pub kind: String,
    pub label: String,
    pub value: Option<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLeaderboardResponse {
    // The default metric, which rows are sorted by and `value`, `interval`, and `verdict` use.
    pub metric: ExperimentLeaderboardMetricResponse,
    #[ts(type = r#"ExperimentLeaderboardMetricResponse["id"]"#)]
    pub metric_default: String,
    // Every metric the comparison computes, in the order a reader picks from.
    pub metrics: Vec<ExperimentLeaderboardMetricResponse>,
    pub reference: ExperimentLeaderboardReferenceResponse,
    pub rows: Vec<ExperimentLeaderboardRowResponse>,
    #[ts(type = r#""arms" | "steps""#)]
    pub subject: String,
}

// One metric's numbers for one ranked arm or step. `rank_range` is [best, worst], rank 1 the
// best for the metric's direction, spanning every row whose interval overlaps this one's;
// `tone` is against the metric's leader (against the base arm when arms are ranked).
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentMetricValueResponse {
    #[ts(type = "[number, number] | null")]
    pub interval: Option<Vec<f64>>,
    pub n: f64,
    #[ts(type = "[number, number] | null")]
    pub rank_range: Option<Vec<f64>>,
    #[ts(type = r#""better" | "worse" | "inconclusive""#)]
    pub tone: String,
    pub value: Option<f64>,
}

// One ranked arm or step, best first by the default metric; `value`, `interval`, `n`, and
// `verdict` are the default metric's, and `value` is null when nothing scored it.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLeaderboardRowResponse {
    pub by_metric: HashMap<String, ExperimentMetricValueResponse>,
    pub detail: HashMap<String, f64>,
    pub id: String,
    #[ts(type = "[number, number] | null")]
    pub interval: Option<Vec<f64>>,
    pub label: String,
    pub model: Option<String>,
    pub n: f64,
    pub provider: Option<String>,
    pub value: Option<f64>,
    #[ts(type = r#""good" | "bad" | "neutral""#)]
    pub verdict: String,
    pub words: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentResultsResponse {
    pub accepted: Vec<String>,
    pub base: String,
    pub calls: ExperimentCallsResponse,
    #[ts(optional)]
    #[serde(default)]
    pub calls_detail: Option<Vec<ExperimentCallDetailResponse>>,
    #[ts(optional)]
    #[serde(default)]
    pub compare: Option<ExperimentCompareResponse>,
    pub comparison: Option<ExperimentComparisonResponse>,
    pub disagreements: Vec<ExperimentDisagreementResponse>,
    pub error: Option<String>,
    pub experiment_id: String,
    #[ts(type = "1")]
    pub format: f64,
    #[ts(optional)]
    #[serde(default)]
    pub install_relevant: Option<bool>,
    #[ts(optional)]
    #[serde(default)]
    pub item_scores: Option<Vec<ExperimentItemScoresResponse>>,
    #[ts(optional)]
    #[serde(default)]
    pub ladder: Option<ExperimentLadderResponse>,
    #[ts(optional)]
    #[serde(default)]
    pub leaderboard: Option<ExperimentLeaderboardResponse>,
    pub primary_metric: String,
    pub question: String,
    pub ran_without: Vec<SafeguardExceptionResponse>,
    // The SHA-256 of each arm's skill folder as the experiment copied it at its start, by arm.
    pub skill_snapshots: HashMap<String, String>,
    pub split: String,
    #[ts(type = r#""draft" | "pilot" | "running" | "done" | "failed" | "cancelled""#)]
    pub status: String,
    #[ts(optional)]
    #[serde(default)]
    pub timeline: Option<Vec<ExperimentTimelinePointResponse>>,
    #[ts(optional)]
    #[serde(default)]
    pub views: Option<Vec<ExperimentViewResponse>>,
}

// A chart in Ditto's view format, built by Golem from the leaderboard (`ditto_view` 2) or attached
// by an agent (`experiment-view-add`, 1 or 2). Ditto checks the view when it draws it.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentViewResponse {
    pub id: String,
    #[ts(type = r#""golem" | "agent""#)]
    pub source: String,
    #[ts(
        type = r#"{ ditto_view: 1 | 2; kind: "ranking" | "intervals" | "ladder" | "heatmap" | "series" | "scatter" | "table" | "dist" | "bump" | "experiment"; title: string; summary: string; [key: string]: unknown }"#
    )]
    pub view: HashMap<String, Value>,
}

// `experiment-view-add` and `experiment-view-remove`: the views agents attached, oldest first.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentViewsResponse {
    pub experiment_id: String,
    #[ts(type = "1")]
    pub format: f64,
    #[ts(optional)]
    #[serde(default)]
    pub view_id: Option<String>,
    pub views: Vec<ExperimentViewResponse>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentSourceComparisonResponse {
    pub arms: Vec<ExperimentArmDiffResponse>,
    pub source: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentStepActualResponse {
    pub calls: f64,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub reported: f64,
    pub step: String,
    pub usd: Option<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentStepEstimateResponse {
    pub billing: String,
    pub calls: f64,
    pub input_tokens: Option<ExperimentCostSpanResponse>,
    pub model: String,
    pub output_basis: String,
    pub output_tokens: Option<ExperimentCostSpanResponse>,
    pub provider: String,
    pub step: String,
    pub usd: Option<ExperimentCostSpanResponse>,
}

// A placeholder until the page's suggestions card (Phase 6) settles what a suggestion holds;
// `experiment-status` prints none yet.
#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentSuggestionResponse {
    pub kind: String,
    pub message: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentTimelinePointResponse {
    pub at: String,
    pub failed: f64,
    pub succeeded: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationAttemptResponse {
    pub attempt_id: String,
    pub candidate_revision: Option<String>,
    pub changed_paths: Vec<String>,
    pub error: Option<String>,
    pub error_type: Option<String>,
    pub number: f64,
    pub requested_writer: ModelDescriptor,
    pub resolved_backend: Option<String>,
    pub resolved_family: Option<String>,
    pub resolved_model: Option<String>,
    pub response_digest: Option<String>,
    pub response_excerpt: Option<String>,
    #[ts(type = r#""succeeded" | "failed" | "cancelled""#)]
    pub status: String,
    pub usage: HashMap<String, f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InferenceResponseDiagnosticResponse {
    #[ts(optional)]
    #[serde(default)]
    pub completion_details: Option<HashMap<String, f64>>,
    pub content_characters: f64,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[ts(optional)]
    #[serde(default)]
    pub usage: Option<HashMap<String, f64>>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InferenceStepAuditResponse {
    pub artifact_id: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub output_mode: Option<String>,
    #[ts(type = r#""digest" | "window" | "merge""#)]
    pub phase: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub raw_output_digest: Option<String>,
    pub requested_model: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub resolved_model: Option<String>,
    #[ts(optional)]
    #[serde(default)]
    pub response_diagnostics: Option<Vec<InferenceResponseDiagnosticResponse>>,
    pub reused: bool,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub schema_fallback_reason: Option<String>,
    pub schema_name: String,
    pub transport_request_count: f64,
    pub usage: HashMap<String, f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgeVerdict {
    pub backend: String,
    pub baseline_label: String,
    pub candidate_label: String,
    pub family: String,
    pub position: f64,
    pub rationale: String,
    pub requested_model: String,
    pub resolved_model: String,
    pub rubrics: Vec<RubricVerdict>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub task_invalid_reason: Option<String>,
    pub task_valid: bool,
    pub usage: HashMap<String, f64>,
    #[ts(type = r#""baseline" | "candidate" | "tie""#)]
    pub winner: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingActivityEventResponse {
    #[ts(optional = nullable)]
    #[serde(default)]
    pub artifact_id: Option<String>,
    pub at: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub completion_tokens: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub elapsed_seconds: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub error_category: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub estimated_input_tokens: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub exit_code: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub finish_reason: Option<String>,
    pub id: f64,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub item_index: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub item_total: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub max_attempts: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub max_output_tokens: Option<f64>,
    pub message: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub model: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub model_context_tokens: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub output_mode: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub output_sha256: Option<String>,
    pub phase: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub prompt_characters: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub provider_error_code: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub provider_error_message: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub provider_status: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub reasoning_tokens: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub request_attempt: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub retry_reason: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub rubric: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub status: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub stderr_chars: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub stdout_chars: Option<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingAttemptSummaryResponse {
    pub attempt_count: f64,
    pub attempts: Vec<ReviewAttemptResponse>,
    pub conversation_id: String,
    pub rating: Option<f64>,
    #[ts(type = r#""complete" | "degraded" | "not_evaluable" | "failed""#)]
    pub review_status: String,
    pub rubric: String,
    #[ts(type = r#""session""#)]
    pub scope: String,
    pub successful_reviewer_count: Option<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingContextPolicy {
    #[ts(type = r#""4""#)]
    pub contract_version: String,
    pub digest_max_tokens: f64,
    pub finding_max_tokens: f64,
    #[ts(type = "200000")]
    pub large_model_threshold_tokens: f64,
    pub max_chunks: f64,
    #[ts(type = "1")]
    pub overlap_turns: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingFailureDetailResponse {
    pub attempt_count: f64,
    pub attempts: Vec<ReviewAttemptResponse>,
    pub conversation_id: String,
    pub error_type: String,
    pub message: Option<String>,
    pub rubric: String,
    #[ts(type = r#""session""#)]
    pub scope: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingPlanResponse {
    pub cohort_id: String,
    pub input_policy: JudgingContextPolicy,
    pub panel_size: f64,
    pub plan_id: String,
    #[ts(type = "{ [key in string]: unknown }")]
    pub protocol: HashMap<String, Value>,
    pub requested_rubrics: Vec<RubricDescriptor>,
    pub schema_version: String,
    pub sessions: Vec<JudgingPlanSessionResponse>,
    pub totals: JudgingPlanTotalsResponse,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingPlanRubricResponse {
    pub content_digest: String,
    #[ts(type = r#""session""#)]
    pub evaluation_unit: String,
    pub id: String,
    pub label: String,
    pub maximum_reviewer_attempts: f64,
    pub minimum_reviewer_attempts: f64,
    pub pass_threshold: f64,
    pub version: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingPlanSessionResponse {
    pub conversation_id: String,
    pub raw_coverage_trace_ids: Vec<String>,
    pub reviewers: Vec<JudgingReviewerPlanResponse>,
    pub rubrics: Vec<JudgingPlanRubricResponse>,
    pub turn_count: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingPlanTotalsResponse {
    pub maximum_digest_calls: f64,
    pub maximum_merge_calls: f64,
    pub maximum_reviewer_attempts: f64,
    pub maximum_window_calls: f64,
    pub minimum_reviewer_attempts: f64,
    pub planned_rubrics: f64,
    pub sessions_planned: f64,
    pub turns_considered: f64,
    pub windows_planned: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingProgressResponse {
    pub attempt_summaries: Vec<JudgingAttemptSummaryResponse>,
    pub attempt_summaries_truncated: bool,
    pub attempt_summary_count: f64,
    pub coverage_complete: bool,
    pub digest_steps_completed: f64,
    pub events: Vec<JudgingActivityEventResponse>,
    pub failure_count: f64,
    pub failure_detail_count: f64,
    pub failure_details: Vec<JudgingFailureDetailResponse>,
    pub failure_details_truncated: bool,
    pub maximum_digest_steps: f64,
    pub maximum_merge_steps: f64,
    pub maximum_reviewer_attempts: f64,
    pub maximum_window_steps: f64,
    pub merge_steps_completed: f64,
    pub minimum_reviewer_attempts: f64,
    pub not_evaluable_rubrics: f64,
    pub phase: String,
    pub plan_id: String,
    pub planned_rubrics: f64,
    pub rated_rubrics: f64,
    pub reviewer_attempts_completed: f64,
    pub rubrics_completed: f64,
    pub scores_written: f64,
    pub started_at: String,
    pub status_message: String,
    pub window_steps_completed: f64,
    pub write_failure_count: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingRawTurnResponse {
    pub estimated_tokens: f64,
    pub position: f64,
    pub raw_digest: String,
    pub trace_id: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingReviewerPlanResponse {
    pub judge: PositionedJudge,
    pub ordinal: f64,
    #[ts(type = r#""insufficient_context_capacity" | null"#)]
    pub skip_reason: Option<String>,
    #[ts(type = r#""planned" | "skipped""#)]
    pub status: String,
    pub window_plan: Option<JudgingWindowPlanResponse>,
    pub work_bounds: JudgingWorkBoundsResponse,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingTokenEstimateResponse {
    pub largest_turn_tokens: f64,
    pub total_tokens: f64,
    pub turn_tokens: Vec<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingWindowPlanResponse {
    pub capacity_reserve_tokens: f64,
    pub chunk_count: f64,
    #[ts(type = r#""3""#)]
    pub contract_version: String,
    pub conversation_id: String,
    pub input_cap_tokens: f64,
    pub merge_input_tokens: f64,
    pub overlap_turns: f64,
    pub plan_id: String,
    pub raw_budget_tokens: f64,
    pub raw_coverage_trace_ids: Vec<String>,
    pub raw_turns: Vec<JudgingRawTurnResponse>,
    pub target_raw_tokens: f64,
    #[ts(type = r#""utf8_bytes_div_3" | "o200k_base" | "o200k_harmony""#)]
    pub token_counter: String,
    pub windows: Vec<JudgingWindowResponse>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingWindowResponse {
    pub core_trace_ids: Vec<String>,
    pub index: f64,
    pub raw_tokens: f64,
    pub raw_trace_ids: Vec<String>,
    pub raw_turn_digests: Vec<String>,
    pub window_id: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingWorkBoundsResponse {
    pub digest_calls: f64,
    pub merge_calls_per_rubric: f64,
    pub window_calls_per_rubric: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeanCountResponse {
    pub count: f64,
    pub mean: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelCatalogResponse {
    pub available_models: Vec<ModelDescriptor>,
    pub catalog_version: String,
    pub judging_context: JudgingContextPolicy,
    pub proposal_evaluator_preferences: Vec<String>,
    pub recommended_challenge_judges: Vec<String>,
    pub recommended_judges: Vec<String>,
    pub recommended_proposal_model: Option<String>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDescriptor {
    pub family: String,
    pub id: String,
    pub label: String,
    pub max_input_tokens: f64,
    pub merge_budget_tokens: f64,
    pub provider: String,
    pub provider_model: String,
    pub question_budget_tokens: f64,
    #[ts(type = r#"Array<"proposal_writer" | "judge" | "proposal_evaluator">"#)]
    pub supported_roles: Vec<String>,
    #[ts(type = r#""utf8_bytes_div_3" | "o200k_base" | "o200k_harmony""#)]
    pub token_counter: String,
    pub whole_budget_tokens: Option<f64>,
    pub window_budget_tokens: Option<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedDigest {
    pub digest: String,
    pub name: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionedJudge {
    pub family: String,
    pub id: String,
    pub label: String,
    pub max_input_tokens: f64,
    pub merge_budget_tokens: f64,
    pub position: f64,
    pub provider: String,
    pub provider_model: String,
    pub question_budget_tokens: f64,
    #[ts(type = r#""judge""#)]
    pub role: String,
    #[ts(type = r#"Array<"proposal_writer" | "judge" | "proposal_evaluator">"#)]
    pub supported_roles: Vec<String>,
    #[ts(type = r#""utf8_bytes_div_3" | "o200k_base" | "o200k_harmony""#)]
    pub token_counter: String,
    pub whole_budget_tokens: Option<f64>,
    pub window_budget_tokens: Option<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromotionReceiptResponse {
    pub candidate_id: String,
    pub challenge_id: Option<String>,
    pub challenge_reason: Option<String>,
    pub challenge_status: Option<String>,
    pub decided_at: String,
    pub evaluated_candidate: BundleSnapshotResponse,
    pub outcomes: Vec<PromotionTargetOutcomeResponse>,
    pub past: BundleSnapshotResponse,
    pub promoted: BundleSnapshotResponse,
    pub promoted_was_evaluated: bool,
    pub promotion_id: String,
    pub review_revision: f64,
    pub run_id: String,
    pub sandbox_verified: bool,
    pub unevaluated_d_acknowledged: bool,
    pub unverified_b_acknowledged: bool,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromotionTargetOutcomeResponse {
    #[ts(type = r#""create" | "update""#)]
    pub action: String,
    pub locator: String,
    pub message: Option<String>,
    #[ts(type = r#""source_drift" | "write_failed" | null"#)]
    pub reason: Option<String>,
    #[ts(type = r#""applied" | "not_applied""#)]
    pub status: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReflectingProgressResponse {
    pub attempted: f64,
    pub events: Vec<ReflectionActivityEventResponse>,
    pub no_improvement_patience: f64,
    pub phase: String,
    pub proposal_evaluator: String,
    pub proposal_writer: String,
    pub rejected: f64,
    pub scored: f64,
    pub started_at: String,
    pub status_message: String,
    pub total_attempts: f64,
    pub valid: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReflectionActivityEventResponse {
    #[ts(optional = nullable)]
    #[serde(default)]
    pub acting_role: Option<String>,
    pub at: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub attempt_id: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub candidate: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub changed_paths: Option<Vec<String>>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub error: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub error_type: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub evaluation_id: Option<String>,
    pub id: f64,
    pub message: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub model: Option<String>,
    pub phase: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub response_digest: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub response_excerpt: Option<String>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub score: Option<f64>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReflectionCandidateResponse {
    pub bundle: BundleSnapshotResponse,
    pub candidate_id: String,
    pub evaluation: EvaluatorRecordResponse,
    pub generation_attempt_id: String,
    pub rationale: String,
    pub requested_writer: ModelDescriptor,
    pub resolved_writer_backend: String,
    pub resolved_writer_family: String,
    pub resolved_writer_model: String,
    pub score: f64,
    pub score_delta: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReflectionDraftResponse {
    pub bundle: BundleSnapshotResponse,
    pub candidate_id: String,
    pub revision: String,
}

#[derive(TS, Deserialize)]
#[serde(untagged)]
pub enum ReflectionResultResponse {
    SuccessfulReflectionResultResponse(Box<SuccessfulReflectionResultResponse>),
    EmptyReflectionResultResponse(EmptyReflectionResultResponse),
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReflectionReviewResponse {
    #[ts(optional = nullable)]
    #[serde(default)]
    pub changed_targets: Option<Vec<String>>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub current: Option<BundleSnapshotResponse>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub dismissed_at: Option<String>,
    pub draft: Option<ReflectionDraftResponse>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub receipt: Option<PromotionReceiptResponse>,
    pub selected_candidate_id: String,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub stale: Option<bool>,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub stale_reason: Option<String>,
    #[ts(type = r#""pending" | "promoted" | "partial" | "dismissed""#)]
    pub status: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewAttemptResponse {
    pub behavioral_feedback: Option<BehavioralFeedbackResponse>,
    pub error_type: Option<String>,
    pub evidence_ids: Vec<String>,
    pub message: Option<String>,
    pub output_mode: Option<String>,
    pub position: f64,
    pub rationale: Option<String>,
    pub raw_output_digest: Option<String>,
    pub requested_backend: String,
    pub requested_family: String,
    pub requested_model: String,
    pub resolved_family: Option<String>,
    pub resolved_model: Option<String>,
    pub role: String,
    pub schema_fallback_reason: Option<String>,
    pub schema_name: Option<String>,
    pub score: Option<f64>,
    #[ts(type = r#""insufficient_context_capacity" | null"#)]
    #[ts(optional)]
    #[serde(default)]
    pub skip_reason: Option<String>,
    #[ts(type = r#""succeeded" | "abstained" | "failed" | "skipped""#)]
    pub status: String,
    pub steps: Vec<InferenceStepAuditResponse>,
    pub transport_request_count: f64,
    pub trigger: String,
    #[ts(type = "{ [key in string]: unknown }")]
    pub usage: HashMap<String, Value>,
    pub verdict_schema_version: Option<f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RubricCatalog {
    pub catalog_version: String,
    pub rubrics: Vec<RubricDescriptor>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RubricDescriptor {
    pub content_digest: String,
    #[ts(type = r#""session""#)]
    pub evaluation_unit: String,
    pub id: String,
    pub label: String,
    pub pass_threshold: f64,
    pub version: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RubricVerdict {
    pub baseline_score: f64,
    pub candidate_score: f64,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub delta: Option<f64>,
    pub rationale: String,
    pub rubric_id: String,
    #[ts(type = r#""baseline" | "candidate" | "tie""#)]
    pub winner: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunConfig {
    pub candidate_budget: f64,
    pub challenge_judge_models: Vec<String>,
    pub force: bool,
    pub judge_models: Vec<String>,
    pub model_catalog_version: String,
    pub proposal_evaluator_model: String,
    pub proposal_model: String,
    pub rubric_catalog_version: String,
    pub rubrics: Vec<String>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunResponse {
    pub auto_run: bool,
    pub created_at: String,
    pub current_stage_succeeded: bool,
    pub data_selection: Option<DataSelectionResponse>,
    pub effective_config: Option<EffectiveRunConfig>,
    pub error: Option<String>,
    pub judging_plan: Option<JudgingPlanResponse>,
    pub judging_progress: Option<JudgingProgressResponse>,
    pub judging_result: Option<JudgingProgressResponse>,
    pub reflecting_progress: Option<ReflectingProgressResponse>,
    pub reflecting_result: Option<ReflectionResultResponse>,
    pub reflection_review: Option<ReflectionReviewResponse>,
    pub reflection_review_revision: f64,
    pub run_config: Option<RunConfig>,
    pub run_id: String,
    pub scoring_progress: Option<ScoringProgressResponse>,
    pub scoring_result: Option<ScoringResultResponse>,
    #[ts(
        type = r#""created" | "scoring" | "judging" | "reflecting" | "complete" | "failed" | "cancelled""#
    )]
    pub status: String,
    #[ts(type = "{ [key in string]: unknown } | null")]
    pub turn_cohort: Option<HashMap<String, Value>>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafeguardExceptionResponse {
    pub reason: String,
    pub safeguard: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScopeDescriptorResponse {
    pub kind: String,
    pub patterns: Vec<String>,
    pub target_id: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoreSummaryResponse {
    pub binary: bool,
    pub ci: (f64, f64),
    pub confident: bool,
    pub count: f64,
    pub mean: f64,
    pub pass_rate: Option<f64>,
    pub scorer: String,
    pub tag_counts: HashMap<String, f64>,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringProgressResponse {
    pub scored: f64,
    pub status_message: String,
    pub total: f64,
    pub turn_details: Vec<ScoringTurnDetailResponse>,
    pub written: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringResultResponse {
    pub errors: f64,
    pub scores_written: f64,
    pub sessions_scored: f64,
    #[ts(optional = nullable)]
    #[serde(default)]
    pub status_message: Option<String>,
    pub turn_details: Vec<ScoringTurnDetailResponse>,
    pub turns_scored: f64,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringTurnDetailResponse {
    pub conversation_id: String,
    pub denials: f64,
    pub errors: f64,
    pub model: Option<String>,
    pub scores: HashMap<String, f64>,
    pub steering: f64,
    pub tokens: f64,
    pub tool_count: f64,
    pub tools_used: Vec<String>,
    pub trace_id: String,
    pub user_input: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionWarning {
    pub affected_roles: Vec<String>,
    pub code: String,
    pub compared_families: Vec<String>,
    pub message: String,
    pub selected_model_ids: Vec<String>,
}

#[derive(TS, Deserialize)]
pub struct SessionEstimatesResponse(
    pub HashMap<String, HashMap<String, JudgingTokenEstimateResponse>>,
);

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuccessfulReflectionResultResponse {
    pub baseline: BundleSnapshotResponse,
    pub baseline_evaluation: EvaluatorRecordResponse,
    pub baseline_score: f64,
    pub baseline_won: bool,
    pub candidates: Vec<ReflectionCandidateResponse>,
    pub challenge: Option<ChallengeResult>,
    pub generation_attempts: Vec<GenerationAttemptResponse>,
    pub provisional_candidate_id: Option<String>,
    pub reason: Option<String>,
    pub recommended_candidate_id: Option<String>,
    #[ts(type = r#""predicted_evaluator""#)]
    pub score_basis: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSnapshotResponse {
    pub content: Option<String>,
    pub display_name: String,
    pub exists: bool,
    pub kind: String,
    pub locator: String,
    pub path: Option<String>,
    pub revision: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskMaterial {
    pub destination: String,
    #[ts(type = r#""git_repository""#)]
    pub kind: String,
    pub revision: String,
    pub url: String,
}

#[derive(TS, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendEntryResponse {
    pub delta: f64,
    #[ts(type = r#""regression" | "improvement""#)]
    pub direction: String,
    pub older_mean: f64,
    pub recent_mean: f64,
    pub sample_count: f64,
    pub scorer: String,
    pub significant: bool,
}

const HEADER: &str = "// Generated from crates/golem/src/page_types.rs by ts-rs; don't edit. Regenerate with\n// `npm run generate:types`.\n";

/// page/src/shared/api.gen.ts as the types render now.
pub fn render() -> String {
    let config = ts_rs::Config::default();
    let declarations = [
        ABEntryResponse::decl(&config),
        AnalysisResponse::decl(&config),
        ArmResult::decl(&config),
        ArtifactChange::decl(&config),
        AuthoredTask::decl(&config),
        BehavioralFeedbackResponse::decl(&config),
        BundleSnapshotResponse::decl(&config),
        ChallengeCesRecord::decl(&config),
        ChallengeResult::decl(&config),
        ChatCardResponse::decl(&config),
        ChatItemResponse::decl(&config),
        ChatListResponse::decl(&config),
        ChatPermissionOptionResponse::decl(&config),
        ChatResponse::decl(&config),
        DataSelectionResponse::decl(&config),
        EffectiveModelSelection::decl(&config),
        EffectiveRunConfig::decl(&config),
        EmptyReflectionResultResponse::decl(&config),
        EvaluatorRecordResponse::decl(&config),
        ExecutionIdentity::decl(&config),
        ExperimentArmDiffResponse::decl(&config),
        ExperimentCallDetailResponse::decl(&config),
        ExperimentCallsResponse::decl(&config),
        ExperimentCardResponse::decl(&config),
        ExperimentCompareResponse::decl(&config),
        ExperimentComparisonResponse::decl(&config),
        ExperimentCostActualResponse::decl(&config),
        ExperimentCostEstimateResponse::decl(&config),
        ExperimentCostSpanResponse::decl(&config),
        ExperimentDisagreementResponse::decl(&config),
        ExperimentEventResponse::decl(&config),
        ExperimentItemScoresResponse::decl(&config),
        ExperimentLadderResponse::decl(&config),
        ExperimentLadderRowResponse::decl(&config),
        ExperimentLeaderboardMetricResponse::decl(&config),
        ExperimentLeaderboardReferenceResponse::decl(&config),
        ExperimentLeaderboardResponse::decl(&config),
        ExperimentLeaderboardRowResponse::decl(&config),
        ExperimentMetricValueResponse::decl(&config),
        ExperimentListResponse::decl(&config),
        ExperimentPlanResponse::decl(&config),
        ExperimentProblemResponse::decl(&config),
        ExperimentProgressResponse::decl(&config),
        ExperimentResponse::decl(&config),
        ExperimentResultsResponse::decl(&config),
        ExperimentSourceComparisonResponse::decl(&config),
        ExperimentStepActualResponse::decl(&config),
        ExperimentStepEstimateResponse::decl(&config),
        ExperimentSuggestionResponse::decl(&config),
        ExperimentTimelinePointResponse::decl(&config),
        ExperimentViewResponse::decl(&config),
        ExperimentViewsResponse::decl(&config),
        GenerationAttemptResponse::decl(&config),
        InferenceResponseDiagnosticResponse::decl(&config),
        InferenceStepAuditResponse::decl(&config),
        JudgeVerdict::decl(&config),
        JudgingActivityEventResponse::decl(&config),
        JudgingAttemptSummaryResponse::decl(&config),
        JudgingContextPolicy::decl(&config),
        JudgingFailureDetailResponse::decl(&config),
        JudgingPlanResponse::decl(&config),
        JudgingPlanRubricResponse::decl(&config),
        JudgingPlanSessionResponse::decl(&config),
        JudgingPlanTotalsResponse::decl(&config),
        JudgingProgressResponse::decl(&config),
        JudgingRawTurnResponse::decl(&config),
        JudgingReviewerPlanResponse::decl(&config),
        JudgingTokenEstimateResponse::decl(&config),
        JudgingWindowPlanResponse::decl(&config),
        JudgingWindowResponse::decl(&config),
        JudgingWorkBoundsResponse::decl(&config),
        MeanCountResponse::decl(&config),
        ModelCatalogResponse::decl(&config),
        ModelDescriptor::decl(&config),
        NamedDigest::decl(&config),
        PositionedJudge::decl(&config),
        PromotionReceiptResponse::decl(&config),
        PromotionTargetOutcomeResponse::decl(&config),
        ReflectingProgressResponse::decl(&config),
        ReflectionActivityEventResponse::decl(&config),
        ReflectionCandidateResponse::decl(&config),
        ReflectionDraftResponse::decl(&config),
        ReflectionResultResponse::decl(&config),
        ReflectionReviewResponse::decl(&config),
        ReviewAttemptResponse::decl(&config),
        RubricCatalog::decl(&config),
        RubricDescriptor::decl(&config),
        RubricVerdict::decl(&config),
        RunConfig::decl(&config),
        RunResponse::decl(&config),
        SafeguardExceptionResponse::decl(&config),
        ScopeDescriptorResponse::decl(&config),
        ScoreSummaryResponse::decl(&config),
        ScoringProgressResponse::decl(&config),
        ScoringResultResponse::decl(&config),
        ScoringTurnDetailResponse::decl(&config),
        SelectionWarning::decl(&config),
        SessionEstimatesResponse::decl(&config),
        SuccessfulReflectionResultResponse::decl(&config),
        TargetSnapshotResponse::decl(&config),
        TaskMaterial::decl(&config),
        TrendEntryResponse::decl(&config),
    ];
    let mut out = HEADER.to_string();
    for declaration in declarations {
        out.push_str("\nexport ");
        out.push_str(&declaration);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE_TYPES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../page/src/shared/api.gen.ts"
    );

    #[test]
    fn page_types_are_current() {
        let fresh = render();
        if std::env::var_os("GOLEM_WRITE_PAGE_TYPES").is_some() {
            std::fs::write(PAGE_TYPES, &fresh).unwrap();
        }
        let current = std::fs::read_to_string(PAGE_TYPES).unwrap_or_default();
        assert!(
            current == fresh,
            "page/src/shared/api.gen.ts is stale; run `npm run generate:types` in page/"
        );
    }

    fn check<T: for<'de> Deserialize<'de>>(value: &Value, what: &str) {
        if let Err(error) = serde_json::from_value::<T>(value.clone()) {
            panic!("{what} doesn't match its page type: {error}");
        }
    }

    /// The fields `run` adds to the run's own (the page's `Card` and `RunDetail`).
    const CARD_FIELDS: [&str; 20] = [
        "deletable",
        "dot",
        "failure",
        "group",
        "judges",
        "label",
        "mean_score",
        "models",
        "next_stage",
        "progress",
        "proposal",
        "rated",
        "review_state",
        "rubrics",
        "session_count",
        "shortened",
        "stages",
        "title",
        "turns",
        "updated_at",
    ];

    #[test]
    fn run_views_match_the_run_type() {
        let goldens: Value =
            serde_json::from_str(include_str!("../tests/fixtures/run-view/goldens.json")).unwrap();
        let mut checked = 0;
        for (name, golden) in goldens.as_object().unwrap() {
            let Ok(printed) = serde_json::from_str::<Value>(golden["stdout"].as_str().unwrap())
            else {
                continue;
            };
            let mut run = printed["run"].clone();
            for field in CARD_FIELDS {
                run.as_object_mut().unwrap().remove(field);
            }
            check::<RunResponse>(&run, name);
            checked += 1;
        }
        assert!(checked >= 9);
    }

    #[test]
    fn catalogs_match_their_types() {
        let goldens: Value =
            serde_json::from_str(include_str!("../tests/fixtures/catalog-golden.json")).unwrap();
        for (name, catalog) in goldens.as_object().unwrap() {
            check::<ModelCatalogResponse>(&catalog["models"], name);
            check::<RubricCatalog>(&catalog["rubrics"], name);
        }
    }

    #[test]
    fn experiment_views_match_their_types() {
        use crate::experiments::actions;
        use crate::experiments::store::{CallRow, ExperimentStore};
        use serde_json::json;
        let folder = tempfile::tempdir().unwrap();
        let store = ExperimentStore::open(&folder.path().join("runs.db")).unwrap();
        let exception = json!({"safeguard": "item_at", "reason": "a test"});
        let plan = json!({"question": "q", "split": "tune",
                          "safeguards": {"exceptions": [exception]}});
        let draft = store.create("exp-1", &plan).unwrap();
        check::<ExperimentPlanResponse>(&actions::plan_view(&store, &draft).unwrap(), "the plan");
        check::<ExperimentResponse>(&actions::detail(&store, &draft).unwrap(), "a draft");
        store.start("exp-1", 1).unwrap();
        store
            .record_progress(
                "exp-1",
                &json!({"phase": "running", "total_calls": 12, "pilot_items": 1}),
            )
            .unwrap();
        store
            .append_event("exp-1", "pilot_started", "Pilot", &json!({}))
            .unwrap();
        store
            .append_event(
                "exp-1",
                "call_succeeded",
                "draft/i1/b succeeded in 1.2s",
                &json!({"call_id": "draft/i1/b", "step": "draft", "item": "i1", "arm": "b",
                        "duration_ms": 1200, "outcome": "succeeded"}),
            )
            .unwrap();
        let row = |call_id: &'static str, arm: Option<&'static str>| CallRow {
            call_id,
            step: if arm.is_some() { "draft" } else { "judge" },
            item_id: "i1",
            arm_id: arm,
        };
        store
            .record_call(
                "exp-1",
                &row("draft/i1/b", Some("b")),
                true,
                &json!({}),
                1200,
            )
            .unwrap();
        store
            .record_call("exp-1", &row("judge/i1/1", None), false, &json!({}), 300)
            .unwrap();
        let diff = json!({"arm": "b", "n": 2, "mean": 3.5, "delta": 0.5, "lo": 0.1, "hi": 0.9,
                          "clears": "up", "accepted": true});
        let result = json!({
            "base": "a",
            "primary_metric": "reasoning",
            "comparison": {"metric": "reasoning", "base": "a", "verdict": "b vs a: +0.50",
                           "arms": [diff], "by_source": [{"source": "slack", "arms": [diff]}]},
            "rows": [{"item": "i1", "source": "slack", "arm": "b",
                      "scores": [{"reasoning": 3.0}, {"reasoning": 4.0}]}],
            "calls": {"total": 12, "succeeded": 12, "failed": 0},
            "ran_without": [exception],
            "skill_snapshots": {"a": "0".repeat(64), "b": "1".repeat(64)},
        });
        store.finish("exp-1", &result).unwrap();
        let done = store.get("exp-1").unwrap().unwrap();
        let detail = actions::detail(&store, &done).unwrap();
        check::<ExperimentResponse>(&detail, "a finished experiment");
        assert_eq!(detail["progress"]["total_calls"], json!(12));
        assert_eq!(detail["events"][1]["details"]["duration_ms"], json!(1200));
        let results = actions::results_view(&store, &done).unwrap();
        assert_eq!(results["accepted"], json!(["b"]));
        check::<ExperimentResultsResponse>(&results, "the results");
        assert_eq!(
            results["item_scores"],
            json!([{"item": "i1", "source": "slack", "scores": {"b": [3.0, 4.0]}}])
        );
        let calls = results["calls_detail"].as_array().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(
            calls
                .iter()
                .all(|call| call["duration_ms"].is_number() && call["finished_at"].is_string()),
            "{calls:?}"
        );
        let last = results["timeline"].as_array().unwrap().last().unwrap();
        assert_eq!(
            (&last["succeeded"], &last["failed"]),
            (&json!(1), &json!(1))
        );
        let list =
            json!({"format": 1, "experiments": [actions::card(&done), actions::card(&draft)]});
        check::<ExperimentListResponse>(&list, "the list");

        // A judge study: two fixture arms in a known order, one custom judge step ranked.
        let study = json!({
            "question": "Which judge orders the ladder?", "dataset": "/data", "split": "tune",
            "pilot_items": 1, "arms": [{"id": "bad"}, {"id": "good"}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 1, "metrics": ["reasoning"]},
                {"name": "j_a", "type": "custom", "provider": "devin", "model": "m",
                 "prompt": "Score {{draft.reply}}",
                 "schema": {"type": "object", "properties": {"score": {}}}},
            ],
            "primary_metric": "reasoning",
            "compare": {"subject": "steps", "metric": "pairwise_order",
                        "against": {"kind": "known_order", "order": [["good"], ["bad"]]}},
        });
        store.create("exp-2", &study).unwrap();
        store.start("exp-2", 1).unwrap();
        for (arm, score) in [("bad", 2), ("good", 4)] {
            let call_id = format!("j_a/i1/{arm}");
            let row = CallRow {
                call_id: &call_id,
                step: "j_a",
                item_id: "i1",
                arm_id: Some(arm),
            };
            store
                .record_call(
                    "exp-2",
                    &row,
                    true,
                    &json!({"answer": {"score": score}}),
                    10,
                )
                .unwrap();
        }
        let result = json!({"base": "bad", "primary_metric": "reasoning", "comparison": null,
                            "rows": [], "calls": {"total": 2, "succeeded": 2, "failed": 0},
                            "ran_without": [], "skill_snapshots": {}});
        store.finish("exp-2", &result).unwrap();
        let ranked = actions::results_view(&store, &store.get("exp-2").unwrap().unwrap()).unwrap();
        check::<ExperimentResultsResponse>(&ranked, "a judge study's results");
        assert_eq!(ranked["install_relevant"], json!(false));
        assert_eq!(ranked["leaderboard"]["rows"][0]["value"], json!(1.0));
        let kinds: Vec<&Value> = ranked["views"]
            .as_array()
            .unwrap()
            .iter()
            .map(|view| &view["view"]["kind"])
            .collect();
        assert_eq!(kinds, [&json!("ranking"), &json!("ladder"), &json!("dist")]);
    }

    #[test]
    fn chat_views_match_their_types() {
        use crate::chat::{ChatStore, actions};
        use serde_json::json;
        let folder = tempfile::tempdir().unwrap();
        let store = ChatStore::open(&folder.path().join("runs.db")).unwrap();
        store.create("chat-1", &json!("devin")).unwrap();
        store.send("chat-1", "Make my reviews shorter").unwrap();
        for (kind, item) in [
            ("agent", json!({"text": "Reading your reviews."})),
            (
                "tool",
                json!({"tool_call_id": "c1", "title": "Run gh", "tool_kind": "execute",
                            "status": "completed"}),
            ),
            (
                "permission",
                json!({"request_id": "7", "title": "Run gh", "status": "answered",
                                  "answer": "allow",
                                  "options": [{"option_id": "allow", "name": "Allow",
                                               "kind": "allow_once"}]}),
            ),
            (
                "question",
                json!({"request_id": "8", "title": "Which split?", "status": "waiting",
                       "options": [{"option_id": "dev", "name": "Dev", "kind": ""}]}),
            ),
            (
                "plan",
                json!({"request_id": "9", "title": "Hill climb", "status": "cancelled",
                       "text": "1. Draft\n2. Judge",
                       "options": [{"option_id": "approve", "name": "Approve",
                                    "kind": "allow_once"}]}),
            ),
            (
                "error",
                json!({"text": "The harness exited during the turn"}),
            ),
        ] {
            store.add_item("chat-1", kind, &item).unwrap();
        }
        store.link_experiment("chat-1", "exp-1").unwrap();
        // A message sent while the turn runs waits in the queue.
        store.move_status("chat-1", "waiting", "running").unwrap();
        store.send("chat-1", "And shorter titles").unwrap();
        let found = store.get("chat-1").unwrap().unwrap();
        let view = actions::view(&store, &found).unwrap();
        assert_eq!(view["items"].as_array().map(Vec::len), Some(8));
        assert_eq!(
            (
                &view["items"][7]["kind"],
                &view["items"][7]["seq"],
                &view["queue"]
            ),
            (&json!("queued"), &json!(8), &json!(1))
        );
        check::<ChatResponse>(&view, "a chat");
        let list = json!({"format": 1, "chats": [actions::card(&store, &found).unwrap()]});
        assert_eq!(list["chats"][0]["title"], "Make my reviews shorter");
        check::<ChatListResponse>(&list, "the chat list");
    }

    #[test]
    fn a_misnamed_field_is_rejected() {
        let found = serde_json::from_value::<TrendEntryResponse>(serde_json::json!({
            "delta": 0.1, "direction": "regression", "older_mean": 0.5, "recent_mean": 0.4,
            "sample_count": 3, "scorer": "efficiency", "significant": true, "extra": 1,
        }));
        assert!(found.is_err());
    }
}
