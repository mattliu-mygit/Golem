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
//! Version 2 needs Ditto 0.3.0; the options the built views use (`highlight`, a dist's `stack`,
//! a heatmap's `scale` and `numbers`, a scatter's `intervals` and `connect: "selected"`) need
//! 0.4.0.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::actions::{experiment, folder, open};
use super::compare::{AGREE_WITHIN, RESAMPLES, Ranked, StepCost, Study};
use super::plan::{Problem, problem};
use crate::failure::{Result, refused};
use crate::runs::store::getrandom;

/// The view format Golem builds; agents may attach 1 or 2.
const VERSION: u64 = 2;
pub const KINDS: [&str; 10] = [
    "experiment",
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
const VERSION_2_KINDS: [&str; 2] = ["dist", "bump"];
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
const LABEL_CHARS: usize = 80;
const SUMMARY_CHARS: usize = 600;
const LADDER_MEMBERS: usize = 40;
const LADDER_RUNGS: usize = 12;
/// The most steps a `dist` view facets; past that the small multiples are unreadable.
const DIST_MEMBERS: usize = 40;
/// Thinking levels a model ID may end with, lowest first, which a cost scatter joins in order.
const LEVELS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const FILE: &str = "views.json";

fn clip(text: &str, chars: usize) -> String {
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

fn text(value: &Value) -> &str {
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

/// "84%"
fn percent(share: f64) -> String {
    format!("{:.0}%", share * 100.0)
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
    views.push(entry("golem-ranking", ranking(board, &rows, &note)));
    let (best, label) = (rows[0], text(&metric["label"]));
    let ladder = &ranked.ladder;
    let members = ladder["rows"].as_array().map_or(0, Vec::len);
    let rungs = ladder["order"].as_array().map_or(0, Vec::len);
    if rungs > 0 && members <= LADDER_MEMBERS && rungs <= LADDER_RUNGS {
        let field = text(&ladder["field"]);
        let members: Vec<Value> = ladder["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                json!({"id": row["id"], "values": row["values"],
                       "label": clip(text(&row["label"]), LABEL_CHARS)})
            })
            .collect();
        // The leader draws in color with its name at its line's end and the rest in gray, so a
        // ladder of 20 steps reads as one line; picking another step colors that one instead.
        let others = members.len().saturating_sub(1);
        views.push(entry(
            "golem-ladder",
            json!({
                "ditto_view": VERSION, "kind": "ladder",
                "title": clip(&format!("Each step's mean {field} per rung of the known order"), 120),
                "summary": clip(&format!(
                    "{}, first by {label}, in color; the other {others} {} in gray. Pick another \
                     step in the list to put it in color.",
                    text(&best["label"]),
                    if others == 1 { "step" } else { "steps" },
                ), SUMMARY_CHARS),
                "metric": {"label": field, "better": "higher"},
                "highlight": [best["id"]],
                "data": {"order": ladder["order"], "members": members},
            }),
        ));
    }
    if let Some(study) = &ranked.study {
        views.extend(dist(study));
        views.extend(agreement(study));
        views.extend(cost_scatter(study, metric));
    }
    views
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "4,000"
fn thousands(n: usize) -> String {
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

/// The ranked steps with every metric the comparison computed; the reader picks one, the
/// default first.
fn ranking(board: &Value, rows: &[&Value], note: &str) -> Value {
    let metric = &board["metric"];
    let items = rows
        .iter()
        .filter_map(|row| row["n"].as_u64())
        .max()
        .unwrap_or(0);
    let metrics: Vec<Value> = board["metrics"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| view_metric(m, items))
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
                    let mut out = json!({
                        "value": measured["value"], "n": measured["n"], "tone": tone,
                        "rank_range": measured["rank_range"],
                        "words": match measured["tone"].as_str() {
                            Some("better") => "ahead beyond noise",
                            Some("worse") => "behind the leader beyond noise",
                            _ => "within noise of the leader",
                        },
                    });
                    if let Some([lo, hi]) = measured["interval"].as_array().map(Vec::as_slice) {
                        out["lo"] = lo.clone();
                        out["hi"] = hi.clone();
                    }
                    (id.clone(), out)
                })
                .collect();
            json!({"id": row["id"], "label": clip(text(&row["label"]), LABEL_CHARS),
                   "by_metric": by_metric})
        })
        .collect();
    let (best, last) = (rows[0], rows[rows.len() - 1]);
    let within = rows.iter().filter(|row| tone(row) == "good").count();
    let value = |row: &Value| format!("{:.2}", row["value"].as_f64().unwrap_or_default());
    let summary = format!(
        "By {}, {} ranks first at {} and {} last at {}. {within} of {} steps are within noise of \
         the best, over {} items.",
        text(&metric["label"]),
        text(&best["label"]),
        value(best),
        text(&last["label"]),
        value(last),
        rows.len(),
        best["n"],
    );
    json!({
        "ditto_view": VERSION, "kind": "ranking",
        "title": "Steps ranked by the metric you pick",
        "summary": clip(&summary, SUMMARY_CHARS), "metrics": metrics,
        "metric_default": board["metric_default"], "note": note,
        "data": {"rows": view_rows},
    })
}

/// Every item's score from each step, one row per step in leaderboard order, each dot colored by
/// its rung and equal scores side by side (`stack: "across"`), so a step that separates rungs
/// shows its colors apart and each row stays one dot tall; only against a known order and for at
/// most `DIST_MEMBERS` steps.
fn dist(study: &Study) -> Option<Value> {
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
    Some(entry(
        "golem-dist",
        json!({
            "ditto_view": VERSION, "kind": "dist",
            "title": clip(&format!("Every item's {field} from each step, by rung"), 120),
            "summary": clip(&format!(
                "One row per step; each dot is one item's {field} on one rung, colored by rung. A \
                 step that separates rungs shows its colors apart; {} first, the leader by the \
                 default metric.",
                study.spread[0].label
            ), SUMMARY_CHARS),
            "metric": {"label": field, "better": "higher"},
            "data": {"mode": "points", "stack": "across", "group_label": "rung", "rows": rows},
        }),
    ))
}

/// How well the steps agree, as an `experiment`: its leaderboard ranks each step by how often
/// it disagrees with the others (more than `AGREE_WITHIN` apart on the same item and arm), and
/// its one view is the matrix of every pair, with the weighted kappa as each cell's extra value
/// and steps ordered so agreeing ones sit together. Compact draws the verdict and the
/// leaderboard; full adds the matrix. The matrix colors around its median (`scale: "data"`),
/// since agreement between judges sits in a narrow band such as 0.92 to 1.0, and writes numbers
/// only for the picked step so 20 columns fit a panel. None when no two steps scored the same
/// item and arm.
fn agreement(study: &Study) -> Option<Value> {
    let matrix = study.agreement.as_ref()?;
    let field = &study.field;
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
    // Every pair once, least alike first.
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (i, row) in matrix.cells.iter().enumerate() {
        for (j, cell) in row.iter().enumerate().skip(i + 1) {
            if let Some(pair) = cell {
                pairs.push((pair.within, i, j));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (&least, &most) = (pairs.first()?, pairs.last()?);
    let describe = |(share, i, j): (f64, usize, usize)| {
        format!("{} and {} ({})", labels[i], labels[j], percent(share))
    };
    let matrix_summary = if pairs.len() > 1 {
        format!(
            "Most alike: {}; least alike: {}, as the share of {field} scores within \
             {AGREE_WITHIN} of each other.",
            describe(most),
            describe(least)
        )
    } else {
        format!(
            "{} and {} score {field} within {AGREE_WITHIN} of each other on {} of shared scores.",
            labels[most.1],
            labels[most.2],
            percent(most.0)
        )
    };
    let view_matrix = json!({
        "kind": "heatmap",
        "title": clip(&format!("How often each pair of steps agree on {field}"), 120),
        "summary": clip(&matrix_summary, SUMMARY_CHARS),
        "metric": {"label": format!("scores within {AGREE_WITHIN}"), "unit": "share",
                   "better": "higher"},
        "note": "Each cell also gives the quadratic weighted kappa. Raw agreement and kappa \
                 differ when most scores are the same value; read both.",
        "data": {"mode": "matrix", "symmetric": true, "rows": labels, "columns": labels,
                 "row_label": "step", "column_label": "step",
                 "cell_label": format!("the share of item and arm scores where the row's step \
                                        and the column's step gave {field} within \
                                        {AGREE_WITHIN} of each other"),
                 "scale": "data", "numbers": "select", "cells": cells},
    });
    // Each step's mean share of scores apart from each other step, its range over the others,
    // and the step it disagrees with most; most disagreeing first. Shares round to the 3
    // decimals the leaderboard shows, so a mean of three 2/3 shares neither falls under its own
    // range nor breaks a tie by one bit.
    let round = |share: f64| (share * 1000.0).round() / 1000.0;
    let mut apart: Vec<(usize, f64, f64, f64, usize)> = (0..labels.len())
        .filter_map(|i| {
            let others: Vec<(usize, f64)> = matrix.cells[i]
                .iter()
                .enumerate()
                .filter_map(|(j, cell)| Some((j, 1.0 - cell.as_ref()?.within)))
                .collect();
            let &(worst, _) = others.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
            let shares = others.iter().map(|(_, share)| *share);
            let mean = shares.clone().sum::<f64>() / others.len() as f64;
            let lo = shares.clone().fold(f64::INFINITY, f64::min);
            let hi = shares.fold(f64::NEG_INFINITY, f64::max);
            Some((i, round(mean), round(lo), round(hi), worst))
        })
        .collect();
    apart.sort_by(|a, b| b.1.total_cmp(&a.1).then(labels[a.0].cmp(&labels[b.0])));
    let (first, last) = (apart[0], apart[apart.len() - 1]);
    let leaderboard_rows: Vec<Value> = apart
        .iter()
        .map(|&(i, mean, lo, hi, worst)| {
            json!({"id": matrix.ids[i], "label": labels[i], "value": mean, "lo": lo, "hi": hi,
                   "extra": {"Disagrees most with": labels[worst]}})
        })
        .collect();
    let leaderboard = json!({
        "kind": "ranking",
        "title": "How often each step disagrees with the other steps",
        "summary": clip(&format!(
            "{} disagrees with the others most ({} of scores more than {AGREE_WITHIN} apart, on \
             average); {} least ({}).",
            labels[first.0],
            percent(first.1),
            labels[last.0],
            percent(last.1)
        ), SUMMARY_CHARS),
        "metric": {"label": format!("mean share of scores more than {AGREE_WITHIN} apart"),
                   "unit": "share", "decimals": 3},
        "note": format!(
            "Each step against each of the other {}, over the item and arm scores both gave. The \
             line runs from the step's most alike partner to its least alike one.",
            labels.len() - 1
        ),
        "data": {"show_extra": "row", "rows": leaderboard_rows},
    });
    // With two steps, or a tie at the top, no one step stands out to check.
    let verdict = if apart.len() > 1 && first.1 > apart[1].1 {
        format!(
            "{} is the step to check: it disagrees with the others most, and with {} most of all \
             ({} of scores more than {AGREE_WITHIN} apart).",
            labels[first.0],
            labels[first.4],
            percent(1.0 - matrix.cells[first.0][first.4].map_or(0.0, |pair| pair.within))
        )
    } else {
        format!(
            "No step disagrees with the others more than the rest: {} of scores more than \
             {AGREE_WITHIN} apart, on average.",
            percent(first.1)
        )
    };
    let median = pairs[pairs.len() / 2].0;
    Some(entry(
        "golem-agreement",
        json!({
            "ditto_view": VERSION, "kind": "experiment",
            "title": clip(&format!("How well the steps agree on {field}"), 120),
            "summary": clip(&format!(
                "Half the pairs of steps agree on {} of {field} scores or more.",
                percent(median)
            ), SUMMARY_CHARS),
            "data": {
                "question": format!("Do the steps give the same {field} scores to the same items \
                                     and arms?"),
                "compared": format!("{} steps, each pair over the item and arm scores both gave, \
                                     by the share of scores within {AGREE_WITHIN}", labels.len()),
                "verdict": clip(&verdict, SUMMARY_CHARS),
                "leaderboard": leaderboard,
                "views": [view_matrix],
            },
        }),
    ))
}

/// A model ID's family and thinking level, from a level suffix such as `-medium`.
fn family(model: &str) -> Option<(&str, usize)> {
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
    // Ditto draws the frontier itself (`"frontier": true`); Golem finds it only to name it.
    let on: Vec<String> = points
        .iter()
        .filter(|(_, x, y)| !points.iter().any(|(_, ox, oy)| beats((*ox, *oy), (*x, *y))))
        .map(|(cost, _, _)| clip(&cost.label, LABEL_CHARS))
        .collect();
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
    let (x_axis, per) = if by_cost {
        (
            json!({"label": "cost per item", "unit": "USD", "scale": "log", "better": "lower"}),
            "cheaper",
        )
    } else {
        (
            json!({"label": "time per item", "unit": "seconds", "scale": "log", "better": "lower"}),
            "faster",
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
    Some(entry(
        "golem-cost",
        json!({
            "ditto_view": VERSION, "kind": "scatter",
            "title": clip(&capitalized(&format!("{} against {}", text(&metric["label"]),
                                               text(&x_axis["label"]))), 120),
            "summary": clip(&format!(
                "{} of {} steps are on the frontier, where no other step is both {per} and \
                 better: {}.",
                on.len(),
                view_points.len(),
                on.join(", ")
            ), SUMMARY_CHARS),
            "note": "The frontier uses point values; a step within its range of the frontier is on \
                     it within noise.",
            "data": data,
        }),
    ))
}

fn entry(id: &str, view: Value) -> Value {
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
    crate::state::write_atomic(
        &folder(id).join(FILE),
        &Value::from(views.to_vec()).to_string(),
    )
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
        assert!(top["by_metric"]["separation"]["rank_range"].is_array());
        assert!(top["by_metric"]["separation"]["tone"].is_string());

        let ladder = view(&views, "golem-ladder");
        assert_eq!(ladder["highlight"], json!(["j_high"]));
        assert!(
            text(&ladder["summary"]).starts_with("opus-high, first by "),
            "{}",
            ladder["summary"]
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
        // opus-high (5, 3, 1) and the panel (3 always) are each 2 apart from every other step on
        // two of three arms; opus-low and opus-medium score alike, so they disagree least. The
        // top two tie, so no one step is named.
        let ids: Vec<&str> = apart.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["j_high", "judge", "j_low", "j_slow"]);
        assert_eq!(apart[0].1, apart[1].1);
        assert!(
            text(&agreement["data"]["verdict"]).starts_with("No step disagrees"),
            "{}",
            agreement["data"]["verdict"]
        );
        let matrix = &agreement["data"]["views"][0];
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
            "3 of 4 steps are on the frontier, where no other step is both faster and better: \
             opus-low, opus-high, panel."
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
