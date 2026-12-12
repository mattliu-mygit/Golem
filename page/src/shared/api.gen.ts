// Generated from crates/golem/src/page_types.rs by ts-rs; don't edit. Regenerate with
// `npm run generate:types`.

export type ChatCardResponse = { chat_id: string, created_at: string, harness: string, status: "idle" | "waiting" | "running" | "needs_you" | "cancelling", title: string, experiments: Array<string>, };

export type ChatItemResponse = { answer?: string, at: string, kind: "user" | "agent" | "tool" | "permission" | "question" | "plan" | "error" | "queued", options?: Array<ChatPermissionOptionResponse>, queue_id?: string, request_id?: string, seq: number, status?: string, text?: string, title?: string, tool_call_id?: string, tool_kind?: string, };

export type ChatListResponse = { chats: Array<ChatCardResponse>, format: 1, };

export type ChatPermissionOptionResponse = { kind: string, name: string, option_id: string, };

export type ChatResponse = { chat_id: string, created_at: string, error: string | null, experiments: Array<string>, format: 1, harness: string, items: Array<ChatItemResponse>, queue: number, queue_held: boolean, status: "idle" | "waiting" | "running" | "needs_you" | "cancelling", };

export type ExperimentArmDiffResponse = { accepted: boolean, arm: string, clears: "up" | "down" | "none", delta: number, hi: number, lo: number, mean: number, n: number, };

export type ExperimentCallDetailResponse = { arm: string | null, attempt: number, call_id: string, duration_ms: number | null, finished_at: string | null, item: string, status: "succeeded" | "failed", step: string, };

export type ExperimentCallsResponse = { failed: number, succeeded: number, total: number, };

export type ExperimentCardResponse = { created_at: string, experiment_id: string, question: string, split: string, status: "draft" | "pilot" | "running" | "done" | "failed" | "cancelled", verdict: string | null, };

export type ExperimentCompareResponse = { against: { kind: "base_arm" } | { kind: "known_order"; order: string[][] } | { kind: "labels"; field: string } | { kind: "step"; step: string }, metric: "mean_diff" | "pairwise_order" | "separation" | "rank_correlation" | "exact_order" | "mean_abs_error" | "agreement" | "correlation", metrics: ("mean_diff" | "pairwise_order" | "separation" | "rank_correlation" | "exact_order" | "mean_abs_error" | "agreement" | "correlation")[], score_field: string, subject: "arms" | "steps", subjects: Array<string>, };

export type ExperimentComparisonResponse = { arms: Array<ExperimentArmDiffResponse>, base: string, by_source: Array<ExperimentSourceComparisonResponse>, metric: string, verdict: string, };

export type ExperimentCostActualResponse = { calls: number, input_tokens: number, output_tokens: number, reported: number, steps: Array<ExperimentStepActualResponse>, summary: string, usd: number | null, };

export type ExperimentCostEstimateResponse = { assumptions: Array<string>, calls: number, priced_calls: number, steps: Array<ExperimentStepEstimateResponse>, summary: string, tokens: ExperimentCostSpanResponse | null, usd: ExperimentCostSpanResponse | null, };

export type ExperimentCostSpanResponse = { high: number, low: number, };

export type ExperimentDisagreementResponse = { item: string, scores: { [key in string]: Array<number> }, source: string, spread: number, };

export type ExperimentEventResponse = { at: string, details?: { [key in string]: unknown }, message: string, phase: string, sequence: number, };

export type ExperimentItemScoresResponse = { item: string, scores: { [key in string]: Array<number> }, source: string, };

export type ExperimentLadderResponse = { arms: Array<string>, field: string, order: Array<Array<string>> | null, rows: Array<ExperimentLadderRowResponse>, };

export type ExperimentLadderRowResponse = { id: string, label: string, values: { [key in string]: number }, };

export type ExperimentLeaderboardMetricResponse = { better: "higher" | "lower", id: "mean_diff" | "pairwise_order" | "separation" | "rank_correlation" | "exact_order" | "mean_abs_error" | "agreement" | "correlation", label: string, unit: string, };

export type ExperimentLeaderboardReferenceResponse = { kind: "base_arm" | "known_order" | "labels" | "step", label: string, value: number | null, };

export type ExperimentLeaderboardResponse = { metric: ExperimentLeaderboardMetricResponse, metric_default: ExperimentLeaderboardMetricResponse["id"], metrics: Array<ExperimentLeaderboardMetricResponse>, reference: ExperimentLeaderboardReferenceResponse, rows: Array<ExperimentLeaderboardRowResponse>, subject: "arms" | "steps", };

export type ExperimentLeaderboardRowResponse = { by_metric: { [key in string]: ExperimentMetricValueResponse }, detail: { [key in string]: number }, id: string, interval: [number, number] | null, label: string, model: string | null, n: number, provider: string | null, value: number | null, verdict: "good" | "bad" | "neutral", words: string, };

export type ExperimentMetricValueResponse = { interval: [number, number] | null, n: number, rank_range: [number, number] | null, tone: "better" | "worse" | "inconclusive", value: number | null, };

export type ExperimentListResponse = { experiments: Array<ExperimentCardResponse>, format: 1, };

export type ExperimentPlanResponse = { cost_estimate: ExperimentCostEstimateResponse | null, experiment_id: string, folder: string, format: 1, plan: { [key in string]: unknown }, plan_revision: number, problems: Array<ExperimentProblemResponse>, status: "draft" | "pilot" | "running" | "done" | "failed" | "cancelled", valid: boolean, };

export type ExperimentProblemResponse = { code: string, message: string, };

export type ExperimentProgressResponse = { failed: number, phase: string, pilot_items: number, succeeded: number, total_calls: number, };

export type ExperimentResponse = { comparison: ExperimentComparisonResponse | null, cost_actual: ExperimentCostActualResponse | null, cost_estimate: ExperimentCostEstimateResponse | null, created_at: string, error: string | null, event_count: number, events: Array<ExperimentEventResponse>, experiment_id: string, format: 1, plan: { [key in string]: unknown }, plan_revision: number, progress: ExperimentProgressResponse | null, question: string, ran_without: Array<SafeguardExceptionResponse>, status: "draft" | "pilot" | "running" | "done" | "failed" | "cancelled", suggestions: Array<ExperimentSuggestionResponse>, };

export type ExperimentResultsResponse = { accepted: Array<string>, base: string, calls: ExperimentCallsResponse, calls_detail?: Array<ExperimentCallDetailResponse>, compare?: ExperimentCompareResponse, comparison: ExperimentComparisonResponse | null, disagreements: Array<ExperimentDisagreementResponse>, error: string | null, experiment_id: string, format: 1, install_relevant?: boolean, item_scores?: Array<ExperimentItemScoresResponse>, ladder?: ExperimentLadderResponse, leaderboard?: ExperimentLeaderboardResponse, primary_metric: string, question: string, ran_without: Array<SafeguardExceptionResponse>, skill_snapshots: { [key in string]: string }, split: string, status: "draft" | "pilot" | "running" | "done" | "failed" | "cancelled", step_scores?: { [key in string]: { [key in string]: { [key in string]: number } } }, timeline?: Array<ExperimentTimelinePointResponse>, views?: Array<ExperimentViewResponse>, };

export type ExperimentSourceComparisonResponse = { arms: Array<ExperimentArmDiffResponse>, source: string, };

export type ExperimentStepActualResponse = { calls: number, input_tokens: number, output_tokens: number, reported: number, step: string, usd: number | null, };

export type ExperimentStepEstimateResponse = { billing: string, calls: number, input_tokens: ExperimentCostSpanResponse | null, model: string, output_basis: string, output_tokens: ExperimentCostSpanResponse | null, provider: string, step: string, usd: ExperimentCostSpanResponse | null, };

export type ExperimentSuggestionResponse = { kind: string, message: string, };

export type ExperimentTimelinePointResponse = { at: string, failed: number, succeeded: number, };

export type ExperimentViewResponse = { id: string, source: "golem" | "agent", view: { ditto_view: 1 | 2; kind: "ranking" | "intervals" | "ladder" | "heatmap" | "series" | "scatter" | "table" | "dist" | "bump" | "experiment"; title: string; summary: string; [key: string]: unknown }, };

export type ExperimentViewsResponse = { experiment_id: string, format: 1, view_id?: string, views: Array<ExperimentViewResponse>, };

export type SafeguardExceptionResponse = { reason: string, safeguard: string, };
