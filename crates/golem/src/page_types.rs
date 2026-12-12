//! The TypeScript types of the JSON the plugin's actions print, which the page imports from page/src/shared/api.gen.ts. ts-rs renders them; the test below fails when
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

/// One ranked step's score per item and arm: item -> arm -> score.
type StepScoresResponse = HashMap<String, HashMap<String, f64>>;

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
    // Each ranked step's score per item and arm (step -> item -> arm -> score) when the result
    // ranks steps; a missing score is a call that failed or never ran. Null when arms are ranked,
    // whose judges' scores are in `item_scores`.
    #[ts(optional)]
    #[serde(default)]
    pub step_scores: Option<HashMap<String, StepScoresResponse>>,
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
pub struct SafeguardExceptionResponse {
    pub reason: String,
    pub safeguard: String,
}
const HEADER: &str = "// Generated from crates/golem/src/page_types.rs by ts-rs; don't edit. Regenerate with\n// `npm run generate:types`.\n";

/// page/src/shared/api.gen.ts as the types render now.
pub fn render() -> String {
    let config = ts_rs::Config::default();
    let declarations = [
        ChatCardResponse::decl(&config),
        ChatItemResponse::decl(&config),
        ChatListResponse::decl(&config),
        ChatPermissionOptionResponse::decl(&config),
        ChatResponse::decl(&config),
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
        SafeguardExceptionResponse::decl(&config),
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
        // The answer per question first, then the views built from the leaderboard.
        assert_eq!(
            kinds,
            [
                &json!("experiment"),
                &json!("ranking"),
                &json!("ladder"),
                &json!("dist")
            ]
        );
        assert_eq!(ranked["views"][0]["id"], "golem-answer");
        assert!(ranked["step_scores"].is_object());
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
        let found = serde_json::from_value::<ExperimentProblemResponse>(serde_json::json!({
            "code": "plan.missing", "message": "The plan is missing.", "extra": 1,
        }));
        assert!(found.is_err());
    }
}
