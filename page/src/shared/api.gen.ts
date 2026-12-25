// Generated from crates/golem/src/page_types.rs by ts-rs; don't edit. Regenerate with
// `npm run generate:types`.

import type { AgentChoice, ChatState } from "solid-ditto/chat";

export type ChatCardResponse = { chat_id: string, created_at: string, harness: string, status: "idle" | "waiting" | "running" | "needs_you" | "stopping", title: string, experiments: Array<string>, };

export type ChatListResponse = { chats: Array<ChatCardResponse>, format: 1, };

export type ChatResponse = { chat_id: string, 
/**
 * The chat's first message on one line; empty before one is sent.
 */
title: string, created_at: string, experiments: Array<string>, harness: string, 
/**
 * The chat's AI, model, effort, and context budget, which the picker changes; null for a
 * chat that keeps none (cursor or a custom command).
 */
choice: AgentChoice | null, 
/**
 * The model the chat runs while its choice names none, the picker's Default: Golem's
 * `chat_harness_model` when the settings' chat agent is the chat's AI; null where that is
 * the AI's own default, and for a chat that keeps no choice.
 */
default_model: string | null, 
/**
 * The level its agent runs at; null on a harness the level doesn't change.
 */
level: "full" | "ask" | null, 
/**
 * The chat in eevee-chat's format, which solid-ditto's AgentChat draws: every item, or
 * after `--limit`, `--before`, or `--after` a window of them with eevee-chat's window fields.
 */
chat: ChatState & { first_seq?: number, has_older?: boolean, has_newer?: boolean, total?: number }, };

export type ExperimentArmDiffResponse = { accepted: boolean, arm: string, clears: "up" | "down" | "none", delta: number, hi: number, lo: number, mean: number, n: number, };

export type ExperimentCallDetailResponse = { arm: string | null, attempt: number, call_id: string, duration_ms: number | null, finished_at: string | null, item: string, status: "succeeded" | "failed", step: string, };

export type ExperimentCallListResponse = { calls: Array<ExperimentCallDetailResponse>, experiment_id: string, format: 1, };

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

export type ExperimentResultsResponse = { accepted: Array<string>, base: string, calls: ExperimentCallsResponse, compare?: ExperimentCompareResponse, comparison: ExperimentComparisonResponse | null, disagreements: Array<ExperimentDisagreementResponse>, error: string | null, experiment_id: string, format: 1, install_relevant?: boolean, item_scores?: Array<ExperimentItemScoresResponse>, ladder?: ExperimentLadderResponse, leaderboard?: ExperimentLeaderboardResponse, primary_metric: string, question: string, ran_without: Array<SafeguardExceptionResponse>, skill_snapshots: { [key in string]: string }, split: string, status: "draft" | "pilot" | "running" | "done" | "failed" | "cancelled", step_scores?: { [key in string]: { [key in string]: { [key in string]: number } } }, views?: Array<ExperimentViewResponse>, };

export type ExperimentSourceComparisonResponse = { arms: Array<ExperimentArmDiffResponse>, source: string, };

export type ExperimentStepActualResponse = { calls: number, input_tokens: number, output_tokens: number, reported: number, step: string, usd: number | null, };

export type ExperimentStepEstimateResponse = { billing: string, calls: number, input_tokens: ExperimentCostSpanResponse | null, model: string, output_basis: string, output_tokens: ExperimentCostSpanResponse | null, provider: string, step: string, usd: ExperimentCostSpanResponse | null, };

export type ExperimentSuggestionResponse = { kind: string, message: string, };

export type ExperimentViewResponse = { id: string, source: "golem" | "agent", view: { ditto_view: 1 | 2; kind: "ranking" | "intervals" | "ladder" | "heatmap" | "series" | "scatter" | "table" | "dist" | "bump" | "experiment"; title: string; summary: string; [key: string]: unknown }, };

export type ExperimentViewsResponse = { experiment_id: string, format: 1, view_id?: string, views: Array<ExperimentViewResponse>, };

export type SafeguardExceptionResponse = { reason: string, safeguard: string, };
