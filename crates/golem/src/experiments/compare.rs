//! A result's leaderboard: the arms or steps the plan's `compare` block ranks, best first by the
//! default metric, each with its value on every metric the comparison computes, a 95% range, the
//! ranks it could hold given the ranges (`rank_range`), and a tone against that metric's leader;
//! and, when steps are ranked, the ladder table of each step's mean score per arm and what the
//! views beyond the leaderboard draw (`Study`). A plan without `compare` ranks each arm by its
//! difference from the base arm, the numbers `execute` stores in the result's `comparison`.
//!
//! The leaderboard is computed when the result is read, from the judged rows and the succeeded
//! calls, so an experiment that finished before a measure changed reads with the new one.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use golem_eval::hillclimb::{
    Clears, JudgedAnswer, bootstrap_items, bootstrap_mean, compare, kendall_tau_b, pair_order,
    pearson, quadratic_kappa,
};
use serde_json::{Map, Value, json};

use super::plan::{Against, Compare, Metric, Plan, Step, Subject};
use super::store::CallResult;

/// Bootstrap resamples and seed, the arm comparison's, so a result repeats.
pub const RESAMPLES: usize = 4000;
pub const SEED: u64 = 0;

/// Two scores at most this far apart agree: half a point, so 3 and 3.5 agree and 3 and 4 don't.
pub const AGREE_WITHIN: f64 = 0.5;
/// Leeway for scores that are averages of judges' scores, such as 3.4999999.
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
    /// The comparison with its defaults filled in: subjects, metrics, score field.
    pub compare: Value,
    pub leaderboard: Value,
    /// Each ranked step's mean score per arm; null when arms are ranked.
    pub ladder: Value,
    /// Whether an arm could be installed: false when steps are ranked, since the arms are then
    /// fixtures.
    pub install_relevant: bool,
    /// What the views beyond the leaderboard draw when steps are ranked; never printed.
    pub study: Option<Study>,
}

/// A step study's numbers beyond the leaderboard, each step in leaderboard order.
pub struct Study {
    /// What the views call the ranked steps: "judge" when none is a draft step, as in a study of
    /// judges, else "step".
    pub noun: &'static str,
    /// The score field the steps answer.
    pub field: String,
    /// How often each pair of ranked steps agree; none with fewer than two scored steps.
    pub agreement: Option<Agreement>,
    /// Each step's item scores per rung of the known order; empty without a known order.
    pub spread: Vec<Spread>,
    pub costs: Vec<StepCost>,
    /// The known order, best rung first, when the steps are held against one.
    pub order: Option<Vec<Vec<String>>>,
    /// Every ranked step's score per item and arm, in leaderboard order, steps with no score
    /// included: what `experiment-results` serves as `step_scores` and the result's per-question
    /// views read.
    pub scores: Vec<StepScores>,
}

/// One ranked step's score per item and arm: a custom step's answer, or a judge step's mean over
/// its judges (`judges`).
pub struct StepScores {
    pub id: String,
    pub label: String,
    pub model: String,
    /// The thinking levels the step's calls recorded passing their CLI, such as `high`, joined
    /// with " / " if a resumed run changed it; none when no call recorded one: a model whose name
    /// carries its level, or a run from before calls recorded it.
    pub effort: Option<String>,
    /// How many calls each score averages: a judge step's `judges`, else 1.
    pub judges: usize,
    /// item -> arm -> score
    pub grid: BTreeMap<String, BTreeMap<String, f64>>,
}

/// Agreement between ranked steps, ordered so steps that agree sit together.
pub struct Agreement {
    pub ids: Vec<String>,
    pub labels: Vec<String>,
    /// One row per step in `ids` order; none on the diagonal and for pairs with no shared score.
    pub cells: Vec<Vec<Option<PairAgreement>>>,
}

/// Two steps' scores of the same items and arms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairAgreement {
    /// Share of shared scores within `AGREE_WITHIN` of each other.
    pub within: f64,
    /// Quadratic-weighted kappa; none when neither step's scores vary.
    pub kappa: Option<f64>,
    /// How many item and arm scores both steps have.
    pub n: usize,
}

/// One step's item scores per rung, best rung first: each rung's arms and their scores.
pub struct Spread {
    pub id: String,
    pub label: String,
    pub rungs: Vec<(Vec<String>, Vec<f64>)>,
}

/// One ranked step's cost and time per item, when its calls recorded them.
pub struct StepCost {
    pub id: String,
    pub label: String,
    pub model: String,
    pub usd_per_item: Option<f64>,
    pub seconds_per_item: Option<f64>,
    /// The default metric's value and range.
    pub value: Option<f64>,
    pub interval: Option<(f64, f64)>,
}

/// item -> arm -> score
type Grid = BTreeMap<String, BTreeMap<String, f64>>;

/// A metric as the leaderboard lists it.
struct Defined {
    metric: Metric,
    label: String,
    unit: &'static str,
}

impl Defined {
    fn json(&self) -> Value {
        json!({"id": self.metric.name(), "label": self.label, "unit": self.unit,
               "better": if self.metric.higher_is_better() { "higher" } else { "lower" }})
    }
}

fn define(metric: Metric, field: &str, reference: &str) -> Defined {
    let (label, unit) = match metric {
        Metric::MeanDiff => (format!("{field} difference from {reference}"), "points"),
        Metric::PairwiseOrder => ("rung pairs ordered right".to_string(), "share"),
        Metric::Separation => (
            "smallest gap between neighboring rungs".to_string(),
            "points",
        ),
        Metric::RankCorrelation => (
            format!("rank correlation with {reference} (tau-b per item)"),
            "tau-b",
        ),
        Metric::ExactOrder => ("items ordered exactly right".to_string(), "share"),
        Metric::MeanAbsError => (format!("mean {field} distance from {reference}"), "points"),
        Metric::Agreement => (format!("{field} within 0.5 of {reference}"), "share"),
        Metric::Correlation => (format!("correlation with {reference} (Pearson)"), "r"),
    };
    Defined {
        metric,
        label,
        unit,
    }
}

/// One metric's numbers for one row.
#[derive(Default)]
struct Measured {
    value: Option<f64>,
    interval: Option<(f64, f64)>,
    n: usize,
    detail: Map<String, Value>,
}

struct Row {
    id: String,
    label: String,
    provider: Option<String>,
    model: Option<String>,
    /// One per metric, in the leaderboard's metric order; the default's first is not assumed.
    measured: Vec<Measured>,
    verdict: &'static str,
    words: String,
    /// Per metric: rank range and tone.
    ranks: Vec<Option<(usize, usize)>>,
    tones: Vec<&'static str>,
}

impl Row {
    fn json(&self, metrics: &[Defined], default: usize) -> Value {
        let main = &self.measured[default];
        let mut detail = Map::new();
        for measured in &self.measured {
            detail.extend(measured.detail.clone());
        }
        let by_metric: Map<String, Value> = metrics
            .iter()
            .enumerate()
            .map(|(index, defined)| {
                let measured = &self.measured[index];
                (
                    defined.metric.name().to_string(),
                    json!({
                        "value": measured.value,
                        "interval": measured.interval.map(|(lo, hi)| [lo, hi]),
                        "n": measured.n,
                        "rank_range": self.ranks[index].map(|(best, worst)| [best, worst]),
                        "tone": self.tones[index],
                    }),
                )
            })
            .collect();
        json!({
            "id": self.id, "label": self.label, "provider": self.provider, "model": self.model,
            "value": main.value, "interval": main.interval.map(|(lo, hi)| [lo, hi]),
            "n": main.n, "verdict": self.verdict, "words": self.words, "detail": detail,
            "by_metric": by_metric,
        })
    }
}

/// Ranks what the plan's comparison names. `answers` holds each item's `answers/<id>.json`,
/// which only a comparison against labels reads.
pub fn rank(
    plan: &Plan,
    result: &Value,
    calls: &[CallResult],
    answers: &BTreeMap<String, Value>,
) -> Ranked {
    let compare = plan.comparison();
    let field = plan.score_field();
    if compare.subject == Subject::Arms {
        let base = result["base"].as_str().unwrap_or_default();
        return rank_arms(result, base, &field, &plan.compare_subjects());
    }
    rank_steps(plan, &compare, &field, calls, answers, true)
}

/// The top row of the leaderboard [`rank`] gives a study that ranks steps, as the experiments
/// list names its leader, without the rows' ranges: the order comes from each row's value alone,
/// and resampling every step on every metric for ranges took most of the list's time. `calls`
/// need hold only [`leader_steps`]'s. None when the plan ranks arms or no step was ranked.
pub fn leader(
    plan: &Plan,
    calls: &[CallResult],
    answers: &BTreeMap<String, Value>,
) -> Option<Value> {
    let compare = plan.comparison();
    if compare.subject == Subject::Arms {
        return None;
    }
    let ranked = rank_steps(plan, &compare, &plan.score_field(), calls, answers, false);
    ranked.leaderboard["rows"].get(0).cloned()
}

/// The steps whose calls [`leader`] reads: the ranked steps and the step they're held against.
pub fn leader_steps(plan: &Plan) -> Vec<String> {
    let mut steps = plan.compare_subjects();
    if let Against::Step { step } = plan.comparison().against {
        steps.push(step);
    }
    steps
}

/// Each arm against the base on `field`: the paired bootstrap `execute` scores with. Its one
/// metric's tone is against the base, not a leader: the base is what an arm must beat.
fn rank_arms(result: &Value, base: &str, field: &str, subjects: &[String]) -> Ranked {
    let rows = result["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let comparison = compare(&judged_answers(rows), base, field, RESAMPLES, SEED);
    let mut ranked: Vec<Row> = subjects
        .iter()
        .map(|arm| {
            let found = comparison.arms.iter().find(|d| &d.arm == arm);
            let (verdict, words, tone) = match found.map(|d| d.clears) {
                Some(Clears::Up) => ("good", format!("beats {base}"), "better"),
                Some(Clears::Down) => ("bad", format!("worse than {base}"), "worse"),
                Some(Clears::None) => ("neutral", "within noise".to_string(), "inconclusive"),
                None => (
                    "neutral",
                    format!("no item scored with {base}"),
                    "inconclusive",
                ),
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
                measured: vec![Measured {
                    value: found.map(|d| d.delta),
                    interval: found.map(|d| (d.lo, d.hi)),
                    n: found.map_or(0, |d| d.n),
                    detail,
                }],
                verdict,
                words,
                ranks: Vec::new(),
                tones: vec![tone],
            }
        })
        .collect();
    sort(&mut ranked, 0, true);
    let metrics = [define(Metric::MeanDiff, field, base)];
    let ranks = rank_ranges(&ranked, 0, true);
    for (row, range) in ranked.iter_mut().zip(ranks) {
        row.ranks = vec![range];
    }
    Ranked {
        compare: json!({
            "subject": "arms", "subjects": subjects, "against": {"kind": "base_arm"},
            "metric": "mean_diff", "metrics": ["mean_diff"], "score_field": field,
        }),
        leaderboard: json!({
            "subject": "arms",
            "metric": metrics[0].json(),
            "metrics": [metrics[0].json()],
            "metric_default": "mean_diff",
            "reference": {"kind": "base_arm", "label": format!("base arm {base}"), "value": 0.0},
            "rows": ranked.iter().map(|row| row.json(&metrics, 0)).collect::<Vec<_>>(),
        }),
        ladder: Value::Null,
        install_relevant: true,
        study: None,
    }
}

fn rank_steps(
    plan: &Plan,
    compare: &Compare,
    field: &str,
    calls: &[CallResult],
    answers: &BTreeMap<String, Value>,
    ranged: bool,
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
    let order = match &compare.against {
        Against::KnownOrder { order } => Some(order.clone()),
        _ => None,
    };
    let reference: Grid = match &compare.against {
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
    let (list, default_metric) = compare.resolved_metrics();
    let metrics: Vec<Defined> = list
        .iter()
        .map(|metric| define(*metric, field, &reference_label))
        .collect();
    let default = list.iter().position(|m| *m == default_metric).unwrap_or(0);
    let better_higher = default_metric.higher_is_better();
    let models: Vec<&str> = subjects.iter().map(|step| step.model.as_str()).collect();
    let mut rows: Vec<Row> = subjects
        .iter()
        .zip(&grids)
        .map(|(step, grid)| {
            let shared = models.iter().filter(|m| **m == step.model).count() > 1;
            let per_item = points(grid, &reference);
            Row {
                id: step.name.clone(),
                label: if shared {
                    format!("{} ({})", step.model, step.name)
                } else {
                    step.model.clone()
                },
                provider: Some(step.provider.clone()),
                model: Some(step.model.clone()),
                measured: list
                    .iter()
                    .map(|m| measure(*m, &per_item, ranged))
                    .collect(),
                verdict: "neutral",
                words: String::new(),
                ranks: Vec::new(),
                tones: Vec::new(),
            }
        })
        .collect();
    sort(&mut rows, default, better_higher);
    judge_against_the_best(&mut rows, default, better_higher);
    for (index, metric) in list.iter().enumerate() {
        let higher = metric.higher_is_better();
        let ranks = rank_ranges(&rows, index, higher);
        let tones = tones(&rows, index, higher);
        for ((row, range), tone) in rows.iter_mut().zip(ranks).zip(tones) {
            row.ranks.push(range);
            row.tones.push(tone);
        }
    }
    let arms: Vec<String> = match &order {
        Some(order) => order.iter().flatten().cloned().collect(),
        None => plan.arms.iter().map(|arm| arm.id.clone()).collect(),
    };
    let grid_of = |row: &Row| {
        let index = subjects.iter().position(|s| s.name == row.id).unwrap_or(0);
        &grids[index]
    };
    let ladder_rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let values: Map<String, Value> = arms
                .iter()
                .filter_map(|arm| {
                    let scores: Vec<f64> = grid_of(row)
                        .values()
                        .filter_map(|by_arm| by_arm.get(arm).copied())
                        .collect();
                    (!scores.is_empty()).then(|| (arm.clone(), json!(mean(&scores))))
                })
                .collect();
            json!({"id": row.id, "label": row.label, "values": values})
        })
        .collect();
    let scored: Vec<(&Row, &Grid)> = rows
        .iter()
        .filter(|row| !grid_of(row).is_empty())
        .map(|row| (row, grid_of(row)))
        .collect();
    let spread = order
        .iter()
        .flat_map(|order| {
            scored.iter().map(move |(row, grid)| Spread {
                id: row.id.clone(),
                label: row.label.clone(),
                rungs: order
                    .iter()
                    .map(|arms| {
                        let scores = grid
                            .values()
                            .flat_map(|by_arm| arms.iter().filter_map(|arm| by_arm.get(arm)))
                            .copied()
                            .collect();
                        (arms.clone(), scores)
                    })
                    .collect(),
            })
        })
        .collect();
    let costs = rows
        .iter()
        .map(|row| step_cost(row, default, calls))
        .collect();
    let scores = rows
        .iter()
        .map(|row| {
            let step = subjects.iter().find(|s| s.name == row.id);
            StepScores {
                id: row.id.clone(),
                label: row.label.clone(),
                model: row.model.clone().unwrap_or_default(),
                effort: step_effort(&row.id, calls),
                judges: step
                    .filter(|step| step.kind == "judge")
                    .and_then(|step| step.judges)
                    .unwrap_or(1),
                grid: grid_of(row).clone(),
            }
        })
        .collect();
    let study = Study {
        order: order.clone(),
        scores,
        noun: if subjects.iter().any(|step| step.kind == "draft") {
            "step"
        } else {
            "judge"
        },
        field: field.to_string(),
        agreement: agreement(&scored),
        spread,
        costs,
    };
    Ranked {
        compare: json!({
            "subject": "steps",
            "subjects": subjects.iter().map(|s| &s.name).collect::<Vec<_>>(),
            "against": compare.against, "metric": default_metric.name(),
            "metrics": list.iter().map(|m| m.name()).collect::<Vec<_>>(), "score_field": field,
        }),
        leaderboard: json!({
            "subject": "steps",
            "metric": metrics[default].json(),
            "metrics": metrics.iter().map(Defined::json).collect::<Vec<_>>(),
            "metric_default": default_metric.name(),
            "reference": {"kind": compare.against.kind(), "label": reference_label,
                          "value": Value::Null},
            "rows": rows.iter().map(|row| row.json(&metrics, default)).collect::<Vec<_>>(),
        }),
        ladder: json!({"field": field, "order": order, "arms": arms, "rows": ladder_rows}),
        install_relevant: false,
        study: Some(study),
    }
}

/// Each item's (score, reference) points over the arms both score; items with none are left out.
fn points(grid: &Grid, reference: &Grid) -> Vec<Vec<(f64, f64)>> {
    grid.iter()
        .filter_map(|(item, by_arm)| {
            let wanted = reference.get(item)?;
            let points: Vec<(f64, f64)> = by_arm
                .iter()
                .filter_map(|(arm, score)| Some((*score, *wanted.get(arm)?)))
                .collect();
            (!points.is_empty()).then_some(points)
        })
        .collect()
}

/// The distinct thinking levels `step`'s calls recorded, or none when none recorded one.
fn step_effort(step: &str, calls: &[CallResult]) -> Option<String> {
    let efforts: BTreeSet<&str> = calls
        .iter()
        .filter(|call| call.step == step)
        .filter_map(|call| call.result["effort"].as_str())
        .collect();
    (!efforts.is_empty()).then(|| efforts.into_iter().collect::<Vec<_>>().join(" / "))
}

/// A step's cost and time per item: its succeeded calls' totals over the items they scored, so a
/// judge step that scores every arm in one call compares with a custom step that makes one call
/// per arm. Cost only when every call recorded one.
fn step_cost(row: &Row, default: usize, calls: &[CallResult]) -> StepCost {
    let own: Vec<&CallResult> = calls.iter().filter(|call| call.step == row.id).collect();
    let items = own
        .iter()
        .map(|call| call.item.as_str())
        .collect::<HashSet<_>>()
        .len() as f64;
    let costs: Vec<f64> = own
        .iter()
        .filter_map(|call| call.result["usage"]["cost_usd"].as_f64())
        .collect();
    let seconds: Vec<f64> = own
        .iter()
        .filter_map(|call| call.duration_ms.map(|ms| ms as f64 / 1000.0))
        .collect();
    StepCost {
        id: row.id.clone(),
        label: row.label.clone(),
        model: row.model.clone().unwrap_or_default(),
        usd_per_item: (!own.is_empty() && costs.len() == own.len())
            .then(|| costs.iter().sum::<f64>() / items),
        seconds_per_item: (seconds.len() == own.len() && !own.is_empty())
            .then(|| seconds.iter().sum::<f64>() / items),
        value: row.measured[default].value,
        interval: row.measured[default].interval,
    }
}

/// Every pair of scored steps' agreement over the item and arm scores both have, with the steps
/// in a greedy nearest-neighbour order: the step that agrees most with the rest first, then each
/// time the unplaced step that agrees most with the last placed. Good enough to put agreeing
/// judges side by side for the 20-odd judges a study runs; a real seriation would matter only
/// for far larger matrices.
fn agreement(scored: &[(&Row, &Grid)]) -> Option<Agreement> {
    if scored.len() < 2 {
        return None;
    }
    let pair = |a: &Grid, b: &Grid| {
        let shared: Vec<(f64, f64)> = a
            .iter()
            .filter_map(|(item, by_arm)| Some((by_arm, b.get(item)?)))
            .flat_map(|(x, y)| {
                x.iter()
                    .filter_map(|(arm, score)| Some((*score, *y.get(arm)?)))
            })
            .collect();
        (!shared.is_empty()).then(|| PairAgreement {
            within: shared
                .iter()
                .filter(|(x, y)| (x - y).abs() <= AGREE_WITHIN + SAME)
                .count() as f64
                / shared.len() as f64,
            kappa: quadratic_kappa(&shared),
            n: shared.len(),
        })
    };
    let n = scored.len();
    let full: Vec<Vec<Option<PairAgreement>>> = (0..n)
        .map(|i| {
            (0..n)
                .map(|j| (i != j).then(|| pair(scored[i].1, scored[j].1)).flatten())
                .collect()
        })
        .collect();
    let within = |i: usize, j: usize| full[i][j].map_or(-1.0, |cell| cell.within);
    let overall = |i: usize| {
        (0..n)
            .filter(|j| *j != i)
            .map(|j| within(i, j))
            .sum::<f64>()
    };
    let first = (0..n)
        .max_by(|a, b| overall(*a).total_cmp(&overall(*b)).then(b.cmp(a)))
        .unwrap_or(0);
    let mut placed = vec![first];
    while placed.len() < n {
        let last = placed[placed.len() - 1];
        let next = (0..n)
            .filter(|j| !placed.contains(j))
            .max_by(|a, b| within(last, *a).total_cmp(&within(last, *b)).then(b.cmp(a)))
            .unwrap_or(0);
        placed.push(next);
    }
    Some(Agreement {
        ids: placed.iter().map(|&i| scored[i].0.id.clone()).collect(),
        labels: placed.iter().map(|&i| scored[i].0.label.clone()).collect(),
        cells: placed
            .iter()
            .map(|&i| placed.iter().map(|&j| full[i][j]).collect())
            .collect(),
    })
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

/// One step's value on `metric` from each item's (score, reference) points, and when `ranged`
/// its range. Every range comes from resampling items; `n` counts the items the value rests on.
fn measure(metric: Metric, per_item: &[Vec<(f64, f64)>], ranged: bool) -> Measured {
    let mut detail = Map::new();
    if metric == Metric::Correlation {
        // Pooled over every item and arm, since one label per item makes each item's own
        // correlation undefined.
        let pooled = |items: &[usize]| {
            let cells: Vec<(f64, f64)> = items
                .iter()
                .flat_map(|&item| per_item[item].iter().copied())
                .collect();
            pearson(&cells)
        };
        let all: Vec<usize> = (0..per_item.len()).collect();
        let value = pooled(&all);
        return Measured {
            value,
            interval: value
                .filter(|_| ranged)
                .and_then(|_| bootstrap_items(per_item.len(), RESAMPLES, SEED, pooled)),
            n: per_item.len(),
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
        Metric::Separation => per_item.iter().filter_map(|p| separation(p)).collect(),
        Metric::RankCorrelation => per_item.iter().filter_map(|p| kendall_tau_b(p)).collect(),
        Metric::ExactOrder => per_item
            .iter()
            .filter_map(|points| {
                let counts = pair_order(points);
                (counts.total() > 0).then_some(if counts.right == counts.total() {
                    1.0
                } else {
                    0.0
                })
            })
            .collect(),
        Metric::Agreement => {
            let (mut agree, mut scores) = (0, 0);
            let shares = per_item
                .iter()
                .map(|points| {
                    let close = points
                        .iter()
                        .filter(|(s, r)| (s - r).abs() <= AGREE_WITHIN + SAME)
                        .count();
                    agree += close;
                    scores += points.len();
                    close as f64 / points.len() as f64
                })
                .collect();
            detail.insert("agree".into(), json!(agree));
            detail.insert("scores".into(), json!(scores));
            shares
        }
        // Steps never take mean_diff, which ranks arms; it would measure distance like this.
        Metric::MeanAbsError | Metric::MeanDiff | Metric::Correlation => per_item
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
        interval: (ranged && !values.is_empty()).then(|| bootstrap_mean(&values, RESAMPLES, SEED)),
        n: values.len(),
        detail,
    }
}

/// One item's smallest score gap between adjacent rungs, best rung first: the rungs are the
/// distinct reference values; none with fewer than two rungs scored. Scores 5, 3, 1 on three rungs
/// give 2, and 5, 4.9, 1 give 0.1; a step that scores the lower rung higher gets a negative gap.
/// The mean gap would reduce to (top − bottom) / steps, the same for every judge that scores the
/// ends 5 and 1, so the smallest gap is what tells judges apart.
fn separation(points: &[(f64, f64)]) -> Option<f64> {
    let mut rungs: Vec<(f64, Vec<f64>)> = Vec::new();
    for (score, reference) in points {
        match rungs.iter_mut().find(|(r, _)| r == reference) {
            Some((_, scores)) => scores.push(*score),
            None => rungs.push((*reference, vec![*score])),
        }
    }
    rungs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let means: Vec<f64> = rungs.iter().map(|(_, scores)| mean(scores)).collect();
    let gaps: Vec<f64> = means.windows(2).map(|w| w[0] - w[1]).collect();
    gaps.into_iter().reduce(f64::min)
}

/// Best first by metric `index`; rows without a value last, each group in its first order.
fn sort(rows: &mut [Row], index: usize, better_higher: bool) {
    rows.sort_by(
        |a, b| match (a.measured[index].value, b.measured[index].value) {
            (Some(a), Some(b)) if better_higher => b.total_cmp(&a),
            (Some(a), Some(b)) => a.total_cmp(&b),
            (a, b) => b.is_some().cmp(&a.is_some()),
        },
    );
}

/// A row's range on metric `index`, its value alone when it has no range.
fn range_of(row: &Row, index: usize) -> Option<(f64, f64)> {
    let measured = &row.measured[index];
    measured.interval.or(measured.value.map(|v| (v, v)))
}

/// Whether range `a` is wholly better than range `b`: no overlap, on the good side.
fn clears(a: (f64, f64), b: (f64, f64), better_higher: bool) -> bool {
    if better_higher { a.0 > b.1 } else { a.1 < b.0 }
}

/// Each row's ranks on metric `index`, as LMArena counts them: best = 1 + the rows whose range
/// is wholly better than its own; worst = the scored rows minus those whose range is wholly
/// worse. Rank 1 is the best for the metric's direction; none for a row with no value.
fn rank_ranges(rows: &[Row], index: usize, better_higher: bool) -> Vec<Option<(usize, usize)>> {
    let ranges: Vec<Option<(f64, f64)>> = rows.iter().map(|row| range_of(row, index)).collect();
    let scored: Vec<(f64, f64)> = ranges.iter().flatten().copied().collect();
    ranges
        .iter()
        .map(|own| {
            let own = (*own)?;
            let above = scored
                .iter()
                .filter(|other| clears(**other, own, better_higher))
                .count();
            let below = scored
                .iter()
                .filter(|other| clears(own, **other, better_higher))
                .count();
            Some((1 + above, scored.len() - below))
        })
        .collect()
}

/// Each row's tone on metric `index` against that metric's leader, the best value: the leader
/// is `better` when its range clears every other row's, another row `worse` when the leader's
/// range clears its own; the rest, and rows with no value, `inconclusive`.
fn tones(rows: &[Row], index: usize, better_higher: bool) -> Vec<&'static str> {
    let leader = rows
        .iter()
        .enumerate()
        .filter_map(|(at, row)| Some((at, row.measured[index].value?)))
        .reduce(|best, next| {
            let ahead = if better_higher {
                next.1 > best.1
            } else {
                next.1 < best.1
            };
            if ahead { next } else { best }
        })
        .map(|(at, _)| at);
    let Some(leader) = leader else {
        return vec!["inconclusive"; rows.len()];
    };
    let Some(top) = range_of(&rows[leader], index) else {
        return vec!["inconclusive"; rows.len()];
    };
    let others: Vec<(f64, f64)> = rows
        .iter()
        .enumerate()
        .filter(|(at, _)| *at != leader)
        .filter_map(|(_, row)| range_of(row, index))
        .collect();
    rows.iter()
        .enumerate()
        .map(|(at, row)| match range_of(row, index) {
            None => "inconclusive",
            Some(_) if at == leader => {
                if !others.is_empty() && others.iter().all(|o| clears(top, *o, better_higher)) {
                    "better"
                } else {
                    "inconclusive"
                }
            }
            Some(own) if clears(top, own, better_higher) => "worse",
            Some(_) => "inconclusive",
        })
        .collect()
}

/// Ranked steps' verdicts on the default metric: the best and those whose range overlaps the
/// best's are good, the rest bad; neutral when nothing else is ranked or a step has no scores.
fn judge_against_the_best(rows: &mut [Row], index: usize, better_higher: bool) {
    let valued = rows
        .iter()
        .filter(|row| row.measured[index].value.is_some())
        .count();
    let Some(best) = rows.first().and_then(|row| row.measured[index].interval) else {
        return;
    };
    for (position, row) in rows.iter_mut().enumerate() {
        (row.verdict, row.words) = match row.measured[index].interval {
            None => ("neutral", "no scores".to_string()),
            Some(_) if valued < 2 => ("neutral", "nothing else ranked".to_string()),
            Some(_) if position == 0 => ("good", "best".to_string()),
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
                duration_ms: Some(1000),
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
                duration_ms: Some(4000),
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
        let ranked = rank(&plan, &json!({}), &calls(), &BTreeMap::new());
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
        let ranked = rank(&plan, &json!({}), &calls(), &BTreeMap::new());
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

    fn by_metric<'a>(ranked: &'a Ranked, id: &str, metric: &str) -> &'a Value {
        &row(ranked, id)["by_metric"][metric]
    }

    fn close(value: &Value, expected: f64) {
        let found = value.as_f64().unwrap_or(f64::NAN);
        assert!((found - expected).abs() < 1e-12, "{found} != {expected}");
    }

    #[test]
    fn a_known_order_computes_every_ladder_metric_with_the_plans_metric_as_default() {
        let plan = plan(ladder(), "separation");
        let ranked = rank(&plan, &json!({}), &calls(), &BTreeMap::new());
        let ids: Vec<&Value> = ranked.leaderboard["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| &m["id"])
            .collect();
        assert_eq!(
            ids,
            [
                &json!("separation"),
                &json!("pairwise_order"),
                &json!("rank_correlation"),
                &json!("exact_order")
            ]
        );
        assert_eq!(ranked.leaderboard["metric_default"], "separation");
        assert_eq!(
            ranked.leaderboard["metric"]["label"],
            "smallest gap between neighboring rungs"
        );
        assert_eq!(
            ranked.compare["metrics"],
            json!([
                "separation",
                "pairwise_order",
                "rank_correlation",
                "exact_order"
            ])
        );
        // Separation, rung means best first: j_a i1 5, 3, 1 (gaps 2, 2) and i2 4.5, 4, 1 (0.5,
        // 3), so (2 + 1.75) / 2; j_b i1 4.5, 1, 2 (3.5, -1) and i2 5, 3, 1, so (1.25 + 2) / 2.
        close(&row(&ranked, "j_a")["value"], 1.25);
        close(&by_metric(&ranked, "j_b", "separation")["value"], 0.5);
        close(&by_metric(&ranked, "judge", "separation")["value"], 0.0);
        assert_eq!(row(&ranked, "j_a")["verdict"], "good");
        // Exact order: j_a ties best with mid on i2, j_b reverses mid and worst on i1; arms in
        // the tied top rung may score anything (j_a's i2 same 5 above best 4 is fine).
        close(&by_metric(&ranked, "j_a", "exact_order")["value"], 0.5);
        close(&by_metric(&ranked, "j_b", "exact_order")["value"], 0.5);
        close(&by_metric(&ranked, "judge", "exact_order")["value"], 0.0);
        close(&by_metric(&ranked, "j_a", "pairwise_order")["value"], 0.9);
        assert_eq!(
            by_metric(&ranked, "judge", "rank_correlation")["value"],
            Value::Null
        );
        assert_eq!(
            by_metric(&ranked, "judge", "rank_correlation")["rank_range"],
            Value::Null
        );
        // The panel's separation range [0, 0] overlaps j_b's smallest gaps, which reach 0.
        assert_eq!(
            by_metric(&ranked, "judge", "separation")["rank_range"],
            json!([2, 3])
        );
        assert_eq!(by_metric(&ranked, "judge", "separation")["tone"], "worse");
        assert_eq!(
            by_metric(&ranked, "j_a", "separation")["rank_range"],
            json!([1, 2])
        );
        assert_eq!(
            by_metric(&ranked, "j_a", "separation")["tone"],
            "inconclusive"
        );
        assert_eq!(by_metric(&ranked, "j_a", "separation")["n"], json!(2));
    }

    #[test]
    fn separation_is_negative_when_lower_rungs_score_higher() {
        // Reference: rung 0 best, then -1, -2. Scores reversed.
        let reversed = [(1.0, 0.0), (3.0, -1.0), (5.0, -2.0)];
        assert_eq!(separation(&reversed), Some(-2.0));
        assert_eq!(separation(&[(4.0, 0.0), (2.0, 0.0)]), None);
        // Tied rung members average: (5 + 3) / 2 = 4 over 1.
        assert_eq!(
            separation(&[(5.0, 0.0), (3.0, 0.0), (1.0, -1.0)]),
            Some(3.0)
        );
    }

    #[test]
    fn agreement_allows_half_a_point_and_counts_items() {
        let measured = measure(
            Metric::Agreement,
            &[vec![(3.5, 3.0), (4.0, 3.0)], vec![(2.0, 2.0)]],
            true,
        );
        // Per item: 1 of 2, then 1 of 1.
        assert_eq!(measured.value, Some(0.75));
        assert_eq!(measured.n, 2);
        assert_eq!(measured.detail["agree"], json!(2));
        assert_eq!(measured.detail["scores"], json!(3));
    }

    #[test]
    fn the_leader_is_ranks_top_row_from_the_ranked_steps_calls_alone() {
        let answers = BTreeMap::from([
            ("i1".to_string(), json!({"gold": 5})),
            ("i2".to_string(), json!({"gold": 1})),
        ]);
        for (against, metric) in [
            (ladder(), "pairwise_order"),
            (ladder(), "separation"),
            (json!({"kind": "step", "step": "j_b"}), "agreement"),
            (json!({"kind": "labels", "field": "gold"}), "mean_abs_error"),
        ] {
            let plan = plan(against.clone(), metric);
            let ranked = rank(&plan, &json!({}), &calls(), &answers);
            let steps = leader_steps(&plan);
            let own: Vec<CallResult> = (calls().into_iter())
                .filter(|call| steps.contains(&call.step))
                .collect();
            let leader = leader(&plan, &own, &answers).unwrap();
            let top = &ranked.leaderboard["rows"][0];
            assert_eq!(
                (&leader["id"], &leader["label"], &leader["value"]),
                (&top["id"], &top["label"], &top["value"]),
                "{against} {metric}"
            );
            assert_eq!(leader["interval"], Value::Null, "no ranges");
        }
        let arms = Plan::parse(&json!({
            "question": "q", "dataset": "/data", "split": "tune", "pilot_items": 1,
            "arms": [{"id": "a"}, {"id": "b"}],
            "steps": [{"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                       "judges": 1, "metrics": ["closeness"]}],
            "primary_metric": "closeness",
        }))
        .unwrap();
        assert_eq!(leader(&arms, &calls(), &answers), None);
    }

    #[test]
    fn labels_and_steps_compute_distance_agreement_and_correlation() {
        let against_j_b = plan(json!({"kind": "step", "step": "j_b"}), "agreement");
        let ranked = rank(&against_j_b, &json!({}), &calls(), &BTreeMap::new());
        // j_a is within 0.5 of j_b on 1 of 4 scores on i1 and 2 of 4 on i2.
        assert_eq!(row(&ranked, "j_a")["value"], json!(0.375));
        assert_eq!(row(&ranked, "j_a")["n"], json!(2));
        assert_eq!(ranked.compare["subjects"], json!(["judge", "j_a"]));
        assert_eq!(
            ranked.compare["metrics"],
            json!(["agreement", "mean_abs_error", "correlation"])
        );
        let labeled = plan(json!({"kind": "labels", "field": "gold"}), "mean_abs_error");
        let answers = BTreeMap::from([
            ("i1".to_string(), json!({"gold": 3})),
            (
                "i2".to_string(),
                json!({"gold": {"best": 5, "same": 5, "mid": 3, "worst": 1}}),
            ),
        ]);
        let ranked = rank(&labeled, &json!({}), &calls(), &answers);
        assert_eq!(ranked.leaderboard["metric"]["better"], "lower");
        // The judge step scores 3: 0 from every i1 label, mean 1.5 from i2's.
        assert_eq!(row(&ranked, "judge")["value"], json!(0.75));
        assert_eq!(ranked.leaderboard["rows"][0]["id"], "judge", "lowest first");
        // Within 0.5: all 4 on i1, 1 of 4 on i2.
        close(&by_metric(&ranked, "judge", "agreement")["value"], 0.625);
        // A constant judge has no correlation.
        assert_eq!(
            by_metric(&ranked, "judge", "correlation")["value"],
            Value::Null
        );
        let j_a = [
            (5.0, 3.0),
            (5.0, 3.0),
            (3.0, 3.0),
            (1.0, 3.0),
            (4.0, 5.0),
            (5.0, 5.0),
            (4.0, 3.0),
            (1.0, 1.0),
        ];
        close(
            &by_metric(&ranked, "j_a", "correlation")["value"],
            pearson(&j_a).unwrap(),
        );
        assert!(by_metric(&ranked, "j_a", "correlation")["interval"].is_array());
    }

    fn scored(id: &str, value: Option<f64>, interval: Option<(f64, f64)>) -> Row {
        Row {
            id: id.into(),
            label: id.into(),
            provider: None,
            model: None,
            measured: vec![Measured {
                value,
                interval,
                ..Measured::default()
            }],
            verdict: "neutral",
            words: String::new(),
            ranks: Vec::new(),
            tones: Vec::new(),
        }
    }

    #[test]
    fn rank_ranges_span_every_row_whose_range_overlaps_and_tones_compare_with_the_leader() {
        let rows = [
            scored("a", Some(0.9), Some((0.8, 1.0))),
            scored("b", Some(0.85), Some((0.7, 0.95))),
            scored("c", Some(0.3), Some((0.2, 0.4))),
            scored("d", None, None),
        ];
        assert_eq!(
            rank_ranges(&rows, 0, true),
            [Some((1, 2)), Some((1, 2)), Some((3, 3)), None]
        );
        assert_eq!(
            tones(&rows, 0, true),
            ["inconclusive", "inconclusive", "worse", "inconclusive"]
        );
        // Lower is better: c leads, clear of both.
        assert_eq!(
            rank_ranges(&rows, 0, false),
            [Some((2, 3)), Some((2, 3)), Some((1, 1)), None]
        );
        assert_eq!(
            tones(&rows, 0, false),
            ["worse", "worse", "better", "inconclusive"]
        );
        // A value with no range counts as its own range.
        let point = [scored("a", Some(1.0), None), scored("b", Some(1.0), None)];
        assert_eq!(rank_ranges(&point, 0, true), [Some((1, 2)), Some((1, 2))]);
    }

    #[test]
    fn the_agreement_matrix_is_symmetric_and_orders_agreeing_steps_together() {
        let plan = plan(ladder(), "pairwise_order");
        let ranked = rank(&plan, &json!({}), &calls(), &BTreeMap::new());
        let study = ranked.study.unwrap();
        let matrix = study.agreement.unwrap();
        let n = matrix.labels.len();
        assert_eq!(n, 3);
        for i in 0..n {
            assert_eq!(matrix.cells[i][i], None);
            for j in 0..n {
                assert_eq!(matrix.cells[i][j], matrix.cells[j][i]);
            }
        }
        let at = |label: &str| matrix.labels.iter().position(|l| l == label).unwrap();
        let pair = matrix.cells[at("m (j_a)")][at("m (j_b)")].unwrap();
        // j_a and j_b agree on 3 of their 8 shared scores.
        assert_eq!((pair.within, pair.n), (0.375, 8));
        let shared = [
            (5.0, 5.0),
            (5.0, 4.0),
            (3.0, 1.0),
            (1.0, 2.0),
            (4.0, 5.0),
            (5.0, 5.0),
            (4.0, 3.0),
            (1.0, 1.0),
        ];
        let kappa = pair.kappa.unwrap();
        assert!((kappa - quadratic_kappa(&shared).unwrap()).abs() < 1e-12);
        // The two judges agree with each other more than with the all-3 panel, so they sit
        // together: the panel is at one end.
        assert_ne!(at("panel"), 1, "{:?}", matrix.labels);
        assert_eq!(study.spread.len(), 3);
        assert_eq!(study.spread[0].rungs[0].0, ["best", "same"]);
        assert_eq!(study.spread[0].rungs[0].1.len(), 4);
        let judge = study.costs.iter().find(|c| c.id == "judge").unwrap();
        // One 4-second call per item for the panel; four 1-second calls per item for j_a.
        assert_eq!(judge.seconds_per_item, Some(4.0));
        assert_eq!(judge.usd_per_item, None);
        let j_a = study.costs.iter().find(|c| c.id == "j_a").unwrap();
        assert_eq!(j_a.seconds_per_item, Some(4.0));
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
        let ranked = rank(&plan, &result, &[], &BTreeMap::new());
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
        assert_eq!(ranked.leaderboard["metric_default"], "mean_diff");
        let a = &row(&ranked, "a")["by_metric"]["mean_diff"];
        assert_eq!(a["value"], row(&ranked, "a")["value"]);
        // a's range lies wholly above b's, so neither could swap ranks.
        assert_eq!(a["rank_range"], json!([1, 1]));
        assert_eq!(
            row(&ranked, "b")["by_metric"]["mean_diff"]["rank_range"],
            json!([2, 2])
        );
    }
}
