//! An experiment's chart views, in the JSON format Ditto's viz components draw (`ditto_view` 1, one
//! of seven kinds, a title, a one-sentence summary, the metric, and the kind's data). Golem
//! builds some from the result's leaderboard: `intervals` for arms against the base, `ranking`
//! for ranked steps, and `ladder` when steps are ranked against a known order. An agent attaches
//! others with `experiment-view-add`, which checks the envelope and saves them in the experiment's
//! folder as `views.json`; Ditto checks each kind's data when it draws it.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::actions::{experiment, folder, open};
use super::compare::Ranked;
use super::plan::{Problem, problem};
use crate::failure::{Result, refused};
use crate::runs::store::getrandom;

pub const KINDS: [&str; 8] = [
    "experiment",
    "ranking",
    "intervals",
    "ladder",
    "heatmap",
    "series",
    "scatter",
    "table",
];
const FIELDS: [&str; 7] = [
    "ditto_view",
    "kind",
    "title",
    "summary",
    "metric",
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
    let view_rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut out = json!({
                "id": row["id"], "label": clip(row["label"].as_str().unwrap_or_default(), LABEL_CHARS),
                "value": row["value"], "n": row["n"], "tone": tone(row), "words": row["words"],
            });
            if let Some([lo, hi]) = row["interval"].as_array().map(Vec::as_slice) {
                out["lo"] = lo.clone();
                out["hi"] = hi.clone();
            }
            out
        })
        .collect();
    let view_metric = json!({"label": metric["label"], "unit": metric["unit"],
                             "better": metric["better"]});
    let note = "95% ranges come from resampling items (4,000 resamples); agreement's from the \
                Wilson interval.";
    let mut views = Vec::new();
    if board["subject"] == "arms" {
        let reference = board["reference"]["label"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches("base arm ");
        let beat: Vec<&str> = rows
            .iter()
            .filter(|row| tone(row) == "good")
            .filter_map(|row| row["label"].as_str())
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
                "ditto_view": 1, "kind": "intervals",
                "title": clip(&format!("Each arm against {reference}"), 120),
                "summary": clip(&summary, SUMMARY_CHARS), "metric": view_metric, "note": note,
                "data": {"reference": {"value": 0, "label": clip(&format!("same as {reference}"), LABEL_CHARS)},
                         "rows": view_rows},
            }),
        ));
        return views;
    }
    let (best, last) = (rows[0], rows[rows.len() - 1]);
    let within = rows.iter().filter(|row| tone(row) == "good").count();
    let value = |row: &Value| format!("{:.2}", row["value"].as_f64().unwrap_or_default());
    let summary = format!(
        "{} ranks first at {} and {} last at {}. {within} of {} steps are within noise of the \
         best, over {} items.",
        best["label"].as_str().unwrap_or_default(),
        value(best),
        last["label"].as_str().unwrap_or_default(),
        value(last),
        rows.len(),
        best["n"],
    );
    views.push(entry(
        "golem-ranking",
        json!({
            "ditto_view": 1, "kind": "ranking",
            "title": clip(&format!("Steps by {}", metric["label"].as_str().unwrap_or_default()), 120),
            "summary": clip(&summary, SUMMARY_CHARS), "metric": view_metric, "note": note,
            "data": {"rows": view_rows},
        }),
    ));
    let ladder = &ranked.ladder;
    let members = ladder["rows"].as_array().map_or(0, Vec::len);
    let rungs = ladder["order"].as_array().map_or(0, Vec::len);
    if rungs > 0 && members <= LADDER_MEMBERS && rungs <= LADDER_RUNGS {
        let field = ladder["field"].as_str().unwrap_or_default();
        let members: Vec<Value> = ladder["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                json!({"id": row["id"], "values": row["values"],
                       "label": clip(row["label"].as_str().unwrap_or_default(), LABEL_CHARS)})
            })
            .collect();
        views.push(entry(
            "golem-ladder",
            json!({
                "ditto_view": 1, "kind": "ladder",
                "title": clip(&format!("Each step's mean {field} per rung of the known order"), 120),
                "summary": clip(&format!(
                    "Mean {field} per arm, best rung first; a lower rung scored above a higher one \
                     is out of order. {} leads by {}.",
                    best["label"].as_str().unwrap_or_default(),
                    metric["label"].as_str().unwrap_or_default()
                ), SUMMARY_CHARS),
                "metric": {"label": field, "better": "higher"},
                "data": {"order": ladder["order"], "members": members},
            }),
        ));
    }
    views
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
    if view["ditto_view"] != json!(1) {
        problems.push(problem(
            "unknown_version",
            "the view needs \"ditto_view\": 1",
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
    if problems.is_empty() {
        Ok(view)
    } else {
        Err(problems)
    }
}

/// The views agents attached to experiment `id`, oldest first.
pub fn attached(id: &str) -> Vec<Value> {
    std::fs::read_to_string(folder(id).join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
        .unwrap_or_default()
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
        let bad = json!({"ditto_view": 2, "kind": "pie", "title": " ", "data": [], "href": "x",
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
}
