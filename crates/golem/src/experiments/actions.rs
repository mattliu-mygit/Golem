//! The plugin actions an agent or the page drives experiments with: create one, read and replace
//! its draft plan, start it, watch it, read its result, cancel and resume it. They write the run
//! database and the experiment's folder and exit; the daemon runs the experiment.
//!
//! Each experiment has a folder, `<state>/experiments/<id>/`, holding `data/` (the dataset),
//! `skills/` (one folder per arm), and once it starts, `pinned-skills/` (`snapshot`). A plan's
//! relative `dataset` and `skill_dir` paths are saved resolved against that folder, so the
//! daemon and the page always read absolute paths.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use prompting_time_plugin::confirm::Mode;
use serde_json::{Value, json};

use super::plan::Plan;
use super::store::{Experiment, ExperimentStore, new_id};
use super::{Checked, cost, placement};
use crate::confirm;
use crate::db::StoreError;
use crate::failure::{Failure, Result, configuration, refused};

/// The newest events `experiment-status` shows: enough to follow every call of a small
/// experiment (each call records about three), while the run database keeps up to 10,000.
const EVENTS_SHOWN: i64 = 500;
/// The items `experiment-results` lists where the judges disagreed most.
const DISAGREEMENTS_SHOWN: usize = 5;

pub(super) fn open(path: &Path) -> Result<ExperimentStore> {
    ExperimentStore::open(path).map_err(|e| configuration(e.to_string()))
}

pub(super) fn refusal(error: StoreError) -> Failure {
    match error {
        StoreError::Database(text) => Failure::Other(text),
        StoreError::Conflict(text) | StoreError::Invalid(text) => refused(text),
    }
}

/// A plan write or start that lost the compare-and-swap on the plan revision: exit 10, so the
/// reader reads the experiment again.
fn revision_conflict(error: StoreError) -> Failure {
    match error {
        StoreError::Conflict(text) => {
            Failure::RevisionConflict(format!("{text}. Read the experiment again and retry."))
        }
        other => refusal(other),
    }
}

pub(super) fn experiment(store: &ExperimentStore, id: &str) -> Result<Experiment> {
    store
        .get(id)
        .map_err(refusal)?
        .ok_or_else(|| refused(format!("There is no experiment {id}.")))
}

/// The experiment's folder in the state folder.
pub fn folder(id: &str) -> PathBuf {
    crate::state::state_dir().join("experiments").join(id)
}

fn route(id: &str) -> String {
    format!("/hillclimbs/{id}")
}

/// The plan with a relative `dataset` and each relative `skill_dir` made absolute under
/// `folder`; absolute and `~/` paths stay as they are.
fn resolve_paths(mut plan: Value, folder: &Path) -> Value {
    let resolve = |value: &mut Value| {
        let resolved = value
            .as_str()
            .filter(|path| !path.is_empty() && !path.starts_with('/') && !path.starts_with("~/"))
            .map(|path| folder.join(path).display().to_string());
        if let Some(resolved) = resolved {
            *value = json!(resolved);
        }
    };
    if let Some(dataset) = plan.get_mut("dataset") {
        resolve(dataset);
    }
    if let Some(arms) = plan.get_mut("arms").and_then(Value::as_array_mut) {
        for arm in arms {
            if let Some(dir) = arm.get_mut("skill_dir") {
                resolve(dir);
            }
        }
    }
    plan
}

/// A new experiment's plan: two arms and the built-in steps, with the models left for the agent
/// to choose.
fn draft_plan(question: &str) -> Value {
    json!({
        "question": question,
        "dataset": "data",
        "split": "tune",
        "arms": [
            {"id": "base", "skill_dir": "skills/base"},
            {"id": "candidate", "skill_dir": "skills/candidate"},
        ],
        "steps": [
            {"name": "draft", "type": "draft", "provider": "devin", "model": ""},
            {"name": "judge", "type": "judge", "provider": "devin", "model": "", "judges": 2,
             "metrics": ["reasoning"]},
        ],
        "primary_metric": "reasoning",
        "pilot_items": 2,
    })
}

fn question(plan: &Value) -> &str {
    plan["question"].as_str().unwrap_or_default()
}

/// The safeguards the plan turns off, each with its reason.
fn exceptions(plan: &Value) -> Vec<Value> {
    plan["safeguards"]["exceptions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|exception| {
            Some(json!({
                "safeguard": exception["safeguard"].as_str()?,
                "reason": exception["reason"].as_str()?,
            }))
        })
        .collect()
}

fn listed(problems: &[super::plan::Problem]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// What the checked plan's calls may spend (`cost::estimate`), and where they run.
fn estimate(store: &ExperimentStore, checked: &Checked) -> Result<cost::Estimate> {
    let past = store.past_output_tokens().map_err(refusal)?;
    let mut estimate = cost::estimate(checked, &past, cost::prices());
    let places = placement::where_kinds_run(&checked.plan);
    cost::name_places(&mut estimate, &checked.plan, &places);
    Ok(estimate)
}

/// `experiment-new` and `experiment-plan`'s answer: the plan, every problem `check` finds in it
/// and the folders it names, and, for a plan with none, its cost estimate.
pub fn plan_view(store: &ExperimentStore, found: &Experiment) -> Result<Value> {
    let (problems, cost_estimate): (Vec<Value>, Value) = match super::check(&found.plan) {
        Ok(checked) => (Vec::new(), json!(estimate(store, &checked)?)),
        Err(problems) => (
            problems
                .iter()
                .map(|p| json!({"code": p.code, "message": p.message}))
                .collect(),
            Value::Null,
        ),
    };
    Ok(json!({
        "format": 1,
        "experiment_id": found.experiment_id,
        "status": found.status,
        "folder": folder(&found.experiment_id).display().to_string(),
        "plan_revision": found.plan_revision,
        "plan": found.plan,
        "valid": problems.is_empty(),
        "problems": problems,
        "cost_estimate": cost_estimate,
    }))
}

/// `experiment-new`: a folder with empty `data/items`, `data/answers`, and `skills`, and a draft
/// plan that names them.
pub fn new_experiment(path: &Path, question: Option<&str>) -> Result<Value> {
    let store = open(path)?;
    let id = new_id();
    let folder = folder(&id);
    for sub in ["data/items", "data/answers", "skills"] {
        std::fs::create_dir_all(folder.join(sub))?;
    }
    let plan = resolve_paths(draft_plan(question.unwrap_or_default()), &folder);
    let created = store.create(&id, &plan).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    plan_view(&store, &created)
}

/// `experiment-plan`: the plan, or, given the revision read and a new plan, the plan saved in
/// its place. A plan with problems is saved too, so it can be fixed in steps; only a valid plan
/// starts.
pub fn plan(path: &Path, id: &str, replace: Option<(&str, i64)>) -> Result<Value> {
    let store = open(path)?;
    let found = experiment(&store, id)?;
    let Some((text, revision)) = replace else {
        return plan_view(&store, &found);
    };
    let plan: Value =
        serde_json::from_str(text).map_err(|e| refused(format!("The plan is not JSON: {e}")))?;
    if !plan.is_object() {
        return Err(refused("The plan must be a JSON object."));
    }
    let plan = resolve_paths(plan, &folder(id));
    let saved = store
        .save_plan(id, &plan, revision)
        .map_err(revision_conflict)?;
    let _ = crate::notify_runs_changed();
    plan_view(&store, &saved)
}

/// The start request the user confirms: what runs and what it may spend, plus the plan and the
/// dataset's digest, so a change to either changes the fingerprint.
fn start_request(found: &Experiment, checked: &Checked, estimate: &cost::Estimate) -> Value {
    let plan = &checked.plan;
    let items = checked.dataset.items.len();
    let calls: usize = plan
        .steps
        .iter()
        .map(|step| match step.kind.as_str() {
            "judge" => items * step.judges.unwrap_or(1),
            _ => items * plan.arms.len(),
        })
        .sum();
    let steps: Vec<String> = plan
        .steps
        .iter()
        .map(|step| format!("{} ({}: {})", step.name, step.provider, step.model))
        .collect();
    json!({
        "action": "experiment-start",
        "experiment_id": found.experiment_id,
        "plan_revision": found.plan_revision,
        "question": plan.question,
        "split": plan.split,
        "items": items,
        "arms": plan.arms.iter().map(|arm| arm.id.as_str()).collect::<Vec<_>>(),
        "steps": steps,
        "ran_without": plan.safeguards.exceptions,
        "starts": format!(
            "A pilot on the first {} of {items} items through every step and arm, then the full \
             run: {calls} model calls in all, each spending on its step's provider.",
            plan.pilot_items.min(items)
        ),
        "cost_estimate": estimate,
        "dataset_sha256": checked.dataset.sha256,
        "plan": found.plan,
    })
}

/// `experiment-start`: hands a valid draft still at `revision` to the daemon.
pub fn start(path: &Path, id: &str, revision: i64, mode: &Mode) -> Result<Option<Value>> {
    let store = open(path)?;
    let found = experiment(&store, id)?;
    if found.status != "draft" {
        return Err(refused(format!(
            "Experiment {id} is {}; only a draft starts. Resume a failed or cancelled \
             experiment instead.",
            found.status
        )));
    }
    if found.plan_revision != revision {
        return Err(Failure::RevisionConflict(format!(
            "Experiment {id} plan revision conflict: expected {revision}, current {}. Read the \
             experiment again and retry.",
            found.plan_revision
        )));
    }
    let checked = super::check(&found.plan).map_err(|problems| {
        refused(format!(
            "The plan has problems, so nothing started: {}",
            listed(&problems)
        ))
    })?;
    let estimate = estimate(&store, &checked)?;
    let request = start_request(&found, &checked, &estimate);
    let text = confirm::request_text(&request);
    if !confirm::confirmed("experiment-start", &text, mode)? {
        return Ok(None);
    }
    let started = store.start(id, revision).map_err(revision_conflict)?;
    // The estimate the user confirmed, which the page shows beside what the calls spend. It
    // holds only the plan's names and Golem's numbers and words, so unlike the daemon's events
    // it isn't redacted, which would read "Input tokens: counted ..." as a secret.
    if let Err(error) = store.append_event(
        id,
        cost::ESTIMATE_EVENT,
        &estimate.summary,
        &json!(estimate),
    ) {
        eprintln!("Experiment {id} cost estimate could not be recorded: {error}");
    }
    let _ = crate::notify_runs_changed();
    Ok(Some(json!({
        "format": 1,
        "experiment_id": id,
        "status": started.status,
        "route": route(id),
    })))
}

/// `experiment-status`, and the page's experiment: the plan, progress counts, the newest events,
/// and the comparison once there is one.
pub fn detail(store: &ExperimentStore, found: &Experiment) -> Result<Value> {
    let id = found.experiment_id.as_str();
    let (events, event_count) = store.events(id, EVENTS_SHOWN).map_err(refusal)?;
    let progress = match &found.progress {
        Some(progress) => {
            let (succeeded, failed) = store.call_counts(id).map_err(refusal)?;
            json!({
                "phase": progress["phase"],
                "total_calls": progress["total_calls"],
                "pilot_items": progress["pilot_items"],
                "succeeded": succeeded,
                "failed": failed,
            })
        }
        None => Value::Null,
    };
    let cost_estimate = store
        .first_event_details(id, cost::ESTIMATE_EVENT)
        .map_err(refusal)?
        .unwrap_or(Value::Null);
    let calls = store.call_results(id).map_err(refusal)?;
    let cost_actual = if calls.is_empty() {
        Value::Null
    } else {
        let steps: Vec<String> = found.plan["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|step| step["name"].as_str().map(str::to_string))
            .collect();
        let running = matches!(found.status.as_str(), "pilot" | "running");
        json!(cost::actual(&steps, &calls, running))
    };
    let comparison = found
        .result
        .as_ref()
        .map_or(Value::Null, |result| result["comparison"].clone());
    Ok(json!({
        "format": 1,
        "experiment_id": id,
        "status": found.status,
        "created_at": found.created_at,
        "question": question(&found.plan),
        "plan_revision": found.plan_revision,
        "plan": found.plan,
        "progress": progress,
        "error": found.error,
        "events": events,
        "event_count": event_count,
        "comparison": comparison,
        "ran_without": exceptions(&found.plan),
        "suggestions": [],
        "cost_estimate": cost_estimate,
        "cost_actual": cost_actual,
    }))
}

pub fn status(path: &Path, id: &str) -> Result<Value> {
    let store = open(path)?;
    let found = experiment(&store, id)?;
    detail(&store, &found)
}

/// One item's judge scores on a metric: (the widest gap between two judges' scores of the same
/// arm, item, source, each arm's scores, judge 1 first).
type ScoredItem = (f64, String, String, serde_json::Map<String, Value>);

/// Every item in the result rows with each arm's judge scores on `metric`, in the order the rows
/// first name the item.
fn scored_items(rows: &Value, metric: &str) -> Vec<ScoredItem> {
    let mut items: Vec<ScoredItem> = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let item = row["item"].as_str().unwrap_or_default();
        let scores: Vec<f64> = row["scores"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|judge| judge[metric].as_f64())
            .collect();
        let high = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let low = scores.iter().copied().fold(f64::INFINITY, f64::min);
        let spread = if scores.len() < 2 { 0.0 } else { high - low };
        let found = items.iter().position(|(_, known, ..)| known == item);
        let index = match found {
            Some(index) => index,
            None => {
                let source = row["source"].as_str().unwrap_or_default().to_string();
                items.push((0.0, item.to_string(), source, serde_json::Map::new()));
                items.len() - 1
            }
        };
        let entry = &mut items[index];
        entry.0 = entry.0.max(spread);
        entry.3.insert(
            row["arm"].as_str().unwrap_or_default().into(),
            json!(scores),
        );
    }
    items
}

/// `item_scores`: every item's judge scores on `metric` per arm, for the page's charts.
fn item_scores(rows: &Value, metric: &str) -> Vec<Value> {
    scored_items(rows, metric)
        .into_iter()
        .map(|(_, item, source, scores)| json!({"item": item, "source": source, "scores": scores}))
        .collect()
}

/// The items whose judges disagreed most on `metric`: per item, the widest gap between two
/// judges' scores of the same arm, widest first, leaving out items where every judge agreed.
fn disagreements(rows: &Value, metric: &str) -> Vec<Value> {
    let mut items = scored_items(rows, metric);
    items.retain(|(spread, ..)| *spread > 0.0);
    items.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    items
        .into_iter()
        .take(DISAGREEMENTS_SHOWN)
        .map(|(spread, item, source, scores)| {
            json!({"item": item, "source": source, "spread": spread, "scores": scores})
        })
        .collect()
}

/// The finished calls' running totals, oldest first: at each finish time, how many calls had
/// succeeded and how many had failed by then (each call counted once, by how its last attempt
/// ended). `calls` is `calls_detail`, in finish order.
fn timeline(calls: &[Value]) -> Vec<Value> {
    let (mut succeeded, mut failed) = (0, 0);
    let mut points: Vec<Value> = Vec::new();
    for call in calls {
        let Some(at) = call["finished_at"].as_str() else {
            continue;
        };
        if call["status"] == "succeeded" {
            succeeded += 1;
        } else {
            failed += 1;
        }
        let point = json!({"at": at, "succeeded": succeeded, "failed": failed});
        match points.last_mut() {
            Some(last) if last["at"] == at => *last = point,
            _ => points.push(point),
        }
    }
    points
}

/// `experiment-results`: the comparison with each arm's interval and verdict, the arms the
/// accept rule takes, the items the judges disagreed on most, every item's judge scores, and
/// every call with its duration and finish time, with the running totals of finished calls; the
/// leaderboard of what the plan's `compare` block ranks, the ladder table when it ranks steps,
/// and the chart views built from them or attached by an agent. A failed experiment's partial
/// result is shown too.
pub fn results_view(store: &ExperimentStore, found: &Experiment) -> Result<Value> {
    let id = &found.experiment_id;
    let Some(result) = &found.result else {
        return Err(refused(format!(
            "Experiment {id} is {}; it has no result yet.",
            found.status
        )));
    };
    let comparison = &result["comparison"];
    let plan = Plan::parse(&found.plan)
        .map_err(|problem| refused(format!("Experiment {id}'s plan doesn't parse: {problem}")))?;
    let calls = if plan.comparison().subject == super::plan::Subject::Steps {
        store.succeeded_calls(id, None).map_err(refusal)?
    } else {
        Vec::new()
    };
    let answers = super::compare::read_answers(&plan, &calls);
    let ranked = super::compare::rank(&plan, result, &calls, &answers);
    // Ranked steps have fixture arms, which nothing should install.
    let accepted: Vec<&Value> = comparison["arms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|arm| ranked.install_relevant && arm["accepted"] == json!(true))
        .map(|arm| &arm["arm"])
        .collect();
    let metric = result["primary_metric"].as_str().unwrap_or_default();
    let calls_detail = store.calls_detail(id).map_err(refusal)?;
    let timeline = timeline(&calls_detail);
    let run = super::answers::Run {
        plan: &plan,
        result,
        calls: &calls_detail,
        dates: item_dates(&plan, result, &calls),
    };
    // The answer per question first; the page draws it and folds the rest under it.
    let mut views: Vec<Value> = super::answers::answer(&ranked, &run).into_iter().collect();
    views.extend(super::views::built(&ranked));
    views.extend(super::views::attached(id));
    let step_scores = ranked.study.as_ref().map(|study| {
        study
            .scores
            .iter()
            .map(|step| (step.id.clone(), json!(step.grid)))
            .collect::<serde_json::Map<_, _>>()
    });
    Ok(json!({
        "format": 1,
        "experiment_id": id,
        "status": found.status,
        "question": question(&found.plan),
        "split": found.plan["split"].as_str().unwrap_or_default(),
        "base": result["base"],
        "primary_metric": metric,
        "comparison": comparison,
        "accepted": accepted,
        "disagreements": disagreements(&result["rows"], metric),
        "item_scores": item_scores(&result["rows"], metric),
        "step_scores": step_scores,
        "calls": result["calls"],
        "calls_detail": calls_detail,
        "timeline": timeline,
        "ran_without": result["ran_without"],
        "skill_snapshots": result["skill_snapshots"],
        "error": found.error,
        "compare": ranked.compare,
        "leaderboard": ranked.leaderboard,
        "ladder": ranked.ladder,
        "views": views,
        "install_relevant": ranked.install_relevant,
    }))
}

/// The first and last `at` of the items the result scored, from `items/<id>.json` in the dataset
/// folder; none when the folder or the times are gone.
fn item_dates(
    plan: &super::plan::Plan,
    result: &Value,
    calls: &[super::store::CallResult],
) -> Option<(String, String)> {
    let mut items: Vec<&str> = result["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["item"].as_str())
        .chain(calls.iter().map(|call| call.item.as_str()))
        .collect();
    items.sort_unstable();
    items.dedup();
    let folder = plan.dataset_dir().join("items");
    let mut times: Vec<String> = items
        .iter()
        .filter_map(|item| {
            let text = std::fs::read_to_string(folder.join(format!("{item}.json"))).ok()?;
            let found: Value = serde_json::from_str(&text).ok()?;
            found["at"].as_str().map(ToString::to_string)
        })
        .collect();
    times.sort();
    Some((times.first()?.clone(), times.last()?.clone()))
}

pub fn results(path: &Path, id: &str) -> Result<Value> {
    let store = open(path)?;
    results_view(&store, &experiment(&store, id)?)
}

/// `experiments`: one line per experiment, newest first.
pub fn card(found: &Experiment) -> Value {
    let verdict = found
        .result
        .as_ref()
        .and_then(|result| result["comparison"]["verdict"].as_str());
    json!({
        "experiment_id": found.experiment_id,
        "status": found.status,
        "created_at": found.created_at,
        "question": question(&found.plan),
        "split": found.plan["split"].as_str().unwrap_or_default(),
        "verdict": verdict,
    })
}

pub fn list(path: &Path) -> Result<Value> {
    let store = open(path)?;
    let found = store.list().map_err(refusal)?;
    let cards = found
        .iter()
        .map(|experiment| {
            let mut line = card(experiment);
            // A study that ranks steps, such as judges, answers with its leader, not the fixture
            // arms' verdict.
            if experiment.plan["compare"]["subject"] == "steps"
                && experiment.result.is_some()
                && let Some(best) = leader(&store, experiment)
            {
                let value = best["value"]
                    .as_f64()
                    .map_or(String::new(), |v| format!(" {v:.2}"));
                line["verdict"] = json!(format!(
                    "Best: {}{value}",
                    best["label"].as_str().unwrap_or("?")
                ));
            }
            line
        })
        .collect::<Vec<_>>();
    Ok(json!({"format": 1, "experiments": cards}))
}

/// The top row of a study's leaderboard, as `experiment-results` ranks it, from only the ranked
/// steps' calls and without ranges (`compare::leader`); none when the plan doesn't parse.
fn leader(store: &ExperimentStore, found: &Experiment) -> Option<Value> {
    let plan = Plan::parse(&found.plan).ok()?;
    let steps = super::compare::leader_steps(&plan);
    let calls = store
        .succeeded_calls(&found.experiment_id, Some(&steps))
        .ok()?;
    let answers = super::compare::read_answers(&plan, &calls);
    super::compare::leader(&plan, &calls, &answers)
}

/// `experiment-cancel`: the daemon stops the experiment's calls within one poll.
pub fn cancel(path: &Path, id: &str) -> Result<Value> {
    let store = open(path)?;
    let found = experiment(&store, id)?;
    store.cancel(id).map_err(refusal)?;
    super::execute::event(
        &store,
        id,
        "cancelled",
        &format!("Cancelled while {}", found.status),
        json!({"phase": "cancelled", "from_status": found.status}),
    );
    let _ = crate::notify_runs_changed();
    Ok(json!({"format": 1, "experiment_id": id, "status": "cancelled"}))
}

/// `experiment-resume`: hands a failed or cancelled experiment back to the daemon, which reruns
/// only the calls that didn't succeed.
pub fn resume(path: &Path, id: &str, mode: &Mode) -> Result<Option<Value>> {
    let store = open(path)?;
    let found = experiment(&store, id)?;
    if !matches!(found.status.as_str(), "failed" | "cancelled") {
        return Err(refused(format!(
            "Experiment {id} is {}; only a failed or cancelled experiment resumes.",
            found.status
        )));
    }
    if found.pinned_plan.is_none()
        && let Err(problems) = super::check(&found.plan)
    {
        return Err(refused(format!(
            "The plan has problems, so nothing resumed; start a new experiment: {}",
            listed(&problems)
        )));
    }
    let plan = match &found.pinned_plan {
        None => &found.plan,
        Some(pinned) => &pinned["plan"],
    };
    let plan = Plan::parse(plan).map_err(|problem| {
        refused(format!(
            "Experiment {id}'s pinned plan doesn't parse, so nothing resumed: {problem}"
        ))
    })?;
    let (succeeded, failed) = store.call_counts(id).map_err(refusal)?;
    // What the calls left may spend: the start's estimate, less each step's succeeded calls.
    let cost_estimate = match store
        .first_event_details(id, cost::ESTIMATE_EVENT)
        .map_err(refusal)?
        .and_then(|found| serde_json::from_value::<cost::Estimate>(found).ok())
    {
        Some(started) => {
            let mut done: BTreeMap<String, u64> = BTreeMap::new();
            for call in store.calls_detail(id).map_err(refusal)? {
                if let (Some(step), Some("succeeded")) =
                    (call["step"].as_str(), call["status"].as_str())
                {
                    *done.entry(step.to_string()).or_default() += 1;
                }
            }
            let mut remaining = cost::remaining(&started, &done);
            // Drafts and judges left run where the config places them now; tool-using calls
            // where they started, and when the config moved them the preview warns with the
            // daemon's own refusal (`ToolsPlace::moved_to`).
            let mut places = placement::where_kinds_run(&plan);
            let mut moved = None;
            if let (Ok(places), Some(started)) = (
                &mut places,
                found
                    .pinned_plan
                    .as_ref()
                    .and_then(placement::ToolsPlace::pinned),
            ) {
                places.insert(
                    placement::Kind::Tool,
                    started.provider().map(str::to_string),
                );
                moved = placement::tools_place_now()
                    .ok()
                    .and_then(|now| started.moved_to(&now))
                    .map(|refusal| format!(" The resume will fail: {refusal}."));
            }
            cost::name_places(&mut remaining, &plan, &places);
            remaining.summary.extend(moved);
            json!(remaining)
        }
        None => Value::Null,
    };
    let request = json!({
        "action": "experiment-resume",
        "experiment_id": id,
        "status": found.status,
        "error": found.error,
        "question": question(&found.plan),
        "plan_revision": found.plan_revision,
        "succeeded_calls": succeeded,
        "failed_calls": failed,
        "starts": format!(
            "The pilot, then the full run, again: the {succeeded} succeeded calls are kept and \
             every other call runs, each spending on its step's provider."
        ),
        "cost_estimate": cost_estimate,
    });
    let text = confirm::request_text(&request);
    if !confirm::confirmed("experiment-resume", &text, mode)? {
        return Ok(None);
    }
    let resumed = store.resume(id).map_err(refusal)?;
    super::execute::event(
        &store,
        id,
        "resumed",
        &format!("Resumed: {succeeded} succeeded calls are kept, {failed} failed calls run again"),
        json!({"phase": "resumed", "from_status": found.status, "succeeded_calls": succeeded,
               "failed_calls": failed}),
    );
    let _ = crate::notify_runs_changed();
    Ok(Some(json!({
        "format": 1,
        "experiment_id": id,
        "status": resumed.status,
        "route": route(id),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_resolve_under_the_folder_and_others_stay() {
        let plan = json!({
            "dataset": "data",
            "arms": [{"id": "a", "skill_dir": "skills/a"}, {"id": "b", "skill_dir": "/abs/b"},
                     {"id": "c", "skill_dir": "~/c"}, {"id": "d"}],
        });
        let resolved = resolve_paths(plan, Path::new("/exp"));
        assert_eq!(resolved["dataset"], "/exp/data");
        let dirs: Vec<&Value> = resolved["arms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arm| &arm["skill_dir"])
            .collect();
        assert_eq!(
            dirs,
            [
                &json!("/exp/skills/a"),
                &json!("/abs/b"),
                &json!("~/c"),
                &Value::Null
            ]
        );
    }

    /// A finished study that ranks steps: its card names the leader, read from only the ranked
    /// steps' calls, not the draft calls beside them.
    #[test]
    fn a_step_studys_card_names_its_leader() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("runs.db");
        let store = ExperimentStore::open(&path).unwrap();
        let judge = |name: &str, model: &str| {
            json!({"name": name, "type": "custom", "provider": "devin", "model": model,
                   "prompt": "Score {{draft.reply}}",
                   "schema": {"type": "object", "properties": {"closeness": {}}}})
        };
        let plan = json!({
            "question": "Which judge orders the ladder?", "dataset": "/data", "split": "tune",
            "pilot_items": 1, "arms": [{"id": "best"}, {"id": "mid"}, {"id": "worst"}],
            "steps": [{"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                      judge("j_a", "opus"), judge("j_b", "sonnet")],
            "primary_metric": "closeness",
            "compare": {"subject": "steps", "subjects": ["j_a", "j_b"],
                        "metric": "pairwise_order", "score_field": "closeness",
                        "against": {"kind": "known_order",
                                    "order": [["best"], ["mid"], ["worst"]]}},
        });
        let id = store.create(&new_id(), &plan).unwrap().experiment_id;
        store.start(&id, 1).unwrap();
        // j_b orders every item's ladder; j_a reverses mid and worst on i1.
        let scores = [("j_a", "i1", [5, 1, 3]), ("j_a", "i2", [5, 3, 1])]
            .into_iter()
            .chain([("j_b", "i1", [5, 3, 1]), ("j_b", "i2", [4, 2, 1])]);
        for (step, item, by_arm) in scores {
            for (arm, score) in ["best", "mid", "worst"].into_iter().zip(by_arm) {
                for (step, result) in [
                    (step, json!({"answer": {"closeness": score}})),
                    ("draft", json!({"answer": {"reply": "a draft"}})),
                ] {
                    let call = format!("{step}/{item}/{arm}");
                    let row = super::super::store::CallRow {
                        call_id: &call,
                        step,
                        item_id: item,
                        arm_id: Some(arm),
                    };
                    store.record_call(&id, &row, true, &result, 5).unwrap();
                }
            }
        }
        store.finish(&id, &json!({"comparison": {}})).unwrap();
        let listed = list(&path).unwrap();
        assert_eq!(listed["experiments"][0]["verdict"], "Best: sonnet 1.00");
    }

    #[test]
    fn the_timeline_counts_finished_calls_once_per_finish_time() {
        let calls = json!([
            {"status": "failed", "finished_at": null},
            {"status": "succeeded", "finished_at": "2026-12-04T00:00:01+00:00"},
            {"status": "failed", "finished_at": "2026-12-04T00:00:02+00:00"},
            {"status": "succeeded", "finished_at": "2026-12-04T00:00:02+00:00"},
        ]);
        assert_eq!(
            timeline(calls.as_array().unwrap()),
            [
                json!({"at": "2026-12-04T00:00:01+00:00", "succeeded": 1, "failed": 0}),
                json!({"at": "2026-12-04T00:00:02+00:00", "succeeded": 2, "failed": 1}),
            ]
        );
    }

    #[test]
    fn disagreements_rank_items_by_the_widest_judge_gap() {
        let rows = json!([
            {"item": "i1", "source": "slack", "arm": "base",
             "scores": [{"reasoning": 3.0}, {"reasoning": 3.0}]},
            {"item": "i1", "source": "slack", "arm": "b",
             "scores": [{"reasoning": 2.0}, {"reasoning": 3.0}]},
            {"item": "i2", "source": "github", "arm": "base",
             "scores": [{"reasoning": 1.0}, {"reasoning": 4.0}]},
            {"item": "i3", "source": "github", "arm": "base",
             "scores": [{"reasoning": 4.0}, {"reasoning": 4.0}]},
        ]);
        let found = disagreements(&rows, "reasoning");
        let ranked: Vec<(&Value, &Value)> =
            found.iter().map(|d| (&d["item"], &d["spread"])).collect();
        assert_eq!(
            ranked,
            [(&json!("i2"), &json!(3.0)), (&json!("i1"), &json!(1.0))]
        );
        assert_eq!(found[1]["scores"]["b"], json!([2.0, 3.0]));
    }

    #[test]
    fn item_scores_cover_every_item_and_arm() {
        let rows = json!([
            {"item": "i1", "source": "slack", "arm": "base",
             "scores": [{"reasoning": 3.0}, {"reasoning": 3.0}]},
            {"item": "i1", "source": "slack", "arm": "b",
             "scores": [{"reasoning": 2.0, "wording": 5.0}, {"reasoning": 3.0}]},
            {"item": "i2", "source": "github", "arm": "base",
             "scores": [{"reasoning": 1.0}, {"reasoning": 4.0}]},
            {"item": "i3", "source": "github", "arm": "base",
             "scores": [{"reasoning": 4.0}, {"reasoning": 4.0}]},
        ]);
        // i3's judges agreed, so disagreements leaves it out; item_scores keeps every item.
        assert_eq!(disagreements(&rows, "reasoning").len(), 2);
        assert_eq!(
            item_scores(&rows, "reasoning"),
            [
                json!({"item": "i1", "source": "slack",
                       "scores": {"base": [3.0, 3.0], "b": [2.0, 3.0]}}),
                json!({"item": "i2", "source": "github", "scores": {"base": [1.0, 4.0]}}),
                json!({"item": "i3", "source": "github", "scores": {"base": [4.0, 4.0]}}),
            ]
        );
    }
}
