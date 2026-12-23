//! An experiment's chart views, in the JSON format Ditto's viz components draw (`ditto_view` 2:
//! one of ten kinds, a title, a one-sentence summary, a `metric` or several `metrics` with a
//! `metric_default`, and the kind's data). Golem builds some from the result's leaderboard:
//! `intervals` for arms against the base; for ranked steps, a `ranking` the reader re-sorts by
//! any metric the comparison computed, the `ladder` against a known order with the leader
//! highlighted, a `dist` of every step's item scores colored by rung, an `experiment` of how
//! often each step disagrees with the rest over the `heatmap` matrix of every pair, and a
//! `scatter` of quality against cost or time per item. They follow the picks of Ditto's gallery
//! study (`gallery/study-fixtures.ts`), which draws them compact in a side panel and full when
//! maximized. Golem computes every statistic, including
//! rank ranges and tones per metric; Ditto only draws them. An agent attaches other views with
//! `experiment-view-add`, which checks the envelope and saves them in the experiment's folder as
//! `views.json`; the page gets them without `metrics` saved on a kind Ditto refuses them on
//! (`repaired`). Ditto checks each kind's data when it draws it, and the page's tests run the
//! views Golem builds through Ditto's validator (`page/src/hillclimb/golem-views.gen.json`).
//! The answer per question (`answers`) comes first; its sections, outcome bars, items, numbered
//! matrix with counts, and colored leader need Ditto 0.6.0. Version 2 needs Ditto 0.3.0; the options the built views use (`highlight`, a dist's `stack`,
//! a heatmap's `scale` and `numbers`, a scatter's `intervals` and `connect: "selected"`) need
//! 0.4.0, and 0.5.0 shows a row's `count` in place of its value and draws an experiment without a
//! verdict. Each title states the view's finding and each summary is one short line; how to read
//! a chart goes in its `note`, which only the maximized view shows. A share from few items carries
//! its count, and every sentence of a view comes from the same numbers, so steps that tie are
//! named together. A study whose steps are all judges calls
//! them judges.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::actions::{experiment, folder, open};
use super::compare::{AGREE_WITHIN, RESAMPLES, Ranked, StepCost, Study};
use super::plan::{Problem, problem};
use crate::db::getrandom;
use crate::failure::{Result, refused};

/// The view format Golem builds; agents may attach 1 or 2.
pub(super) const VERSION: u64 = 2;
pub const KINDS: [&str; 13] = [
    "experiment",
    "section",
    "outcomes",
    "items",
    "ranking",
    "intervals",
    "ladder",
    "heatmap",
    "series",
    "scatter",
    "table",
    "dist",
    "bump",
];
/// Kinds Ditto lets carry `metrics`; any other kind with them fails to draw.
const METRIC_KINDS: [&str; 4] = ["ranking", "intervals", "ladder", "experiment"];
/// Kinds Ditto draws only from `ditto_view` 2.
const VERSION_2_KINDS: [&str; 5] = ["dist", "bump", "outcomes", "items", "section"];
const FIELDS: [&str; 10] = [
    "ditto_view",
    "kind",
    "title",
    "summary",
    "metric",
    "metrics",
    "metric_default",
    "highlight",
    "data",
    "note",
];
/// The largest view an agent may attach, as JSON text.
const MAX_BYTES: usize = 1024 * 1024;
/// Ditto's limits on the views Golem builds: label and summary lengths, ladder members and rungs.
pub(super) const LABEL_CHARS: usize = 80;
pub(super) const SUMMARY_CHARS: usize = 600;
const LADDER_MEMBERS: usize = 40;
const LADDER_RUNGS: usize = 12;
/// The most steps a `dist` view facets; past that the small multiples are unreadable.
const DIST_MEMBERS: usize = 40;
/// Thinking levels a model ID may end with, lowest first, which a cost scatter joins in order.
pub(super) const LEVELS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const FILE: &str = "views.json";

pub(super) fn clip(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(chars - 1).collect();
    clipped.push('…');
    clipped
}

fn tone(row: &Value) -> &str {
    row["verdict"].as_str().unwrap_or("neutral")
}

pub(super) fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// A leaderboard tone in Ditto's words: better is good, worse is bad, the rest neutral.
fn ditto_tone(tone: &Value) -> &'static str {
    match tone.as_str() {
        Some("better") => "good",
        Some("worse") => "bad",
        _ => "neutral",
    }
}

/// A leaderboard metric as a view's metric, with how its interval was made. It has no `min` or
/// `max`, so Ditto fits the axis to the values: steps that all order 0.75 to 0.95 of pairs right
/// spread across the axis instead of crowding its last quarter.
fn view_metric(metric: &Value, items: u64) -> Value {
    json!({"id": metric["id"], "label": metric["label"], "unit": metric["unit"],
           "better": metric["better"],
           "interval": {"level": 0.95, "method": format!("resampling the {items} items")}})
}

/// "judge" or "judges"
pub(super) fn nouns(noun: &str, n: usize) -> String {
    if n == 1 {
        noun.to_string()
    } else {
        format!("{noun}s")
    }
}

/// "a", "a and b", "a, b, and c"
pub(super) fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// The views Golem builds from a ranking, each `{id, source: "golem", view}`.
pub fn built(ranked: &Ranked) -> Vec<Value> {
    let board = &ranked.leaderboard;
    let metric = &board["metric"];
    let rows: Vec<&Value> = board["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["value"].is_number())
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    let note = format!(
        "95% ranges come from resampling items ({} resamples); a rank range spans the ranks a \
         row could hold among rows whose ranges overlap its own.",
        thousands(RESAMPLES)
    );
    let mut views = Vec::new();
    if board["subject"] == "arms" {
        let view_rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut out = json!({
                    "id": row["id"], "label": clip(text(&row["label"]), LABEL_CHARS),
                    "value": row["value"], "n": row["n"], "tone": tone(row), "words": row["words"],
                });
                if let Some([lo, hi]) = row["interval"].as_array().map(Vec::as_slice) {
                    out["lo"] = lo.clone();
                    out["hi"] = hi.clone();
                }
                out
            })
            .collect();
        let reference = text(&board["reference"]["label"]).trim_start_matches("base arm ");
        let beat: Vec<&str> = rows
            .iter()
            .filter(|row| tone(row) == "good")
            .map(|row| text(&row["label"]))
            .collect();
        let summary = if beat.is_empty() {
            format!("No arm beats {reference} beyond noise.")
        } else {
            format!(
                "{} of {} arms beat {reference}: {}.",
                beat.len(),
                rows.len(),
                beat.join(", ")
            )
        };
        views.push(entry(
            "golem-intervals",
            json!({
                "ditto_view": VERSION, "kind": "intervals",
                "title": clip(&format!("Each arm against {reference}"), 120),
                "summary": clip(&summary, SUMMARY_CHARS),
                "metric": {"label": metric["label"], "unit": metric["unit"],
                           "better": metric["better"]},
                "note": note,
                "data": {"reference": {"value": 0, "label": clip(&format!("same as {reference}"), LABEL_CHARS)},
                         "rows": view_rows},
            }),
        ));
        return views;
    }
    let noun = ranked.study.as_ref().map_or("step", |study| study.noun);
    views.push(entry("golem-ranking", ranking(board, &rows, &note, noun)));
    let best = rows[0];
    let label = text(&metric["label"]);
    let ladder = &ranked.ladder;
    let members = ladder["rows"].as_array().map_or(0, Vec::len);
    let rungs = ladder["order"].as_array().map_or(0, Vec::len);
    if rungs > 0 && members <= LADDER_MEMBERS && rungs <= LADDER_RUNGS {
        let field = text(&ladder["field"]);
        let rows = ladder["rows"].as_array().map_or(&[][..], Vec::as_slice);
        let members: Vec<Value> = rows
            .iter()
            .map(|row| {
                json!({"id": row["id"], "values": row["values"],
                       "label": clip(text(&row["label"]), LABEL_CHARS)})
            })
            .collect();
        let kept: Vec<&str> = rows
            .iter()
            .filter(|row| keeps_order(&ladder["order"], &row["values"]))
            .map(|row| text(&row["label"]))
            .collect();
        let title = match kept.as_slice() {
            [] => format!("No {noun} keeps the known order"),
            [one] if rows.len() > 1 => format!("Only {one} keeps the known order"),
            _ if kept.len() == rows.len() => format!("Every {noun} keeps the known order"),
            _ => format!(
                "{} of {} {} keep the known order",
                kept.len(),
                rows.len(),
                nouns(noun, 2)
            ),
        };
        // The leader draws in color with its name at its line's end and the rest in gray, so a
        // ladder of 20 steps reads as one line; picking another step colors that one instead.
        let others = members.len().saturating_sub(1);
        let summary = match others {
            0 => format!("Mean {field} per rung."),
            _ => format!(
                "Mean {field} per rung; {} in color, the other {others} in gray.",
                text(&best["label"])
            ),
        };
        views.push(entry(
            "golem-ladder",
            json!({
                "ditto_view": VERSION, "kind": "ladder",
                "title": clip(&title, 120),
                "summary": clip(&summary, SUMMARY_CHARS),
                "note": format!(
                    "A {noun} keeps the known order when its mean falls from each rung to the \
                     next. {} draws in color: it is first by {label}.",
                    text(&best["label"])
                ),
                "metric": {"label": field, "better": "higher"},
                "highlight": [best["id"]],
                "data": {"order": ladder["order"], "members": members},
            }),
        ));
    }
    if let Some(study) = &ranked.study {
        let items = rows
            .iter()
            .filter_map(|row| row["n"].as_u64())
            .max()
            .unwrap_or(0);
        views.extend(dist(study, items));
        views.extend(agreement(study, items));
        views.extend(cost_scatter(study, metric));
    }
    views
}

/// Whether a ladder member's mean falls from each rung of the known order to the next; a tied
/// rung's arms count as one rung at their mean, and a rung without a value breaks the order.
fn keeps_order(order: &Value, values: &Value) -> bool {
    let means: Vec<Option<f64>> = order
        .as_array()
        .into_iter()
        .flatten()
        .map(|arms| {
            let scores: Vec<f64> = arms
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|arm| values[text(arm)].as_f64())
                .collect();
            (!scores.is_empty()).then(|| scores.iter().sum::<f64>() / scores.len() as f64)
        })
        .collect();
    means.len() > 1
        && means
            .windows(2)
            .all(|pair| matches!(pair, [Some(high), Some(low)] if high > low))
}

/// "4,000"
pub(super) fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A leaderboard value as a count, such as "6 of 6 pairs", when the metric is a share of things
/// counted: rung pairs in order, items in exact order, scores in agreement. From a few items a
/// count says more than 0.67. Only when the count gives the value's share: the value is the mean
/// of each item's share, which differs from the pooled count when items have different numbers
/// of pairs.
pub(super) fn count_of(metric: &str, row: &Value, measured: &Value) -> Option<String> {
    let value = measured["value"].as_f64()?;
    let detail = &row["detail"];
    let (hits, total, what) = match metric {
        "pairwise_order" => {
            let right = detail["right"].as_u64()?;
            let all = right + detail["ties"].as_u64()? + detail["wrong"].as_u64()?;
            (right, all, "pairs")
        }
        "agreement" => (
            detail["agree"].as_u64()?,
            detail["scores"].as_u64()?,
            "scores",
        ),
        "exact_order" => {
            let items = measured["n"].as_u64()?;
            ((value * items as f64).round() as u64, items, "items")
        }
        _ => return None,
    };
    (total > 0 && (hits as f64 / total as f64 - value).abs() < 0.005)
        .then(|| format!("{hits} of {total} {what}"))
}

/// The ranking's title: the default metric's leader and what it does best, or that no step
/// clearly leads when the leader's range overlaps another's.
fn ranking_title(board: &Value, best: &Value, noun: &str, within: usize) -> String {
    let metric = &board["metric"];
    let (id, label) = (text(&metric["id"]), text(&metric["label"]));
    let leader = text(&best["label"]);
    let reference = text(&board["reference"]["label"]);
    if best["by_metric"][id]["tone"] != "better" && within > 1 {
        return format!(
            "No {noun} clearly leads on {label}: {within} are within noise of {leader}"
        );
    }
    match id {
        "pairwise_order" => format!("{leader} orders the most rung pairs right"),
        "exact_order" => format!("{leader} orders the most items exactly right"),
        "separation" => format!("{leader} separates the rungs most"),
        "rank_correlation" | "correlation" | "agreement" => {
            format!("{leader} follows {reference} most closely")
        }
        "mean_abs_error" => format!("{leader} scores closest to {reference}"),
        _ => format!("{leader} leads on {label}"),
    }
}

/// One metric's summary in one short line: who ranks first and how many others are within noise
/// of first, over how many items. The rows show each one's count or value.
fn metric_summary(metric: &Value, rows: &[&Value], noun: &str) -> Option<String> {
    let id = text(&metric["id"]);
    let mut valued: Vec<(&Value, &Value, f64)> = rows
        .iter()
        .filter_map(|row| {
            let measured = &row["by_metric"][id];
            Some((*row, measured, measured["value"].as_f64()?))
        })
        .collect();
    if valued.is_empty() {
        return None;
    }
    let higher = metric["better"] != "lower";
    valued.sort_by(|a, b| {
        if higher {
            b.2.total_cmp(&a.2)
        } else {
            a.2.total_cmp(&b.2)
        }
    });
    let within = valued
        .iter()
        .filter(|(_, measured, _)| measured["tone"] != "worse")
        .count();
    let items = valued
        .iter()
        .filter_map(|(_, measured, _)| measured["n"].as_u64())
        .max()
        .unwrap_or(0);
    let others = match within.saturating_sub(1) {
        0 => format!("no other {noun} is"),
        1 => format!("1 other {noun} is"),
        k => format!("{k} other {noun}s are"),
    };
    Some(format!(
        "{} is first; {others} within noise, over {items} {}.",
        text(&valued[0].0["label"]),
        if items == 1 { "item" } else { "items" },
    ))
}

/// The ranked steps with every metric the comparison computed; the reader picks one, the
/// default first. Each metric carries its own summary, so the summary follows the pick.
fn ranking(board: &Value, rows: &[&Value], note: &str, noun: &str) -> Value {
    let items = rows
        .iter()
        .filter_map(|row| row["n"].as_u64())
        .max()
        .unwrap_or(0);
    let metrics: Vec<Value> = board["metrics"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let mut out = view_metric(m, items);
            if let Some(summary) = metric_summary(m, rows, noun) {
                out["summary"] = json!(clip(&summary, SUMMARY_CHARS));
            }
            out
        })
        .collect();
    let view_rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let by_metric: Map<String, Value> = row["by_metric"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(id, measured)| {
                    if measured["value"].is_null() {
                        return (id.clone(), Value::Null);
                    }
                    let tone = ditto_tone(&measured["tone"]);
                    // Short words fit beside the value in a side panel; the note says what they mean.
                    let mut out = json!({
                        "value": measured["value"], "n": measured["n"], "tone": tone,
                        "rank_range": measured["rank_range"],
                        "words": match measured["tone"].as_str() {
                            Some("better") => "ahead",
                            Some("worse") => "behind",
                            _ => "within noise",
                        },
                    });
                    if let Some([lo, hi]) = measured["interval"].as_array().map(Vec::as_slice) {
                        out["lo"] = lo.clone();
                        out["hi"] = hi.clone();
                    }
                    if let Some(count) = count_of(id, row, measured) {
                        out["count"] = json!(count);
                    }
                    (id.clone(), out)
                })
                .collect();
            json!({"id": row["id"], "label": clip(text(&row["label"]), LABEL_CHARS),
                   "by_metric": by_metric})
        })
        .collect();
    let default = metrics
        .iter()
        .find(|m| m["id"] == board["metric_default"])
        .or(metrics.first());
    let summary = default
        .and_then(|m| m["summary"].as_str())
        .unwrap_or_default();
    let within = rows.iter().filter(|row| tone(row) == "good").count();
    json!({
        "ditto_view": VERSION, "kind": "ranking",
        "title": clip(&ranking_title(board, rows[0], noun, within), 120),
        "summary": summary, "metrics": metrics,
        "metric_default": board["metric_default"],
        "note": format!("{note} Ahead: first beyond noise; behind: behind the leader beyond noise."),
        "data": {"rows": view_rows},
    })
}

/// Every item's score from each step, one row per step in leaderboard order, each dot colored by
/// its rung and equal scores side by side (`stack: "across"`), so a step that separates rungs
/// shows its colors apart and each row stays one dot tall; only against a known order and for at
/// most `DIST_MEMBERS` steps.
fn dist(study: &Study, items: u64) -> Option<Value> {
    if study.spread.is_empty() || study.spread.len() > DIST_MEMBERS {
        return None;
    }
    let field = &study.field;
    let rows: Vec<Value> = study
        .spread
        .iter()
        .map(|step| {
            // A tied rung's arms share one name and one color, as the known order ties them.
            let (values, groups): (Vec<f64>, Vec<String>) = step
                .rungs
                .iter()
                .flat_map(|(arms, scores)| {
                    let rung = clip(&arms.join(" or "), LABEL_CHARS);
                    scores.iter().map(move |score| (*score, rung.clone()))
                })
                .unzip();
            json!({"id": step.id, "label": clip(&step.label, LABEL_CHARS), "values": values,
                   "groups": groups})
        })
        .collect();
    // A step separates the rungs when every score on a rung is above every score on the next.
    let separated: Vec<&str> = study
        .spread
        .iter()
        .filter(|step| {
            let rungs: Vec<&Vec<f64>> = step.rungs.iter().map(|(_, scores)| scores).collect();
            rungs.len() > 1
                && rungs.windows(2).all(|pair| {
                    let upper_min = pair[0].iter().copied().fold(f64::INFINITY, f64::min);
                    let lower_max = pair[1].iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    !pair[0].is_empty() && !pair[1].is_empty() && upper_min > lower_max
                })
        })
        .map(|step| step.label.as_str())
        .collect();
    let noun = study.noun;
    let title = match separated.as_slice() {
        [] => format!("No {noun}'s scores separate every rung"),
        [one] if study.spread.len() > 1 => format!("Only {one}'s scores separate every rung"),
        _ if separated.len() == study.spread.len() => {
            format!("Every {noun}'s scores separate every rung")
        }
        _ => format!(
            "{} of {} {}' scores separate every rung",
            separated.len(),
            study.spread.len(),
            nouns(noun, 2)
        ),
    };
    Some(entry(
        "golem-dist",
        json!({
            "ditto_view": VERSION, "kind": "dist",
            "title": clip(&title, 120),
            "summary": clip(&format!(
                "{items} {}, one dot per item on each rung.",
                if items == 1 { "item" } else { "items" }
            ), SUMMARY_CHARS),
            "note": format!(
                "Each dot is one item's {field} on one rung. A {noun} separates the rungs when \
                 every score on a rung is above every score on the next. {} is first, as the \
                 leader.",
                study.spread[0].label
            ),
            "metric": {"label": field, "better": "higher"},
            "data": {"mode": "points", "stack": "across", "group_label": "rung", "rows": rows},
        }),
    ))
}

/// How well the steps agree, as an `experiment` titled with how many shared scores agree: its
/// leaderboard ranks each step by how often it disagrees with the others (more than
/// `AGREE_WITHIN` apart on the same item and arm), pooled over every other step's shared scores
/// and shown as a count such as "12 of 18", and its one view is the matrix of every pair, with the
/// weighted kappa as each cell's extra value and steps ordered so agreeing ones sit together.
/// Compact draws the verdict, which names the step to check when one stands out, and the
/// leaderboard; full adds the matrix. The matrix colors around
/// its median (`scale: "data"`), since agreement between judges sits in a narrow band such as
/// 0.92 to 1.0, and writes numbers only for the picked step so 20 columns fit a panel. Every
/// sentence comes from the same counts, so steps that tie are named together, never one of them
/// alone. None when no two steps scored the same item and arm.
fn agreement(study: &Study, items: u64) -> Option<Value> {
    let matrix = study.agreement.as_ref()?;
    let (field, noun) = (&study.field, study.noun);
    let labels: Vec<String> = matrix
        .labels
        .iter()
        .map(|label| clip(label, LABEL_CHARS))
        .collect();
    let cells: Vec<Vec<Value>> = matrix
        .cells
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    Some(pair) => json!({"value": pair.within, "n": pair.n,
                                         "extra": {"weighted kappa": pair.kappa}}),
                    None => Value::Null,
                })
                .collect()
        })
        .collect();
    // A pair's scores within AGREE_WITHIN of each other, as a count of its shared scores.
    let agreed = |i: usize, j: usize| {
        matrix.cells[i][j]
            .as_ref()
            .map(|pair| ((pair.within * pair.n as f64).round() as usize, pair.n))
    };
    // Every pair once, least alike first.
    #[derive(Clone, Copy)]
    struct Pair {
        agree: usize,
        shared: usize,
        i: usize,
        j: usize,
    }
    let mut pairs: Vec<Pair> = Vec::new();
    for i in 0..labels.len() {
        for j in i + 1..labels.len() {
            if let Some((agree, shared)) = agreed(i, j) {
                pairs.push(Pair {
                    agree,
                    shared,
                    i,
                    j,
                });
            }
        }
    }
    // Pairs compare as exact fractions, so equal counts tie.
    let alike = |a: &Pair, b: &Pair| (a.agree * b.shared).cmp(&(b.agree * a.shared));
    pairs.sort_by(alike);
    let (&least, &most) = (pairs.first()?, pairs.last()?);
    let tied_pairs = |end: &Pair| pairs.iter().filter(|p| alike(p, end).is_eq()).count();
    // "opus-low and opus-medium, on 6 of 6 scores", or for tied pairs "the other 5 pairs, on 2
    // of 6 each" (or "3 pairs, ..."), so a tie never names one pair alone.
    let pair_words = |end: Pair, others: bool| match tied_pairs(&end) {
        1 => format!(
            "{} and {}, on {} of {} scores",
            labels[end.i], labels[end.j], end.agree, end.shared
        ),
        k => format!(
            "{}{k} pairs, on {} of {} each",
            if others { "the other " } else { "" },
            end.agree,
            end.shared
        ),
    };
    let ties_all = tied_pairs(&most) == pairs.len();
    let least_words = pair_words(
        least,
        tied_pairs(&most) + tied_pairs(&least) == pairs.len() && tied_pairs(&least) > 1,
    );
    let pairs_summary = if ties_all {
        format!(
            "Every pair gives {field} within {AGREE_WITHIN} on {} of {} scores.",
            most.agree, most.shared
        )
    } else {
        format!(
            "Most alike: {}; least alike: {least_words}.",
            pair_words(most, false)
        )
    };
    let matrix_title = match tied_pairs(&most) {
        _ if ties_all => format!("Every pair of {} agrees equally often", nouns(noun, 2)),
        1 => format!("{} and {} agree most often", labels[most.i], labels[most.j]),
        k => format!(
            "{k} pairs of {} tie for agreeing most often",
            nouns(noun, 2)
        ),
    };
    // The compact panel lists the matrix by its title; the larger view draws it with this summary.
    let view_matrix = json!({
        "kind": "heatmap",
        "title": clip(&matrix_title, 120),
        "summary": clip(&pairs_summary, SUMMARY_CHARS),
        "metric": {"label": format!("scores within {AGREE_WITHIN}"), "unit": "share",
                   "better": "higher"},
        "note": format!(
            "Each cell is the share of the two {}' shared {field} scores within {AGREE_WITHIN} of \
             each other, and also gives the quadratic weighted kappa. Raw agreement and kappa \
             differ when most scores are the same value; read both.",
            nouns(noun, 2)
        ),
        "data": {"mode": "matrix", "symmetric": true, "rows": labels, "columns": labels,
                 "row_label": noun, "column_label": noun,
                 "cell_label": format!("the share of item and arm scores where the row's {noun} \
                                        and the column's {noun} gave {field} within \
                                        {AGREE_WITHIN} of each other"),
                 "scale": "data", "numbers": "select", "cells": cells},
    });
    // Each step's scores more than AGREE_WITHIN from another step's, pooled over every other
    // step, the range of its share against each one, and the step it disagrees with most.
    struct Apart {
        step: usize,
        apart: usize,
        shared: usize,
        lo: f64,
        hi: f64,
        worst: usize,
    }
    let mut apart: Vec<Apart> = (0..labels.len())
        .filter_map(|i| {
            let others: Vec<(usize, usize, usize)> = (0..labels.len())
                .filter_map(|j| agreed(i, j).map(|(agree, shared)| (j, shared - agree, shared)))
                .collect();
            let off = |(_, apart, shared): &(usize, usize, usize)| *apart as f64 / *shared as f64;
            let worst = others.iter().max_by(|a, b| off(a).total_cmp(&off(b)))?;
            Some(Apart {
                step: i,
                apart: others.iter().map(|o| o.1).sum(),
                shared: others.iter().map(|o| o.2).sum(),
                lo: others.iter().map(off).fold(f64::INFINITY, f64::min),
                hi: others.iter().map(off).fold(f64::NEG_INFINITY, f64::max),
                worst: worst.0,
            })
        })
        .collect();
    // Most disagreeing first, compared as exact fractions so equal counts tie.
    let order = |a: &Apart, b: &Apart| (b.apart * a.shared).cmp(&(a.apart * b.shared));
    apart.sort_by(|a, b| order(a, b).then(labels[a.step].cmp(&labels[b.step])));
    let tied = |end: &Apart| -> Vec<&str> {
        apart
            .iter()
            .filter(|other| order(other, end).is_eq())
            .map(|other| labels[other.step].as_str())
            .collect()
    };
    let (first, last) = (&apart[0], &apart[apart.len() - 1]);
    let (top, bottom) = (tied(first), tied(last));
    let counted = |row: &Apart| format!("{} of {}", row.apart, row.shared);
    let leaderboard_rows: Vec<Value> = apart
        .iter()
        .map(|row| {
            json!({"id": matrix.ids[row.step], "label": labels[row.step],
                   "value": row.apart as f64 / row.shared.max(1) as f64,
                   "count": counted(row), "lo": row.lo, "hi": row.hi,
                   "extra": {"Disagrees most with": labels[row.worst]}})
        })
        .collect();
    let each = if top.len() > 1 { " each" } else { "" };
    let (leaderboard_title, leaderboard_summary) = if bottom.len() == apart.len() {
        (
            format!("Every {noun} disagrees with the others equally often"),
            format!(
                "Each is more than {AGREE_WITHIN} from the others on {} scores.",
                counted(first)
            ),
        )
    } else {
        (
            format!(
                "{} {} with the other {} most",
                listed(&top),
                if top.len() == 1 {
                    "disagrees"
                } else {
                    "disagree"
                },
                nouns(noun, 2)
            ),
            format!(
                "{} scores{each} are more than {AGREE_WITHIN} from another {noun}'s.",
                counted(first)
            ),
        )
    };
    let leaderboard = json!({
        "kind": "ranking",
        "title": clip(&leaderboard_title, 120),
        "summary": clip(&leaderboard_summary, SUMMARY_CHARS),
        "metric": {"label": format!("share of scores more than {AGREE_WITHIN} apart"),
                   "unit": "share", "decimals": 2},
        "note": format!(
            "Each {noun} against each of the other {}, over the item and arm scores both gave. \
             The line runs from the {noun}'s most alike partner to its least alike one.",
            labels.len() - 1
        ),
        "data": {"show_extra": "row", "rows": leaderboard_rows},
    });
    // What to do, from the same counts as the leaderboard: check the one step that stands out.
    // When none does, the leaderboard's title already says who disagrees most, so there is no
    // verdict to contradict or repeat it.
    let verdict = (top.len() == 1 && apart.len() > 2).then(|| {
        let worst = agreed(first.step, first.worst).unwrap_or((0, 0));
        format!(
            "Check {} first: it is furthest from {} ({} of {} scores more than {AGREE_WITHIN} \
             apart).",
            top[0],
            labels[first.worst],
            worst.1 - worst.0,
            worst.1
        )
    });
    let (agree, shared) = pairs
        .iter()
        .fold((0, 0), |(a, n), pair| (a + pair.agree, n + pair.shared));
    let over = format!("over {items} {}", if items == 1 { "item" } else { "items" });
    let summary = if ties_all {
        format!("Every pair agrees equally often, {over}.")
    } else {
        format!("Least alike: {least_words}; {over}.")
    };
    let mut data = json!({
        "question": format!("Do the {} give the same {field} scores to the same items and arms?",
                            nouns(noun, 2)),
        "compared": format!("{} {}, each pair over the item and arm scores both gave, by the \
                             share of scores within {AGREE_WITHIN}", labels.len(),
                            nouns(noun, labels.len())),
        "leaderboard": leaderboard,
        "views": [view_matrix],
    });
    if let Some(verdict) = verdict {
        data["verdict"] = json!(clip(&verdict, SUMMARY_CHARS));
    }
    let mut plural = nouns(noun, 2);
    plural[..1].make_ascii_uppercase();
    Some(entry(
        "golem-agreement",
        json!({
            "ditto_view": VERSION, "kind": "experiment",
            "title": clip(&format!(
                "{plural} agree within {AGREE_WITHIN} on {agree} of {shared} shared scores"
            ), 120),
            "summary": clip(&summary, SUMMARY_CHARS),
            "data": data,
        }),
    ))
}

/// A model ID's family and thinking level, from a level suffix such as `-medium`.
pub(super) fn family(model: &str) -> Option<(&str, usize)> {
    let (family, level) = model.rsplit_once('-')?;
    Some((family, LEVELS.iter().position(|l| *l == level)?))
}

/// Each step's default-metric value against its cost per item (when every step's calls recorded
/// cost) or time per item, on a log x axis, with the Pareto frontier flagged and each model
/// family's thinking levels joined in order.
fn cost_scatter(study: &Study, metric: &Value) -> Option<Value> {
    let valued: Vec<&StepCost> = study
        .costs
        .iter()
        .filter(|cost| cost.value.is_some())
        .collect();
    let by_cost = valued.iter().all(|cost| cost.usd_per_item.is_some());
    let x_of = |cost: &StepCost| {
        if by_cost {
            cost.usd_per_item
        } else {
            cost.seconds_per_item
        }
        .filter(|x| *x > 0.0)
    };
    let mut points: Vec<(&StepCost, f64, f64)> = valued
        .iter()
        .filter_map(|cost| Some((*cost, x_of(cost)?, cost.value?)))
        .collect();
    if points.len() < 2 {
        return None;
    }
    let higher = metric["better"] != "lower";
    let beats = |a: (f64, f64), b: (f64, f64)| {
        let y_ok = if higher { a.1 >= b.1 } else { a.1 <= b.1 };
        a.0 <= b.0 && y_ok && (a.0 < b.0 || a.1 != b.1)
    };
    // A family joins in level order only when it has two or more points. One model under two
    // providers' steps, or a replicate step, joins the family at the same level.
    fn key(cost: &StepCost) -> Option<(&str, usize)> {
        family(&cost.model)
    }
    points.sort_by(|a, b| match (key(a.0), key(b.0)) {
        (Some(x), Some(y)) => x.cmp(&y).then(a.0.id.cmp(&b.0.id)),
        (x, y) => y.is_some().cmp(&x.is_some()).then(a.0.id.cmp(&b.0.id)),
    });
    let family_size = |name: &str| {
        points
            .iter()
            .filter(|(cost, _, _)| key(cost).is_some_and(|(f, _)| f == name))
            .count()
    };
    // Ditto draws the frontier itself (`"frontier": true`); Golem finds it only to name it, and
    // the steps off it.
    let (on, off): (Vec<_>, Vec<_>) = points
        .iter()
        .partition(|(_, x, y)| !points.iter().any(|(_, ox, oy)| beats((*ox, *oy), (*x, *y))));
    let labels = |side: Vec<&(&StepCost, f64, f64)>| -> Vec<String> {
        side.iter()
            .map(|(cost, _, _)| clip(&cost.label, LABEL_CHARS))
            .collect()
    };
    let (on, off) = (labels(on), labels(off));
    let view_points: Vec<Value> = points
        .iter()
        .map(|(cost, x, y)| {
            let mut point = json!({"id": cost.id, "x": x, "y": y,
                                   "label": clip(&cost.label, LABEL_CHARS)});
            if let Some((lo, hi)) = cost.interval {
                point["y_lo"] = json!(lo);
                point["y_hi"] = json!(hi);
            }
            if let Some((name, _)) = key(cost)
                && family_size(name) > 1
            {
                point["group"] = json!(name);
            }
            point
        })
        .collect();
    let connected = view_points.iter().any(|point| point["group"].is_string());
    let (x_axis, per, as_good) = if by_cost {
        (
            json!({"label": "cost per item", "unit": "USD", "scale": "log", "better": "lower"}),
            "cheaper",
            "cheap",
        )
    } else {
        (
            json!({"label": "time per item", "unit": "seconds", "scale": "log", "better": "lower"}),
            "faster",
            "fast",
        )
    };
    // Ranges and a family's line show only for the picked point, so 20 steps stay readable in a
    // side panel; names show on the frontier and on the picked point.
    let mut data = json!({
        "x": x_axis,
        "y": {"label": metric["label"], "unit": metric["unit"], "better": metric["better"]},
        "frontier": true, "labels": "frontier", "intervals": "selected", "points": view_points,
    });
    if connected {
        data["connect"] = json!("selected");
    }
    let noun = study.noun;
    let measure = if by_cost { "cost" } else { "time" };
    let names: Vec<&str> = on.iter().map(String::as_str).collect();
    let title = match names.as_slice() {
        [one] => format!(
            "{one} is both the {} and the best {noun}",
            if by_cost { "cheapest" } else { "fastest" }
        ),
        few if few.len() <= 3 => format!("{} are the best for their {measure}", listed(few)),
        _ => format!(
            "{} of {} {} are the best for their {measure}",
            names.len(),
            view_points.len(),
            nouns(noun, view_points.len())
        ),
    };
    // The title names who is on the frontier; the summary says who is off it and why.
    let summary = match off.as_slice() {
        [] => format!(
            "No {noun} is beaten on both {measure} and {}.",
            text(&metric["label"])
        ),
        few if few.len() <= 3 => format!(
            "Another {noun} is at least as {as_good} and as good as {}.",
            listed(&few.iter().map(String::as_str).collect::<Vec<_>>())
        ),
        many => format!(
            "Another {noun} is at least as {as_good} and as good as each of the other {}.",
            many.len()
        ),
    };
    Some(entry(
        "golem-cost",
        json!({
            "ditto_view": VERSION, "kind": "scatter",
            "title": clip(&title, 120),
            "summary": clip(&summary, SUMMARY_CHARS),
            "note": format!(
                "On the frontier, no other {noun} is both {per} and better on {}. The frontier \
                 uses point values; a {noun} within its range of the frontier is on it within \
                 noise.",
                text(&metric["label"])
            ),
            "data": data,
        }),
    ))
}

pub(super) fn entry(id: &str, view: Value) -> Value {
    json!({"id": id, "source": "golem", "view": view})
}

/// Every problem with a view an agent attaches, or the view.
pub fn check(text: &str) -> std::result::Result<Value, Vec<Problem>> {
    if text.len() > MAX_BYTES {
        return Err(vec![problem(
            "too_large",
            format!(
                "the view is {} bytes; a view holds at most {MAX_BYTES}. Summarize and retry.",
                text.len()
            ),
        )]);
    }
    let view: Value = serde_json::from_str(text).map_err(|error| {
        vec![problem(
            "not_json",
            format!("the view is not JSON: {error}"),
        )]
    })?;
    let Some(fields) = view.as_object() else {
        return Err(vec![problem(
            "not_object",
            "the view must be a JSON object",
        )]);
    };
    let mut problems = Vec::new();
    for key in fields.keys().filter(|key| !FIELDS.contains(&key.as_str())) {
        problems.push(problem(
            "unknown_field",
            format!(
                "the view has a field {key:?}; a view has only {}",
                FIELDS.join(", ")
            ),
        ));
    }
    let version = view["ditto_view"]
        .as_u64()
        .filter(|v| (1..=VERSION).contains(v));
    if version.is_none() {
        problems.push(problem(
            "unknown_version",
            "the view needs \"ditto_view\": 1 or 2",
        ));
    }
    let kind = view["kind"].as_str().unwrap_or_default();
    if !KINDS.contains(&kind) {
        problems.push(problem(
            "unknown_kind",
            format!(
                "the view's kind {:?} must be one of {}",
                view["kind"],
                KINDS.join(", ")
            ),
        ));
    }
    if version == Some(1)
        && (VERSION_2_KINDS.contains(&kind)
            || fields.contains_key("metrics")
            || fields.contains_key("metric_default"))
    {
        problems.push(problem(
            "needs_version_2",
            "dist, bump, metrics, and metric_default need \"ditto_view\": 2",
        ));
    }
    check_metrics(&view, &mut problems);
    let text_field = |name: &str| view[name].as_str().is_some_and(|t| !t.trim().is_empty());
    if !text_field("title") {
        problems.push(problem("missing_title", "the view needs a title"));
    }
    if !text_field("summary") {
        problems.push(problem(
            "missing_summary",
            "the view needs a summary: its finding in a sentence",
        ));
    }
    if !view["data"].is_object() {
        problems.push(problem(
            "missing_data",
            "the view needs its data as an object",
        ));
    }
    if !(view["metric"].is_null() || view["metric"].is_object()) {
        problems.push(problem(
            "invalid_metric",
            "the view's metric must be an object",
        ));
    }
    if !(view["note"].is_null() || view["note"].is_string()) {
        problems.push(problem("invalid_note", "the view's note must be text"));
    }
    let ids = view["highlight"].as_array();
    if !(view["highlight"].is_null() || ids.is_some_and(|ids| ids.iter().all(Value::is_string))) {
        problems.push(problem(
            "invalid_highlight",
            "the view's highlight must be a list of ids",
        ));
    }
    if problems.is_empty() {
        Ok(view)
    } else {
        Err(problems)
    }
}

/// A view's `metrics`: only on a kind that takes them, not beside `metric`, each an object with
/// its own `id`, and `metric_default` naming one.
fn check_metrics(view: &Value, problems: &mut Vec<Problem>) {
    let (metrics, default) = (&view["metrics"], &view["metric_default"]);
    if metrics.is_null() {
        if !default.is_null() {
            problems.push(problem(
                "invalid_metrics",
                "metric_default names one of the view's metrics, so it needs metrics",
            ));
        }
        return;
    }
    let kind = view["kind"].as_str().unwrap_or_default();
    if KINDS.contains(&kind) && !METRIC_KINDS.contains(&kind) {
        problems.push(problem(
            "invalid_metrics",
            format!(
                "a {kind} view can't have metrics; only {} can. Give it one metric, or one \
                 view per metric",
                METRIC_KINDS.join(", ")
            ),
        ));
    }
    if !view["metric"].is_null() {
        problems.push(problem(
            "invalid_metrics",
            "a view has metric or metrics, not both",
        ));
    }
    let ids: Vec<&str> = metrics
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|metric| metric["id"].as_str())
        .collect();
    let all_named = metrics
        .as_array()
        .is_some_and(|list| !list.is_empty() && ids.len() == list.len());
    let unique: std::collections::HashSet<&&str> = ids.iter().collect();
    if !all_named || unique.len() != ids.len() {
        problems.push(problem(
            "invalid_metrics",
            "the view's metrics must be a list of objects, each with its own text id",
        ));
    }
    if !(default.is_null() || default.as_str().is_some_and(|d| ids.contains(&d))) {
        problems.push(problem(
            "invalid_metrics",
            format!("metric_default {default} must be the id of one of the view's metrics"),
        ));
    }
}

/// The views agents attached to experiment `id`, oldest first.
pub fn attached(id: &str) -> Vec<Value> {
    std::fs::read_to_string(folder(id).join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
        .unwrap_or_default()
}

/// The views agents attached to experiment `id`, as the page gets them: each repaired by
/// `repaired`, the file left as saved.
pub fn served(id: &str) -> Vec<Value> {
    attached(id).into_iter().map(repaired).collect()
}

/// An attached view without the `metrics` and `metric_default` Ditto refuses on its kind. Before
/// `add` refused them, an agent could save a bump or heatmap with both, so the page couldn't draw
/// it. A kind outside `METRIC_KINDS` reads neither, so dropping them loses nothing unless its data
/// names them (`by_metric`); such a view, and any other problem, reaches Ditto as saved.
fn repaired(mut entry: Value) -> Value {
    let view = &entry["view"];
    let kind = view["kind"].as_str().unwrap_or_default();
    let safe =
        KINDS.contains(&kind) && !METRIC_KINDS.contains(&kind) && !names_by_metric(&view["data"]);
    if let (true, Some(fields)) = (safe, entry["view"].as_object_mut()) {
        fields.remove("metrics");
        fields.remove("metric_default");
    }
    entry
}

fn names_by_metric(value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            fields.contains_key("by_metric") || fields.values().any(names_by_metric)
        }
        Value::Array(items) => items.iter().any(names_by_metric),
        _ => false,
    }
}

/// Saves the views, replacing the file whole. Two actions writing at once may lose one's change;
/// views are agent notes, not results, so that is accepted until it happens in practice.
fn save(id: &str, views: &[Value]) -> Result<()> {
    let text = Value::from(views.to_vec()).to_string();
    Ok(eevee_os::fs::write_atomic(
        &folder(id).join(FILE),
        text.as_bytes(),
    )?)
}

fn listing(id: &str, views: Vec<Value>, extra: Map<String, Value>) -> Value {
    let mut out = json!({"format": 1, "experiment_id": id, "views": views});
    if let Some(fields) = out.as_object_mut() {
        fields.extend(extra);
    }
    out
}

/// `experiment-view-add`: checks the view and attaches it to the experiment's result.
pub fn add(path: &Path, id: &str, text: &str) -> Result<Value> {
    let store = open(path)?;
    experiment(&store, id)?;
    let view = check(text).map_err(|problems| {
        refused(format!(
            "The view has problems, so nothing was added: {}",
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    let mut bytes = [0u8; 4];
    getrandom(&mut bytes);
    let view_id = format!("view-{}", hex::encode(bytes));
    let mut views = attached(id);
    views.push(json!({"id": view_id, "source": "agent", "view": view}));
    save(id, &views)?;
    let _ = crate::notify_runs_changed();
    let mut extra = Map::new();
    extra.insert("view_id".into(), json!(view_id));
    Ok(listing(id, views, extra))
}

/// `experiment-view-remove`: removes a view an agent attached.
pub fn remove(path: &Path, id: &str, view_id: &str) -> Result<Value> {
    let store = open(path)?;
    experiment(&store, id)?;
    let mut views = attached(id);
    let before = views.len();
    views.retain(|view| view["id"] != view_id);
    if views.len() == before {
        return Err(refused(if view_id.starts_with("golem-") {
            format!("{view_id} is built from the result, so it can't be removed.")
        } else {
            format!("Experiment {id} has no attached view {view_id}.")
        }));
    }
    save(id, &views)?;
    let _ = crate::notify_runs_changed();
    Ok(listing(id, views, Map::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(text: &str) -> Vec<&'static str> {
        check(text)
            .err()
            .unwrap_or_default()
            .iter()
            .map(|p| p.code)
            .collect()
    }

    #[test]
    fn a_view_needs_a_known_kind_and_no_unknown_field() {
        let good = json!({"ditto_view": 1, "kind": "table", "title": "t", "summary": "s",
                          "data": {"columns": [], "rows": []}});
        assert_eq!(codes(&good.to_string()), Vec::<&str>::new());
        let mut highlighted = good.clone();
        highlighted["highlight"] = json!(["a"]);
        assert_eq!(codes(&highlighted.to_string()), Vec::<&str>::new());
        highlighted["highlight"] = json!("a");
        assert_eq!(codes(&highlighted.to_string()), ["invalid_highlight"]);
        let bad = json!({"ditto_view": 3, "kind": "pie", "title": " ", "data": [], "href": "x",
                         "metric": 3});
        assert_eq!(
            codes(&bad.to_string()),
            [
                "unknown_field",
                "unknown_version",
                "unknown_kind",
                "missing_title",
                "missing_summary",
                "missing_data",
                "invalid_metric"
            ]
        );
        assert_eq!(codes("[1]"), ["not_object"]);
        assert_eq!(codes("{"), ["not_json"]);
        let huge = format!("\"{}\"", "x".repeat(MAX_BYTES));
        assert_eq!(codes(&huge), ["too_large"]);
    }

    #[test]
    fn version_2_brings_dist_bump_and_metrics() {
        let view = |version: u64, extra: Value| {
            let mut view = json!({"ditto_view": version, "kind": "ranking", "title": "t",
                                  "summary": "s", "data": {"rows": []}});
            for (key, value) in extra.as_object().unwrap() {
                view[key] = value.clone();
            }
            view.to_string()
        };
        let metrics = json!({"metrics": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}],
                             "metric_default": "b"});
        assert_eq!(codes(&view(2, metrics.clone())), Vec::<&str>::new());
        assert_eq!(codes(&view(1, metrics)), ["needs_version_2"]);
        assert_eq!(codes(&view(2, json!({"kind": "dist"}))), Vec::<&str>::new());
        assert_eq!(codes(&view(2, json!({"kind": "bump"}))), Vec::<&str>::new());
        assert_eq!(
            codes(&view(1, json!({"kind": "bump"}))),
            ["needs_version_2"]
        );
        assert_eq!(
            codes(&view(
                2,
                json!({"metric": {"label": "x"}, "metrics": [{"id": "a"}, {"id": "a"}],
                       "metric_default": "z"})
            )),
            ["invalid_metrics", "invalid_metrics", "invalid_metrics"]
        );
        assert_eq!(
            codes(&view(2, json!({"metric_default": "a"}))),
            ["invalid_metrics"]
        );
        assert_eq!(
            codes(&view(
                2,
                json!({"kind": "heatmap", "metrics": [{"id": "a"}], "metric_default": "a"})
            )),
            ["invalid_metrics"]
        );
    }

    /// A judge study of four ladder rungs: two custom judges and a panel that scores 3 always.
    fn study() -> Ranked {
        use super::super::plan::Plan;
        use super::super::store::CallResult;
        let judge = |name: &str, model: &str| {
            json!({"name": name, "type": "custom", "provider": "devin", "model": model,
                   "prompt": "Score {{draft.reply}}",
                   "schema": {"type": "object", "properties": {"closeness": {}}}})
        };
        let plan = Plan::parse(&json!({
            "question": "q", "dataset": "/data", "split": "tune", "pilot_items": 1,
            "arms": [{"id": "worst"}, {"id": "best"}, {"id": "mid"}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "panel",
                 "judges": 1, "metrics": ["closeness"]},
                judge("j_low", "opus-low"), judge("j_high", "opus-high"),
                judge("j_slow", "opus-medium"),
            ],
            "primary_metric": "closeness",
            "compare": {"subject": "steps", "metric": "pairwise_order",
                        "against": {"kind": "known_order", "order": [["best"], ["mid"], ["worst"]]},
                        "score_field": "closeness"},
        }))
        .unwrap();
        let mut calls = Vec::new();
        let scores = [
            ("j_low", 2000, [5.0, 2.0, 3.0]),
            ("j_high", 8000, [5.0, 3.0, 1.0]),
            ("j_slow", 9000, [5.0, 2.0, 3.0]),
        ];
        for item in ["i1", "i2"] {
            for (step, ms, by_arm) in scores {
                for (arm, score) in ["best", "mid", "worst"].iter().zip(by_arm) {
                    calls.push(CallResult {
                        step: step.into(),
                        item: item.into(),
                        arm: Some((*arm).into()),
                        result: json!({"answer": {"closeness": score}}),
                        duration_ms: Some(ms),
                    });
                }
            }
            calls.push(CallResult {
                step: "judge".into(),
                item: item.into(),
                arm: None,
                result: json!({"scores": {"best": {"closeness": 3.0}, "mid": {"closeness": 3.0},
                                          "worst": {"closeness": 3.0}}}),
                duration_ms: Some(1000),
            });
        }
        super::super::compare::rank(Some(&plan), &json!({}), &calls, &Default::default())
    }

    fn view<'a>(views: &'a [Value], id: &str) -> &'a Value {
        &views.iter().find(|entry| entry["id"] == id).unwrap()["view"]
    }

    #[test]
    fn a_step_study_builds_the_gallery_studys_ranking_ladder_dist_agreement_and_scatter() {
        let views = built(&study());
        let ids: Vec<&Value> = views.iter().map(|entry| &entry["id"]).collect();
        assert_eq!(
            ids,
            [
                "golem-ranking",
                "golem-ladder",
                "golem-dist",
                "golem-agreement",
                "golem-cost"
            ]
        );
        for entry in &views {
            assert_eq!(entry["view"]["ditto_view"], json!(2));
            let text = entry["view"].to_string();
            assert!(check(&text).is_ok(), "{:?}", check(&text).err());
        }
        let ranking = view(&views, "golem-ranking");
        assert_eq!(ranking["metric_default"], "pairwise_order");
        assert_eq!(ranking["metrics"].as_array().unwrap().len(), 4);
        // No metric pins its axis ends, so Ditto fits each axis to the values.
        for metric in ranking["metrics"].as_array().unwrap() {
            assert!(metric.get("min").is_none() && metric.get("max").is_none());
        }
        assert!(ranking["metric"].is_null());
        let top = &ranking["data"]["rows"][0];
        assert_eq!(top["id"], "j_high");
        assert_eq!(top["by_metric"]["pairwise_order"]["value"], json!(1.0));
        // The title states the finding; from 2 items, values show as counts, and the summary
        // names the items and calls the steps judges.
        assert_eq!(
            ranking["title"],
            "opus-high orders the most rung pairs right"
        );
        assert_eq!(top["by_metric"]["pairwise_order"]["count"], "6 of 6 pairs");
        assert_eq!(top["by_metric"]["exact_order"]["count"], "2 of 2 items");
        assert!(top["by_metric"]["separation"].get("count").is_none());
        assert_eq!(
            ranking["summary"],
            "opus-high is first; no other judge is within noise, over 2 items."
        );
        // Each metric has its own one-line summary, so the summary follows the reader's pick.
        let summaries: Vec<&str> = ranking["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| text(&m["summary"]))
            .collect();
        assert_eq!(summaries.len(), 4);
        assert!(
            summaries
                .iter()
                .all(|s| s.ends_with("within noise, over 2 items.") && s.len() <= 70),
            "{summaries:?}"
        );
        assert!(top["by_metric"]["separation"]["rank_range"].is_array());
        assert!(top["by_metric"]["separation"]["tone"].is_string());

        let ladder = view(&views, "golem-ladder");
        assert_eq!(ladder["highlight"], json!(["j_high"]));
        // opus-high's means fall 5, 3, 1; opus-low and opus-medium score worst above mid, and
        // the panel ties every rung.
        assert_eq!(ladder["title"], "Only opus-high keeps the known order");
        assert_eq!(
            ladder["summary"],
            "Mean closeness per rung; opus-high in color, the other 3 in gray."
        );

        // One row per step, leader first, every rung's scores in it, best rung first.
        let dist = view(&views, "golem-dist");
        assert_eq!(dist["data"]["mode"], "points");
        assert_eq!(dist["data"]["stack"], "across");
        assert_eq!(dist["data"]["group_label"], "rung");
        let rows = dist["data"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["id"], "j_high");
        assert_eq!(rows[0]["label"], "opus-high");
        assert_eq!(rows[0]["values"], json!([5.0, 5.0, 3.0, 3.0, 1.0, 1.0]));
        assert_eq!(
            rows[0]["groups"],
            json!(["best", "best", "mid", "mid", "worst", "worst"])
        );
        assert_eq!(dist["title"], "Only opus-high's scores separate every rung");
        // How to read the dots is in the note, which only the larger view shows.
        assert_eq!(dist["summary"], "2 items, one dot per item on each rung.");
        assert!(text(&dist["note"]).starts_with("Each dot is one item's closeness on one rung."));

        // Each step against the rest, the matrix of every pair under it.
        let agreement = view(&views, "golem-agreement");
        assert_eq!(agreement["kind"], "experiment");
        let board = &agreement["data"]["leaderboard"];
        assert_eq!(board["kind"], "ranking");
        assert!(board.get("ditto_view").is_none());
        let apart: Vec<(&str, f64)> = board["data"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (text(&row["id"]), row["value"].as_f64().unwrap()))
            .collect();
        assert!(
            apart.windows(2).all(|pair| pair[0].1 >= pair[1].1),
            "most disagreeing first: {apart:?}"
        );
        // opus-high (5, 3, 1) and the panel (3 always) are each more than 0.5 from every other
        // step on two of three arms, 4 of 6 shared scores per pair and 12 of 18 over the three;
        // opus-low and opus-medium score alike, so they disagree least, 8 of 18. The top two tie,
        // so the title names both and there is no verdict to contradict it.
        let ids: Vec<&str> = apart.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["j_high", "judge", "j_low", "j_slow"]);
        assert_eq!(apart[0].1, apart[1].1);
        let counts: Vec<&Value> = board["data"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| &row["count"])
            .collect();
        assert_eq!(counts, ["12 of 18", "12 of 18", "8 of 18", "8 of 18"]);
        assert_eq!(
            board["title"],
            "opus-high and panel disagree with the other judges most"
        );
        assert_eq!(
            board["summary"],
            "12 of 18 scores each are more than 0.5 from another judge's."
        );
        assert!(agreement["data"].get("verdict").is_none());
        // 6 pairs: opus-low and opus-medium agree on all 6 shared scores, the other five on 2.
        assert_eq!(
            agreement["title"],
            "Judges agree within 0.5 on 16 of 36 shared scores"
        );
        assert_eq!(
            agreement["summary"],
            "Least alike: the other 5 pairs, on 2 of 6 each; over 2 items."
        );
        let matrix = &agreement["data"]["views"][0];
        assert_eq!(matrix["title"], "opus-low and opus-medium agree most often");
        assert_eq!(
            matrix["summary"],
            "Most alike: opus-low and opus-medium, on 6 of 6 scores; least alike: the other 5 \
             pairs, on 2 of 6 each."
        );
        assert_eq!(matrix["kind"], "heatmap");
        assert_eq!(matrix["data"]["scale"], "data");
        assert_eq!(matrix["data"]["numbers"], "select");
        assert_eq!(matrix["data"]["mode"], "matrix");
        assert_eq!(matrix["data"]["symmetric"], true);
        assert_eq!(matrix["data"]["rows"], matrix["data"]["columns"]);
        let cells = matrix["data"]["cells"].as_array().unwrap();
        for (i, row) in cells.iter().enumerate() {
            assert_eq!(row[i], Value::Null);
            for (j, cell) in row.as_array().unwrap().iter().enumerate() {
                assert_eq!(cell, &cells[j][i]);
            }
        }

        let scatter = view(&views, "golem-cost");
        assert_eq!(scatter["data"]["x"]["scale"], "log");
        assert_eq!(scatter["data"]["x"]["unit"], "seconds");
        assert_eq!(scatter["data"]["connect"], "selected");
        assert_eq!(scatter["data"]["intervals"], "selected");
        let points = scatter["data"]["points"].as_array().unwrap();
        let point = |id: &str| points.iter().find(|p| p["id"] == id).unwrap();
        // The panel is fastest, so it is on the frontier however badly it orders; j_low is
        // slower but better, j_high slower still and best. j_slow orders like j_low but is
        // slower than j_high, which beats it.
        assert_eq!(scatter["data"]["frontier"], true);
        assert_eq!(
            scatter["summary"],
            "Another judge is at least as fast and as good as opus-medium."
        );
        assert_eq!(
            scatter["title"],
            "opus-low, opus-high, and panel are the best for their time"
        );
        assert_eq!(point("j_low")["group"], "opus");
        assert!(point("judge")["group"].is_null());
        let order: Vec<&Value> = points.iter().map(|p| &p["id"]).collect();
        assert_eq!(
            order,
            ["j_low", "j_slow", "j_high", "judge"],
            "levels low to high"
        );
    }

    /// Three judges over 6 shared scores: a and b agree on all 6, c agrees with a on 3 and with
    /// b on 1, so c stands out and the verdict names it.
    #[test]
    fn one_judge_that_stands_out_is_the_one_to_check() {
        use super::super::compare::{Agreement, PairAgreement};
        let pair = |agree: f64| {
            Some(PairAgreement {
                within: agree / 6.0,
                kappa: None,
                n: 6,
            })
        };
        let study = Study {
            order: None,
            scores: Vec::new(),
            noun: "judge",
            field: "closeness".into(),
            agreement: Some(Agreement {
                ids: vec!["a".into(), "b".into(), "c".into()],
                labels: vec!["a".into(), "b".into(), "c".into()],
                cells: vec![
                    vec![None, pair(6.0), pair(3.0)],
                    vec![pair(6.0), None, pair(1.0)],
                    vec![pair(3.0), pair(1.0), None],
                ],
            }),
            spread: Vec::new(),
            costs: Vec::new(),
        };
        let view = agreement(&study, 2).unwrap()["view"].clone();
        let board = &view["data"]["leaderboard"];
        assert_eq!(board["title"], "c disagrees with the other judges most");
        assert_eq!(board["data"]["rows"][0]["count"], "8 of 12");
        assert_eq!(
            view["data"]["verdict"],
            "Check c first: it is furthest from b (5 of 6 scores more than 0.5 apart)."
        );
        assert_eq!(
            view["summary"],
            "Least alike: b and c, on 1 of 6 scores; over 2 items."
        );
    }

    /// A bump chart an agent saved before `add` refused `metrics` on it (from a real
    /// `views.json`, cut to three judges), with `values` per judge.
    fn legacy_bump(id: &str, values: [Value; 3]) -> Value {
        let metric = |id: &str, label: &str| json!({"id": id, "label": label, "better": "higher"});
        let rows: Vec<Value> = ["j_a", "j_b", "j_c"]
            .iter()
            .zip(values)
            .map(|(judge, values)| json!({"id": judge, "label": judge, "values": values}))
            .collect();
        json!({"id": id, "source": "agent", "view": {
            "ditto_view": 2, "kind": "bump", "title": "Judge ranks: pairwise_order vs separation",
            "summary": "Lines that cross show judges the two measures disagree on.",
            "metrics": [metric("pairwise_order", "rung pairs ordered right"),
                        metric("separation", "smallest neighboring-rung gap")],
            "metric_default": "pairwise_order",
            "data": {"columns": ["pairwise_order", "separation"], "show": "rank",
                     "better": ["higher", "higher"], "rows": rows}}})
    }

    #[test]
    fn a_saved_view_loses_only_metrics_its_kind_cant_use() {
        let bump = legacy_bump("view-1", [json!([1, 3]), json!([2, 1]), json!([3, 2])]);
        let served = repaired(bump.clone());
        assert!(served["view"].get("metrics").is_none());
        assert!(served["view"].get("metric_default").is_none());
        assert_eq!(served["view"]["data"], bump["view"]["data"]);
        assert!(check(&served["view"].to_string()).is_ok());
        // Data that names the metrics needs them, so the view stays as saved and Ditto says why.
        let mut by_metric = bump.clone();
        by_metric["view"]["data"]["rows"][0]["by_metric"] = json!({"separation": 0.2});
        assert_eq!(repaired(by_metric.clone()), by_metric);
        let mut ranking = bump;
        ranking["view"]["kind"] = json!("ranking");
        assert_eq!(repaired(ranking.clone()), ranking);
    }

    /// The views Golem builds for `study`, then saved bump charts as `served` repairs them, the
    /// last with a row short of a value, in a file the page's tests check with Ditto's own
    /// validator, since `check` reads only the envelope. `GOLEM_WRITE_PAGE_TYPES=1` rewrites it,
    /// as the page's `npm run generate:types` does.
    #[test]
    fn page_types_built_views_are_current() {
        const BUILT_VIEWS: &str = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../page/src/hillclimb/golem-views.gen.json"
        );
        let mut views = built(&study());
        views.push(repaired(legacy_bump(
            "view-saved-bump",
            [json!([1, 3]), json!([2, 1]), json!([3, 2])],
        )));
        views.push(repaired(legacy_bump(
            "view-saved-bump-short",
            [json!([1, 3]), json!([2]), json!([3, 2])],
        )));
        let fresh = serde_json::to_string_pretty(&views).unwrap() + "\n";
        if std::env::var_os("GOLEM_WRITE_PAGE_TYPES").is_some() {
            std::fs::write(BUILT_VIEWS, &fresh).unwrap();
        }
        let current = std::fs::read_to_string(BUILT_VIEWS).unwrap_or_default();
        assert!(
            current == fresh,
            "page/src/hillclimb/golem-views.gen.json is stale; run `npm run generate:types` in page/"
        );
    }

    #[test]
    fn a_model_id_names_its_family_and_thinking_level() {
        assert_eq!(
            family("claude-opus-5-5-medium"),
            Some(("claude-opus-5-5", 3))
        );
        assert_eq!(family("gpt-6-sol-none"), Some(("gpt-6-sol", 0)));
        assert_eq!(family("composer-2.5"), None);
        assert_eq!(family("m"), None);
    }
}
