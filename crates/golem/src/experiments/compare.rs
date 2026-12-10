//! A result's leaderboard: the arms or steps the plan's `compare` block ranks, best first, each
//! with its value on the comparison's metric, a 95% range, how many items or scores it rests on,
//! and a verdict word; and, when steps are ranked, the ladder table of each step's mean score per
//! arm. A plan without `compare` ranks each arm by its difference from the base arm, the numbers
//! `execute` stores in the result's `comparison`.
//!
//! The leaderboard is computed when the result is read, from the judged rows and the succeeded
//! calls, so an experiment that finished before a measure changed reads with the new one.

use std::collections::{BTreeMap, HashSet};

use golem_eval::hillclimb::{
    Clears, JudgedAnswer, bootstrap_mean, compare, kendall_tau_b, pair_order,
};
use golem_eval::stats::wilson_ci;
use serde_json::{Map, Value, json};

use super::plan::{Against, Compare, Metric, Plan, Step, Subject};
use super::store::CallResult;

/// Bootstrap resamples and seed, the arm comparison's, so a result repeats.
pub const RESAMPLES: usize = 4000;
pub const SEED: u64 = 0;

/// Two scores closer than this agree; scores are small numbers a model wrote.
const SAME: f64 = 1e-9;

/// The judged rows `execute` stores, as the shared scorer's answers.
pub fn judged_answers(rows: &[Value]) -> Vec<JudgedAnswer> {
    rows.iter()
        .map(|row| JudgedAnswer {
            item: row["item"].as_str().unwrap_or_default().to_string(),
            source: row["source"].as_str().unwrap_or_default().to_string(),
            arm: row["arm"].as_str().unwrap_or_default().to_string(),
            scores: row["scores"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|judge| {
                    judge
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter_map(|(k, v)| v.as_f64().map(|v| (k.clone(), v)))
                        .collect()
                })
                .collect(),
        })
        .collect()
}

/// What a result ranks and how, as `experiment-results` prints it.
pub struct Ranked {
    /// The comparison with its defaults filled in: subjects, score field.
    pub compare: Value,
    pub leaderboard: Value,
    /// Each ranked step's mean score per arm; null when arms are ranked.
    pub ladder: Value,
    /// Whether an arm could be installed: false when steps are ranked, since the arms are then
    /// fixtures.
    pub install_relevant: bool,
}

/// item -> arm -> score
type Grid = BTreeMap<String, BTreeMap<String, f64>>;

struct Row {
    id: String,
    label: String,
    provider: Option<String>,
    model: Option<String>,
    value: Option<f64>,
    interval: Option<(f64, f64)>,
    n: usize,
    verdict: &'static str,
    words: String,
    detail: Map<String, Value>,
}

impl Row {
    fn json(&self) -> Value {
        json!({
            "id": self.id, "label": self.label, "provider": self.provider, "model": self.model,
            "value": self.value, "interval": self.interval.map(|(lo, hi)| [lo, hi]), "n": self.n,
            "verdict": self.verdict, "words": self.words, "detail": self.detail,
        })
    }
}

/// Ranks what the plan's comparison names. `plan` is none for a saved plan that no longer
/// parses, which ranks the arms against the result's base. `answers` holds each item's
/// `answers/<id>.json`, which only a comparison against labels reads.
pub fn rank(
    plan: Option<&Plan>,
    result: &Value,
    calls: &[CallResult],
    answers: &BTreeMap<String, Value>,
) -> Ranked {
    let base = result["base"].as_str().unwrap_or_default();
    let Some(plan) = plan else {
        let field = result["primary_metric"].as_str().unwrap_or_default();
        return rank_arms(result, base, field, None);
    };
    let compare = plan.comparison();
    let field = plan.score_field();
    if compare.subject == Subject::Arms {
        return rank_arms(result, base, &field, Some(&plan.compare_subjects()));
    }
    rank_steps(plan, &compare, &field, calls, answers)
}

/// Each arm against the base on `field`: the paired bootstrap `execute` scores with.
fn rank_arms(result: &Value, base: &str, field: &str, subjects: Option<&[String]>) -> Ranked {
    let rows = result["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let comparison = compare(&judged_answers(rows), base, field, RESAMPLES, SEED);
    let subjects: Vec<String> = match subjects {
        Some(listed) => listed.to_vec(),
        None => comparison.arms.iter().map(|d| d.arm.clone()).collect(),
    };
    let mut ranked: Vec<Row> = subjects
        .iter()
        .map(|arm| {
            let found = comparison.arms.iter().find(|d| &d.arm == arm);
            let (verdict, words) = match found.map(|d| d.clears) {
                Some(Clears::Up) => ("good", format!("beats {base}")),
                Some(Clears::Down) => ("bad", format!("worse than {base}")),
                Some(Clears::None) => ("neutral", "within noise".to_string()),
                None => ("neutral", format!("no item scored with {base}")),
            };
            let mut detail = Map::new();
            if let Some(d) = found {
                detail.insert("mean".into(), json!(d.mean));
            }
            Row {
                id: arm.clone(),
                label: arm.clone(),
                provider: None,
                model: None,
                value: found.map(|d| d.delta),
                interval: found.map(|d| (d.lo, d.hi)),
                n: found.map_or(0, |d| d.n),
                verdict,
                words,
                detail,
            }
        })
        .collect();
    sort(&mut ranked, true);
    Ranked {
        compare: json!({
            "subject": "arms", "subjects": subjects, "against": {"kind": "base_arm"},
            "metric": "mean_diff", "score_field": field,
        }),
        leaderboard: json!({
            "subject": "arms",
            "metric": {"id": "mean_diff", "label": format!("{field} difference from {base}"),
                       "unit": "points", "better": "higher"},
            "reference": {"kind": "base_arm", "label": format!("base arm {base}"), "value": 0.0},
            "rows": ranked.iter().map(Row::json).collect::<Vec<_>>(),
        }),
        ladder: Value::Null,
        install_relevant: true,
    }
}

fn rank_steps(
    plan: &Plan,
    compare: &Compare,
    field: &str,
    calls: &[CallResult],
    answers: &BTreeMap<String, Value>,
) -> Ranked {
    let subjects: Vec<&Step> = plan
        .compare_subjects()
        .iter()
        .filter_map(|name| plan.steps.iter().find(|step| &step.name == name))
        .collect();
    let grids: Vec<Grid> = subjects
        .iter()
        .map(|step| step_grid(step, field, calls))
        .collect();
    let items: Vec<&String> = grids
        .iter()
        .flat_map(BTreeMap::keys)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let reference = match &compare.against {
        Against::KnownOrder { order } => items
            .iter()
            .map(|item| {
                let rungs = order.iter().enumerate().flat_map(|(rung, arms)| {
                    arms.iter().map(move |arm| (arm.clone(), -(rung as f64)))
                });
                ((*item).clone(), rungs.collect())
            })
            .collect(),
        Against::Labels { field: label } => label_grid(plan, label, answers),
        Against::Step { step } => plan
            .steps
            .iter()
            .find(|s| &s.name == step)
            .map(|s| step_grid(s, field, calls))
            .unwrap_or_default(),
        Against::BaseArm {} => Grid::new(),
    };
    let reference_label = match &compare.against {
        Against::KnownOrder { .. } => "the known order".to_string(),
        Against::Labels { field } => format!("the labels in answers' {field}"),
        Against::Step { step } => format!("step {step}"),
        Against::BaseArm {} => "the base arm".to_string(),
    };
    let (label, unit, better_higher) = match compare.metric {
        Metric::PairwiseOrder if matches!(compare.against, Against::KnownOrder { .. }) => {
            ("rung pairs ordered right".to_string(), "share", true)
        }
        Metric::PairwiseOrder => (format!("pairs ordered as {reference_label}"), "share", true),
        Metric::RankCorrelation => (
            format!("rank correlation with {reference_label} (tau-b per item)"),
            "tau-b",
            true,
        ),
        Metric::Agreement => (format!("{field} equal to {reference_label}"), "share", true),
        Metric::MeanDiff => (
            format!("mean {field} distance from {reference_label}"),
            "points",
            false,
        ),
    };
    let models: Vec<&str> = subjects.iter().map(|step| step.model.as_str()).collect();
    let mut rows: Vec<Row> = subjects
        .iter()
        .zip(&grids)
        .map(|(step, grid)| {
            let shared = models.iter().filter(|m| **m == step.model).count() > 1;
            let measured = measure(compare.metric, grid, &reference);
            Row {
                id: step.name.clone(),
                label: if shared {
                    format!("{} ({})", step.model, step.name)
                } else {
                    step.model.clone()
                },
                provider: Some(step.provider.clone()),
                model: Some(step.model.clone()),
                value: measured.value,
                interval: measured.interval,
                n: measured.n,
                verdict: "neutral",
                words: String::new(),
                detail: measured.detail,
            }
        })
        .collect();
    sort(&mut rows, better_higher);
    judge_against_the_best(&mut rows, better_higher);
    let order = match &compare.against {
        Against::KnownOrder { order } => Some(order.clone()),
        _ => None,
    };
    let arms: Vec<String> = match &order {
        Some(order) => order.iter().flatten().cloned().collect(),
        None => plan.arms.iter().map(|arm| arm.id.clone()).collect(),
    };
    let ladder_rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let index = subjects.iter().position(|s| s.name == row.id).unwrap_or(0);
            let values: Map<String, Value> = arms
                .iter()
                .filter_map(|arm| {
                    let scores: Vec<f64> = grids[index]
                        .values()
                        .filter_map(|by_arm| by_arm.get(arm).copied())
                        .collect();
                    (!scores.is_empty()).then(|| (arm.clone(), json!(mean(&scores))))
                })
                .collect();
            json!({"id": row.id, "label": row.label, "values": values})
        })
        .collect();
    Ranked {
        compare: json!({
            "subject": "steps",
            "subjects": subjects.iter().map(|s| &s.name).collect::<Vec<_>>(),
            "against": compare.against, "metric": compare.metric.name(), "score_field": field,
        }),
        leaderboard: json!({
            "subject": "steps",
            "metric": {"id": compare.metric.name(), "label": label, "unit": unit,
                       "better": if better_higher { "higher" } else { "lower" }},
            "reference": {"kind": compare.against.kind(), "label": reference_label,
                          "value": Value::Null},
            "rows": rows.iter().map(Row::json).collect::<Vec<_>>(),
        }),
        ladder: json!({"field": field, "order": order, "arms": arms, "rows": ladder_rows}),
        install_relevant: false,
    }
}

/// A step's score per item and arm: a custom step's answer field, or the judge step's metric
/// averaged over its judges.
fn step_grid(step: &Step, field: &str, calls: &[CallResult]) -> Grid {
    let mut scores: BTreeMap<String, BTreeMap<String, Vec<f64>>> = BTreeMap::new();
    for call in calls.iter().filter(|call| call.step == step.name) {
        let by_arm = scores.entry(call.item.clone()).or_default();
        match &call.arm {
            Some(arm) => {
                if let Some(score) = call.result["answer"][field].as_f64() {
                    by_arm.entry(arm.clone()).or_default().push(score);
                }
            }
            None => {
                for (arm, metrics) in call.result["scores"].as_object().into_iter().flatten() {
                    if let Some(score) = metrics[field].as_f64() {
                        by_arm.entry(arm.clone()).or_default().push(score);
                    }
                }
            }
        }
    }
    scores
        .into_iter()
        .map(|(item, by_arm)| {
            let means = by_arm
                .into_iter()
                .filter(|(_, scores)| !scores.is_empty())
                .map(|(arm, scores)| (arm, mean(&scores)))
                .collect();
            (item, means)
        })
        .collect()
}

/// Each item's correct score from its answer's `field`: a number for every arm, or an object from
/// arm ID to number.
fn label_grid(plan: &Plan, field: &str, answers: &BTreeMap<String, Value>) -> Grid {
    answers
        .iter()
        .map(|(item, answer)| {
            let labels = match &answer[field] {
                Value::Object(by_arm) => by_arm
                    .iter()
                    .filter_map(|(arm, label)| Some((arm.clone(), label.as_f64()?)))
                    .collect(),
                label => label
                    .as_f64()
                    .map(|label| {
                        plan.arms
                            .iter()
                            .map(|arm| (arm.id.clone(), label))
                            .collect()
                    })
                    .unwrap_or_default(),
            };
            (item.clone(), labels)
        })
        .collect()
}

/// The answers a comparison against labels reads: `answers/<id>.json` for each item a call
/// scored, skipping any that are missing or not JSON.
pub fn read_answers(plan: &Plan, calls: &[CallResult]) -> BTreeMap<String, Value> {
    if !matches!(plan.comparison().against, Against::Labels { .. }) {
        return BTreeMap::new();
    }
    let folder = plan.dataset_dir().join("answers");
    let items: HashSet<&str> = calls.iter().map(|call| call.item.as_str()).collect();
    items
        .into_iter()
        .filter_map(|item| {
            let text = std::fs::read_to_string(folder.join(format!("{item}.json"))).ok()?;
            Some((item.to_string(), serde_json::from_str(&text).ok()?))
        })
        .collect()
}

struct Measured {
    value: Option<f64>,
    interval: Option<(f64, f64)>,
    n: usize,
    detail: Map<String, Value>,
}

/// One step's value on `metric` against `reference`, over the items and arms both score.
fn measure(metric: Metric, grid: &Grid, reference: &Grid) -> Measured {
    let per_item: Vec<Vec<(f64, f64)>> = grid
        .iter()
        .filter_map(|(item, by_arm)| {
            let wanted = reference.get(item)?;
            let points: Vec<(f64, f64)> = by_arm
                .iter()
                .filter_map(|(arm, score)| Some((*score, *wanted.get(arm)?)))
                .collect();
            (!points.is_empty()).then_some(points)
        })
        .collect();
    let mut detail = Map::new();
    if metric == Metric::Agreement {
        let cells: Vec<&(f64, f64)> = per_item.iter().flatten().collect();
        let agree = cells.iter().filter(|(s, r)| (s - r).abs() < SAME).count();
        detail.insert("agree".into(), json!(agree));
        let n = cells.len();
        return Measured {
            value: (n > 0).then(|| agree as f64 / n as f64),
            interval: (n > 0).then(|| wilson_ci(agree as f64, n as i64)),
            n,
            detail,
        };
    }
    let values: Vec<f64> = match metric {
        Metric::PairwiseOrder => {
            let (mut right, mut ties, mut wrong) = (0, 0, 0);
            let shares = per_item
                .iter()
                .filter_map(|points| {
                    let counts = pair_order(points);
                    right += counts.right;
                    ties += counts.ties;
                    wrong += counts.wrong;
                    (counts.total() > 0).then(|| counts.right as f64 / counts.total() as f64)
                })
                .collect();
            detail.insert("right".into(), json!(right));
            detail.insert("ties".into(), json!(ties));
            detail.insert("wrong".into(), json!(wrong));
            shares
        }
        Metric::RankCorrelation => per_item.iter().filter_map(|p| kendall_tau_b(p)).collect(),
        _ => per_item
            .iter()
            .map(|points| {
                mean(
                    &points
                        .iter()
                        .map(|(s, r)| (s - r).abs())
                        .collect::<Vec<_>>(),
                )
            })
            .collect(),
    };
    Measured {
        value: (!values.is_empty()).then(|| mean(&values)),
        interval: (!values.is_empty()).then(|| bootstrap_mean(&values, RESAMPLES, SEED)),
        n: values.len(),
        detail,
    }
}

/// Best first; rows without a value last, each group in its first order.
fn sort(rows: &mut [Row], better_higher: bool) {
    rows.sort_by(|a, b| match (a.value, b.value) {
        (Some(a), Some(b)) if better_higher => b.total_cmp(&a),
        (Some(a), Some(b)) => a.total_cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    });
}

/// Ranked steps' verdicts: the best and those whose range overlaps the best's are good, the rest
/// bad; neutral when nothing else is ranked or a step has no scores.
fn judge_against_the_best(rows: &mut [Row], better_higher: bool) {
    let valued = rows.iter().filter(|row| row.value.is_some()).count();
    let Some(best) = rows.first().and_then(|row| row.interval) else {
        return;
    };
    for (index, row) in rows.iter_mut().enumerate() {
        (row.verdict, row.words) = match row.interval {
            None => ("neutral", "no scores".to_string()),
            Some(_) if valued < 2 => ("neutral", "nothing else ranked".to_string()),
            Some(_) if index == 0 => ("good", "best".to_string()),
            Some((lo, hi))
                if (better_higher && hi >= best.0) || (!better_higher && lo <= best.1) =>
            {
                ("good", "within noise of the best".to_string())
            }
            Some(_) => ("bad", "behind the best".to_string()),
        };
    }
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A judge study on a ladder best = same > mid > worst: two custom judges and a judge step
    /// with one judge score each arm's draft on `closeness`.
    fn plan(against: Value, metric: &str) -> Plan {
        let judge = |name: &str| {
            json!({"name": name, "type": "custom", "provider": "devin", "model": "m",
                   "prompt": "Score {{draft.reply}}",
                   "schema": {"type": "object", "properties": {"closeness": {}}}})
        };
        Plan::parse(&json!({
            "question": "q", "dataset": "/data", "split": "tune", "pilot_items": 1,
            "arms": [{"id": "worst"}, {"id": "best"}, {"id": "same"}, {"id": "mid"}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "panel",
                 "judges": 1, "metrics": ["closeness"]},
                judge("j_a"), judge("j_b"),
            ],
            "primary_metric": "closeness",
            "compare": {"subject": "steps", "against": against, "metric": metric,
                        "score_field": "closeness"},
        }))
        .unwrap()
    }

    fn ladder() -> Value {
        json!({"kind": "known_order", "order": [["best", "same"], ["mid"], ["worst"]]})
    }

    fn custom(step: &str, item: &str, scores: [(&str, f64); 4]) -> Vec<CallResult> {
        scores
            .iter()
            .map(|(arm, score)| CallResult {
                step: step.to_string(),
                item: item.to_string(),
                arm: Some(arm.to_string()),
                result: json!({"answer": {"closeness": score}}),
            })
            .collect()
    }

    /// j_a orders both items' ladders right but ties best with mid on i2; j_b reverses mid and
    /// worst on i1. The judge step's one judge scores every arm 3, so it orders nothing.
    fn calls() -> Vec<CallResult> {
        let mut calls = Vec::new();
        calls.extend(custom(
            "j_a",
            "i1",
            [("best", 5.0), ("same", 5.0), ("mid", 3.0), ("worst", 1.0)],
        ));
        calls.extend(custom(
            "j_a",
            "i2",
            [("best", 4.0), ("same", 5.0), ("mid", 4.0), ("worst", 1.0)],
        ));
        calls.extend(custom(
            "j_b",
            "i1",
            [("best", 5.0), ("same", 4.0), ("mid", 1.0), ("worst", 2.0)],
        ));
        calls.extend(custom(
            "j_b",
            "i2",
            [("best", 5.0), ("same", 5.0), ("mid", 3.0), ("worst", 1.0)],
        ));
        for item in ["i1", "i2"] {
            calls.push(CallResult {
                step: "judge".into(),
                item: item.into(),
                arm: None,
                result: json!({"scores": {"best": {"closeness": 3.0}, "same": {"closeness": 3.0},
                                          "mid": {"closeness": 3.0}, "worst": {"closeness": 3.0}}}),
            });
        }
        calls
    }

    fn row<'a>(ranked: &'a Ranked, id: &str) -> &'a Value {
        ranked.leaderboard["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap()
    }

    #[test]
    fn pairwise_order_skips_tied_rungs_and_counts_a_judges_ties_as_not_right() {
        let plan = plan(ladder(), "pairwise_order");
        let ranked = rank(Some(&plan), &json!({}), &calls(), &BTreeMap::new());
        // Each item has 5 strictly ordered pairs (best-same tie skipped). j_a: 5 of 5 on i1, 4
        // of 5 on i2 (best ties mid); j_b: 4 of 5 on i1 (mid below worst), 5 of 5 on i2.
        let ids: Vec<&Value> = ranked.leaderboard["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| &row["id"])
            .collect();
        assert_eq!(ids, [&json!("j_a"), &json!("j_b"), &json!("judge")]);
        assert_eq!(row(&ranked, "j_a")["value"], json!(0.9));
        assert_eq!(
            row(&ranked, "j_a")["detail"],
            json!({"right": 9, "ties": 1, "wrong": 0})
        );
        assert_eq!(row(&ranked, "j_b")["value"], json!(0.9));
        assert_eq!(
            row(&ranked, "j_b")["detail"],
            json!({"right": 9, "ties": 0, "wrong": 1})
        );
        assert_eq!(row(&ranked, "judge")["value"], json!(0.0));
        assert_eq!(
            row(&ranked, "judge")["detail"],
            json!({"right": 0, "ties": 10, "wrong": 0})
        );
        assert_eq!(row(&ranked, "j_a")["verdict"], "good");
        assert_eq!(row(&ranked, "judge")["verdict"], "bad");
        assert_eq!(row(&ranked, "judge")["label"], "panel");
        assert_eq!(row(&ranked, "j_a")["label"], "m (j_a)");
        assert!(!ranked.install_relevant);
        assert_eq!(
            ranked.ladder["rows"][0]["values"],
            json!({"best": 4.5, "same": 5.0, "mid": 3.5, "worst": 1.0})
        );
        assert_eq!(
            ranked.ladder["arms"],
            json!(["best", "same", "mid", "worst"])
        );
    }

    #[test]
    fn rank_correlation_averages_each_items_tau_b_and_skips_an_unordered_judge() {
        let plan = plan(ladder(), "rank_correlation");
        let ranked = rank(Some(&plan), &json!({}), &calls(), &BTreeMap::new());
        // The ladder ties best and same: 5 of its 6 pairs are ordered. j_a's i1 scores tie the
        // same pair, so tau-b = 5 / sqrt(5 * 5) = 1.
        let j_a = row(&ranked, "j_a");
        let i2 = kendall_tau_b(&[(4.0, 0.0), (5.0, 0.0), (4.0, -1.0), (1.0, -2.0)]).unwrap();
        let expected = f64::midpoint(1.0, i2);
        assert!(
            (j_a["value"].as_f64().unwrap() - expected).abs() < 1e-12,
            "{j_a}"
        );
        assert_eq!(j_a["n"], json!(2));
        let judge = row(&ranked, "judge");
        assert_eq!((&judge["value"], &judge["n"]), (&Value::Null, &json!(0)));
        assert_eq!(judge["verdict"], "neutral");
        assert_eq!(ranked.leaderboard["rows"][2]["id"], "judge");
    }

    #[test]
    fn agreement_and_distance_hold_a_step_against_another_and_labels() {
        let against_j_b = plan(json!({"kind": "step", "step": "j_b"}), "agreement");
        let ranked = rank(Some(&against_j_b), &json!({}), &calls(), &BTreeMap::new());
        // j_a equals j_b on 3 of 8 scores: best on i1, same and worst on i2.
        assert_eq!(row(&ranked, "j_a")["value"], json!(0.375));
        assert_eq!(row(&ranked, "j_a")["n"], json!(8));
        assert_eq!(ranked.compare["subjects"], json!(["judge", "j_a"]));
        let labeled = plan(json!({"kind": "labels", "field": "gold"}), "mean_diff");
        let answers = BTreeMap::from([
            ("i1".to_string(), json!({"gold": 3})),
            (
                "i2".to_string(),
                json!({"gold": {"best": 5, "same": 5, "mid": 3, "worst": 1}}),
            ),
        ]);
        let ranked = rank(Some(&labeled), &json!({}), &calls(), &answers);
        assert_eq!(ranked.leaderboard["metric"]["better"], "lower");
        // The judge step scores 3: 0 from every i1 label, mean 1.5 from i2's.
        assert_eq!(row(&ranked, "judge")["value"], json!(0.75));
    }

    #[test]
    fn without_compare_the_leaderboard_is_the_stored_comparison() {
        let rows = json!([
            {"item": "i1", "source": "s", "arm": "base", "scores": [{"r": 3.0}, {"r": 5.0}]},
            {"item": "i2", "source": "s", "arm": "base", "scores": [{"r": 2.0}]},
            {"item": "i3", "source": "s", "arm": "base", "scores": [{"r": 3.0}]},
            {"item": "i1", "source": "s", "arm": "a", "scores": [{"r": 5.0}, {"r": 5.0}]},
            {"item": "i2", "source": "s", "arm": "a", "scores": [{"r": 3.0}]},
            {"item": "i3", "source": "s", "arm": "a", "scores": [{"r": 3.0}]},
            {"item": "i1", "source": "s", "arm": "b", "scores": [{"r": 1.0}]},
            {"item": "i2", "source": "s", "arm": "b", "scores": [{"r": 1.0}]},
        ]);
        let stored = super::super::execute::score(rows.as_array().unwrap(), "base", "r").unwrap();
        let result = json!({"base": "base", "primary_metric": "r", "rows": rows});
        let plan = Plan::parse(&json!({
            "question": "q", "dataset": "/data", "split": "tune", "pilot_items": 1,
            "arms": [{"id": "base"}, {"id": "a"}, {"id": "b"}],
            "steps": [{"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                      {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                       "judges": 2, "metrics": ["r"]}],
            "primary_metric": "r",
        }))
        .unwrap();
        for ranked in [
            rank(Some(&plan), &result, &[], &BTreeMap::new()),
            rank(None, &result, &[], &BTreeMap::new()),
        ] {
            assert!(ranked.install_relevant);
            assert_eq!(ranked.ladder, Value::Null);
            for arm in stored["arms"].as_array().unwrap() {
                let found = row(&ranked, arm["arm"].as_str().unwrap());
                assert_eq!(found["value"], arm["delta"]);
                assert_eq!(found["interval"], json!([arm["lo"], arm["hi"]]));
                assert_eq!(found["n"], arm["n"]);
                let verdict = match arm["clears"].as_str().unwrap() {
                    "up" => "good",
                    "down" => "bad",
                    _ => "neutral",
                };
                assert_eq!(found["verdict"], verdict);
            }
            let ids: Vec<&Value> = ranked.leaderboard["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| &row["id"])
                .collect();
            assert_eq!(ids, [&json!("a"), &json!("b")], "best first");
        }
    }
}
