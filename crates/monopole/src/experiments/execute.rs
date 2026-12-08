//! Running a claimed experiment to its end in the daemon:
//!
//! ```text
//! pin the plan, its skills, and its dataset's digest (a resumed experiment checks the digest)
//! pilot: the first pilot_items items through every step and arm; any failed call fails the
//!        experiment before the full run (an unparsable answer, a schema mismatch, a provider
//!        error such as a spend cap, judge labels that don't match)
//! full run: the remaining items, step by step, up to MAX_CALLS calls at once
//! result: judged rows per item and arm, and the score; failed calls fail the experiment with
//!         the partial result kept
//! ```
//!
//! Every call is recorded in `experiment_calls` as it ends, and a call that succeeded before is
//! reused, never repeated, so an experiment a stopped or killed daemon left resumes where it
//! was. Tool-free calls go through the confined CLI judge client, so Devin keeps its deny-all
//! configuration and its sessions are deleted. A step with `"tools": true` runs each call in its
//! own Smol machine from the sandbox runtime's image (`vm`), whose digest the experiment pins.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use monopole_eval::hillclimb::{ArmDiff, Clears, JudgedAnswer, accepts, compare, verdict};
use monopole_eval::judges::cli::{CliError, CliJudge, Provider};
use monopole_eval::judges::inference::{JsonSchemaSpec, Message};
use serde_json::{Map, Value, json};

use super::dataset::{self, Item};
use super::plan::{Plan, Problem, Step, placeholders};
use super::store::{CallRow, ExperimentStore};
use super::vm::{self, Sandbox, VmError};
use super::{Checked, prompts};
use crate::challenges::runtime::SandboxRuntime;
use crate::runs::store::StoreError;

/// Model calls an experiment runs at once.
const MAX_CALLS: usize = 4;
/// How many times a call asks again when its answer doesn't fit.
const MAX_VALIDATION_ATTEMPTS: u32 = 3;

/// How an experiment stopped other than by finishing.
enum Stop {
    Cancelled,
    Failed(String),
}

impl From<StoreError> for Stop {
    fn from(error: StoreError) -> Self {
        Stop::Failed(error.to_string())
    }
}

/// How one call ended other than by success.
enum CallError {
    Cancelled,
    Failed(String),
}

fn store_failure(error: StoreError) -> CallError {
    CallError::Failed(error.to_string())
}

fn listed(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(Problem::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Appends an activity event with its message redacted; a failure to record it never affects
/// the experiment.
fn event(store: &ExperimentStore, id: &str, phase: &str, message: &str, details: Value) {
    let message =
        crate::runs::events::text(&json!(message), 500).unwrap_or_else(|_| phase.to_string());
    if let Err(error) = store.append_event(id, phase, &message, &details) {
        eprintln!("Experiment {id} activity could not be recorded: {error}");
    }
}

/// Hands the experiments an earlier daemon claimed back to the queue; their pinned plan and
/// succeeded calls are kept, and the rest run again.
pub fn recover(store: &ExperimentStore) {
    let claimed = match store.list_claimed() {
        Ok(claimed) => claimed,
        Err(error) => {
            eprintln!("monopole daemon: listing experiments: {error}");
            return;
        }
    };
    for (id, claim) in claimed {
        match store.release_claim(&id, &claim) {
            Ok(true) => eprintln!("monopole daemon: resuming {id}"),
            Ok(false) => {}
            Err(error) => eprintln!("monopole daemon: recovering {id}: {error}"),
        }
    }
}

/// Runs the claimed experiment `id` to its end, or fails it; a cancel ends it quietly.
pub fn run(store: &ExperimentStore, id: &str, cancel: &AtomicBool) {
    let Err(Stop::Failed(error)) = execute(store, id, cancel) else {
        return;
    };
    if matches!(store.get(id), Ok(Some(found)) if found.status == "cancelled") {
        return;
    }
    eprintln!("Experiment {id} failed: {error}");
    event(store, id, "failed", &error, json!({}));
    if let Err(conflict) = store.fail(id, &error, None) {
        eprintln!("Experiment {id} could not be failed: {conflict}");
    }
}

fn execute(store: &ExperimentStore, id: &str, cancel: &AtomicBool) -> Result<(), Stop> {
    let Some(experiment) = store.get(id)? else {
        return Ok(());
    };
    if !matches!(experiment.status.as_str(), "pilot" | "running") {
        return Ok(());
    }
    let (checked, runtime) = match &experiment.pinned_plan {
        None => pin(store, id, &experiment.plan)?,
        Some(pinned) => resume(pinned)?,
    };
    let sandbox = runtime.as_ref().map(Sandbox::from_runtime);
    let mut clients: BTreeMap<&'static str, CliJudge> = BTreeMap::new();
    for step in &checked.plan.steps {
        if step.tools {
            continue;
        }
        if let Some(provider) = Provider::parse(&step.provider) {
            clients
                .entry(provider.name())
                .or_insert_with(|| CliJudge::new(provider));
        }
    }
    let work = Work {
        store,
        id,
        checked: &checked,
        clients: &clients,
        sandbox: sandbox.as_ref(),
        cancel,
        results: Mutex::new(HashMap::new()),
    };
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // A cancel stops every client's calls at once.
        scope.spawn(|| {
            while !finished.load(Ordering::SeqCst) {
                if cancel.load(Ordering::SeqCst) {
                    for client in clients.values() {
                        client.cancel.store(true, Ordering::SeqCst);
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let outcome = work.execute(experiment.status == "pilot");
        finished.store(true, Ordering::SeqCst);
        outcome
    })
}

/// The sandbox runtime the plan's tool-using steps run in, none when it has none; a missing or
/// unusable runtime, or an image without a step's agent, fails the experiment.
fn sandbox_runtime(plan: &Plan) -> Result<Option<SandboxRuntime>, Stop> {
    if !plan.steps.iter().any(|step| step.tools) {
        return Ok(None);
    }
    let configured = vm::configured_runtime();
    let problems = vm::check_runtime(plan, configured.as_ref());
    if !problems.is_empty() {
        return Err(Stop::Failed(format!(
            "The plan has problems: {}",
            listed(&problems)
        )));
    }
    Ok(configured.and_then(Result::ok))
}

/// Checks the plan and pins it with its skills, its dataset's digest, and the digest of the
/// sandbox image its tool-using steps run in.
fn pin(
    store: &ExperimentStore,
    id: &str,
    plan: &Value,
) -> Result<(Checked, Option<SandboxRuntime>), Stop> {
    let checked = super::check(plan).map_err(|problems| {
        Stop::Failed(format!("The plan has problems: {}", listed(&problems)))
    })?;
    let runtime = sandbox_runtime(&checked.plan)?;
    let pinned = json!({
        "plan": plan,
        "skills": checked.skills,
        "dataset_sha256": checked.dataset.sha256,
        "sandbox_image_digest": runtime.as_ref().map(|found| found.image_digest.clone()),
    });
    store.pin(id, &pinned)?;
    event(
        store,
        id,
        "pinned",
        &format!(
            "Pinned the plan: {} items, {} arms, {} steps",
            checked.dataset.items.len(),
            checked.plan.arms.len(),
            checked.plan.steps.len()
        ),
        json!({}),
    );
    Ok((checked, runtime))
}

/// The pinned plan and skills, with the dataset and the sandbox runtime loaded again, which
/// must still match.
fn resume(pinned: &Value) -> Result<(Checked, Option<SandboxRuntime>), Stop> {
    let plan = Plan::parse(&pinned["plan"]).map_err(|found| Stop::Failed(found.to_string()))?;
    let skills = serde_json::from_value(pinned["skills"].clone())
        .map_err(|error| Stop::Failed(format!("The pinned skills are unreadable: {error}")))?;
    let dataset = dataset::load(&plan).map_err(|problems| {
        Stop::Failed(format!("The dataset has problems: {}", listed(&problems)))
    })?;
    if pinned["dataset_sha256"].as_str() != Some(dataset.sha256.as_str()) {
        return Err(Stop::Failed(
            "The dataset changed since the experiment started; start a new experiment".into(),
        ));
    }
    let runtime = sandbox_runtime(&plan)?;
    let digest = runtime.as_ref().map(|found| found.image_digest.as_str());
    if pinned["sandbox_image_digest"].as_str() != digest {
        return Err(Stop::Failed(
            "The sandbox image changed since the experiment started; start a new experiment".into(),
        ));
    }
    let checked = Checked {
        plan,
        dataset,
        skills,
    };
    Ok((checked, runtime))
}

/// One model call: a step on an item, for an arm (draft and custom steps) or as one of the
/// judges (the judge step).
struct Job<'a> {
    call_id: String,
    step: &'a Step,
    item: usize,
    arm: Option<&'a str>,
    judge: usize,
}

struct Work<'a> {
    store: &'a ExperimentStore,
    id: &'a str,
    checked: &'a Checked,
    clients: &'a BTreeMap<&'static str, CliJudge>,
    /// Where tool-using calls run; none when no step uses tools.
    sandbox: Option<&'a Sandbox>,
    cancel: &'a AtomicBool,
    /// Each succeeded call's result by call ID: `{"answer": ...}`, and for a judge also the
    /// labels it saw and each arm's scores.
    results: Mutex<HashMap<String, Value>>,
}

impl<'a> Work<'a> {
    fn plan(&self) -> &'a Plan {
        &self.checked.plan
    }

    fn event(&self, phase: &str, message: &str, details: Value) {
        event(self.store, self.id, phase, message, details);
    }

    fn result_of(&self, call_id: &str) -> Option<Value> {
        let results = self.results.lock().unwrap_or_else(|e| e.into_inner());
        results.get(call_id).cloned()
    }

    fn keep(&self, call_id: &str, result: Value) {
        let mut results = self.results.lock().unwrap_or_else(|e| e.into_inner());
        results.insert(call_id.to_string(), result);
    }

    fn execute(&self, in_pilot: bool) -> Result<(), Stop> {
        let items = self.checked.dataset.items.len();
        let pilot = self.plan().pilot_items.min(items);
        let total: usize = self
            .plan()
            .steps
            .iter()
            .map(|step| self.jobs(step, 0..items).len())
            .sum();
        let progress =
            |phase: &str| json!({"phase": phase, "total_calls": total, "pilot_items": pilot});
        self.store.record_progress(self.id, &progress("pilot"))?;
        self.event(
            "pilot_started",
            &format!("Pilot: {pilot} of {items} items through every step and arm"),
            json!({}),
        );
        let failures = self.run(0..pilot)?;
        if let Some((call_id, error)) = failures.first() {
            let message =
                format!("The pilot failed, so the full run didn't start: {call_id}: {error}");
            self.event(
                "pilot_failed",
                &message,
                json!({"failed_calls": failures.len()}),
            );
            return Err(Stop::Failed(message));
        }
        self.event("pilot_passed", "Pilot passed", json!({}));
        if in_pilot {
            self.store.set_running(self.id)?;
        }
        self.store.record_progress(self.id, &progress("running"))?;
        self.event(
            "running",
            &format!("Full run: {} more items", items - pilot),
            json!({}),
        );
        let failures = self.run(pilot..items)?;
        let result = self.result(total, failures.len());
        let Some((call_id, error)) = failures.first() else {
            self.store.finish(self.id, &result)?;
            self.event("done", &format!("Done: {total} calls succeeded"), json!({}));
            return Ok(());
        };
        let message = format!(
            "{} of {total} calls failed; the first: {call_id}: {error}. Succeeded calls are kept, \
             so a resumed experiment reruns only the failed ones.",
            failures.len()
        );
        self.event("failed", &message, json!({"failed_calls": failures.len()}));
        self.store.fail(self.id, &message, Some(&result))?;
        Ok(())
    }

    /// The calls `step` makes for `items`.
    fn jobs(&self, step: &'a Step, items: Range<usize>) -> Vec<Job<'a>> {
        let mut jobs = Vec::new();
        for item in items {
            let item_id = &self.checked.dataset.items[item].id;
            if step.kind == "judge" {
                for judge in 0..step.judges.unwrap_or(1) {
                    jobs.push(Job {
                        call_id: format!("{}/{item_id}/{}", step.name, judge + 1),
                        step,
                        item,
                        arm: None,
                        judge,
                    });
                }
            } else {
                for arm in &self.plan().arms {
                    jobs.push(Job {
                        call_id: format!("{}/{item_id}/{}", step.name, arm.id),
                        step,
                        item,
                        arm: Some(arm.id.as_str()),
                        judge: 0,
                    });
                }
            }
        }
        jobs
    }

    /// Runs every step for `items`, step after step, up to MAX_CALLS calls at once; the calls
    /// that failed, by call ID.
    fn run(&self, items: Range<usize>) -> Result<Vec<(String, String)>, Stop> {
        let mut failures = Vec::new();
        for step in &self.plan().steps {
            let jobs = self.jobs(step, items.clone());
            let next = AtomicUsize::new(0);
            let cancelled = AtomicBool::new(false);
            let failed = Mutex::new(Vec::new());
            std::thread::scope(|scope| {
                for _ in 0..MAX_CALLS.min(jobs.len()) {
                    scope.spawn(|| {
                        while let Some(job) = jobs.get(next.fetch_add(1, Ordering::SeqCst)) {
                            if self.cancel.load(Ordering::SeqCst) {
                                cancelled.store(true, Ordering::SeqCst);
                                return;
                            }
                            match self.call(job) {
                                Ok(()) => {}
                                Err(CallError::Cancelled) => {
                                    cancelled.store(true, Ordering::SeqCst);
                                    return;
                                }
                                Err(CallError::Failed(error)) => failed
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push((job.call_id.clone(), error)),
                            }
                        }
                    });
                }
            });
            if cancelled.load(Ordering::SeqCst) || self.cancel.load(Ordering::SeqCst) {
                return Err(Stop::Cancelled);
            }
            let mut failed = failed.into_inner().unwrap_or_else(|e| e.into_inner());
            failed.sort();
            failures.extend(failed);
        }
        Ok(failures)
    }

    /// Runs one call, or reuses it when it succeeded before, and records how it ended.
    fn call(&self, job: &Job) -> Result<(), CallError> {
        if let Some(found) = self
            .store
            .get_call(self.id, &job.call_id)
            .map_err(store_failure)?
            && found.status == "succeeded"
        {
            self.keep(&job.call_id, found.result);
            return Ok(());
        }
        let item = &self.checked.dataset.items[job.item];
        let row = CallRow {
            call_id: &job.call_id,
            step: &job.step.name,
            item_id: &item.id,
            arm_id: job.arm,
        };
        let outcome = if job.step.kind == "judge" {
            self.judge(job, item)
        } else {
            self.answer(job, item)
        };
        match outcome {
            Ok(result) => {
                self.store
                    .record_call(self.id, &row, true, &result)
                    .map_err(store_failure)?;
                self.keep(&job.call_id, result);
                Ok(())
            }
            Err(CallError::Cancelled) => Err(CallError::Cancelled),
            Err(CallError::Failed(error)) => {
                self.store
                    .record_call(self.id, &row, false, &json!({"error": error}))
                    .map_err(store_failure)?;
                self.event(
                    "call_failed",
                    &format!("{} failed: {error}", job.call_id),
                    json!({"call_id": job.call_id}),
                );
                Err(CallError::Failed(error))
            }
        }
    }

    /// A draft or custom step's answer for one item and arm.
    fn answer(&self, job: &Job, item: &Item) -> Result<Value, CallError> {
        let step = job.step;
        let arm = job.arm.unwrap_or_default();
        let template = step.template();
        for (source, _) in placeholders(template) {
            let needed = format!("{source}/{}/{arm}", item.id);
            if source != "item" && source != "answer" && self.result_of(&needed).is_none() {
                return Err(CallError::Failed(format!("needs {needed}, which failed")));
            }
        }
        let answer = self.checked.dataset.answers.get(&item.id);
        let rendered = prompts::render(template, &|source: &str, field: &str| match source {
            "item" => item.fields.get(field).cloned(),
            "answer" => answer.and_then(|answer| answer.get(field).cloned()),
            _ => self
                .result_of(&format!("{source}/{}/{arm}", item.id))
                .map(|result| result["answer"][field].clone()),
        });
        let schema = step.answer_schema();
        if step.tools {
            let answer = self.answer_in_machine(job, item, &rendered, &schema)?;
            return Ok(json!({"answer": answer}));
        }
        let messages = if step.kind == "draft" {
            let skill = self.checked.skills.get(arm).and_then(Option::as_deref);
            prompts::draft(skill, item, &rendered)
        } else {
            prompts::custom(&rendered)
        };
        let spec = JsonSchemaSpec {
            name: format!("experiment_{}", step.name),
            schema: schema.clone(),
            examples: Vec::new(),
        };
        let (answer, ()) = self.ask(step, &messages, &spec, |answer| {
            prompts::check_fields(answer, &schema)
        })?;
        Ok(json!({"answer": answer}))
    }

    /// A tool-using call's answer: each attempt runs in a fresh Smol machine, and the call asks
    /// again, at most MAX_VALIDATION_ATTEMPTS times, while its /out/answer.json is missing or
    /// doesn't fit; a machine, agent, or provider failure ends the call at once. A draft's machine
    /// shares the arm's skill folder at /skill.
    fn answer_in_machine(
        &self,
        job: &Job,
        item: &Item,
        rendered: &str,
        schema: &Value,
    ) -> Result<Map<String, Value>, CallError> {
        let step = job.step;
        let (Some(sandbox), Some(provider)) = (self.sandbox, Provider::parse(&step.provider))
        else {
            return Err(CallError::Failed(format!(
                "step {} uses tools, but no sandbox runtime is loaded",
                step.name
            )));
        };
        let draft = step.kind == "draft";
        let skill_dir = self
            .plan()
            .arms
            .iter()
            .find(|arm| Some(arm.id.as_str()) == job.arm)
            .and_then(|arm| arm.skill_dir.as_deref())
            .filter(|_| draft)
            .map(crate::state::expand_user);
        let prompt = prompts::tools(item, draft, rendered, skill_dir.is_some(), schema);
        let cancelled = || self.cancel.load(Ordering::SeqCst);
        let call = vm::Call {
            provider,
            model: &step.model,
            item,
            skill_dir: skill_dir.as_deref(),
            prompt: &prompt,
            cancelled: &cancelled,
        };
        let mut reason = String::new();
        for _ in 0..MAX_VALIDATION_ATTEMPTS {
            match vm::run(sandbox, &call) {
                Ok(answer) => match prompts::check_fields(&answer, schema) {
                    Ok(()) => return Ok(answer),
                    Err(why) => reason = why,
                },
                Err(VmError::Unusable(why)) => reason = why,
                Err(VmError::Failed(error)) => return Err(CallError::Failed(error)),
                Err(VmError::Cancelled) => return Err(CallError::Cancelled),
            }
        }
        Err(CallError::Failed(format!(
            "{reason} (after {MAX_VALIDATION_ATTEMPTS} attempts)"
        )))
    }

    /// One judge's scores of every arm's draft of an item.
    fn judge(&self, job: &Job, item: &Item) -> Result<Value, CallError> {
        let plan = self.plan();
        let draft = plan.draft().map_or("", |step| step.name.as_str());
        let arms: Vec<String> = plan.arms.iter().map(|arm| arm.id.clone()).collect();
        let blind = !plan.exception("blind_judging");
        let shown = prompts::labels(&arms, job.item, job.judge, blind);
        let mut answers = Vec::new();
        for (label, arm) in &shown {
            let needed = format!("{draft}/{}/{arm}", item.id);
            let Some(result) = self.result_of(&needed) else {
                return Err(CallError::Failed(format!("needs {needed}, which failed")));
            };
            answers.push((label.clone(), prompts::display(&result["answer"])));
        }
        let metrics = &job.step.metrics;
        let labels: Vec<String> = shown.iter().map(|(label, _)| label.clone()).collect();
        let real = self
            .checked
            .dataset
            .answers
            .get(&item.id)
            .and_then(|answer| answer.get("real"))
            .cloned()
            .unwrap_or_default();
        let messages = prompts::judge(item, &real, &answers, metrics, blind);
        let spec = prompts::judge_schema(&labels, metrics);
        let (answer, scores) = self.ask(job.step, &messages, &spec, |answer| {
            prompts::read_judgment(answer, &shown, metrics)
        })?;
        let shown: Map<String, Value> = shown
            .into_iter()
            .map(|(label, arm)| (label, json!(arm)))
            .collect();
        Ok(json!({"answer": answer, "labels": shown, "scores": scores}))
    }

    /// Asks the step's model until `read` accepts the answer, at most MAX_VALIDATION_ATTEMPTS
    /// times; a provider error ends the call at once (the client already retried it).
    fn ask<T>(
        &self,
        step: &Step,
        messages: &[Message],
        spec: &JsonSchemaSpec,
        read: impl Fn(&Map<String, Value>) -> Result<T, String>,
    ) -> Result<(Map<String, Value>, T), CallError> {
        let client = Provider::parse(&step.provider).and_then(|p| self.clients.get(p.name()));
        let Some(client) = client else {
            return Err(CallError::Failed(format!(
                "no client for provider {}",
                step.provider
            )));
        };
        let mut reason = String::new();
        for _ in 0..MAX_VALIDATION_ATTEMPTS {
            let answer = match client.chat_json(&step.model, messages, Some(spec), &|_: Value| {}) {
                Ok((answer, _)) => answer,
                Err(CliError::Cancelled) => return Err(CallError::Cancelled),
                Err(error) => return Err(CallError::Failed(error.to_string())),
            };
            match read(&answer) {
                Ok(found) => return Ok((answer, found)),
                Err(why) => reason = why,
            }
        }
        Err(CallError::Failed(format!(
            "{reason} (after {MAX_VALIDATION_ATTEMPTS} attempts)"
        )))
    }

    /// The result: a row per item and arm with each judge's scores (the shared scorer's
    /// `JudgedAnswer`), the call counts, and the safeguards the plan ran without.
    fn result(&self, total: usize, failed: usize) -> Value {
        let plan = self.plan();
        let (judge, judges) = plan.judge().map_or(("", 0), |step| {
            (step.name.as_str(), step.judges.unwrap_or(1))
        });
        let mut rows = Vec::new();
        for item in &self.checked.dataset.items {
            for arm in &plan.arms {
                let scores: Vec<Value> = (1..=judges)
                    .filter_map(|n| self.result_of(&format!("{judge}/{}/{n}", item.id)))
                    .map(|result| result["scores"][arm.id.as_str()].clone())
                    .filter(Value::is_object)
                    .collect();
                if !scores.is_empty() {
                    rows.push(json!({
                        "item": item.id, "source": item.source, "arm": arm.id, "scores": scores,
                    }));
                }
            }
        }
        let base = plan.arms.first().map_or("", |arm| arm.id.as_str());
        json!({
            "base": base,
            "primary_metric": plan.primary_metric,
            "comparison": score(&rows, base, &plan.primary_metric),
            "rows": rows,
            "calls": {"total": total, "succeeded": total - failed, "failed": failed},
            "ran_without": plan.safeguards.exceptions,
        })
    }
}

/// Each arm compared with the base on `metric`, from the judged rows: the shared scorer's paired
/// bootstrap (4,000 resamples, fixed seed so a result repeats), its verdict text, and whether each
/// arm clears the accept rule (interval above zero). `None` when no arm shares an item with the
/// base.
fn score(rows: &[Value], base: &str, metric: &str) -> Option<Value> {
    let answers: Vec<JudgedAnswer> = rows
        .iter()
        .map(|row| JudgedAnswer {
            item: row["item"].as_str().unwrap_or_default().to_string(),
            source: row["source"].as_str().unwrap_or_default().to_string(),
            arm: row["arm"].as_str().unwrap_or_default().to_string(),
            scores: row["scores"]
                .as_array()
                .map(|judges| {
                    judges
                        .iter()
                        .map(|judge| {
                            judge
                                .as_object()
                                .map(|m| {
                                    m.iter()
                                        .filter_map(|(k, v)| v.as_f64().map(|v| (k.clone(), v)))
                                        .collect()
                                })
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect();
    let comparison = compare(&answers, base, metric, 4000, 0);
    if comparison.arms.is_empty() {
        return None;
    }
    let arm = |d: &ArmDiff| {
        json!({
            "arm": d.arm, "n": d.n, "mean": d.mean, "delta": d.delta, "lo": d.lo, "hi": d.hi,
            "clears": match d.clears { Clears::Up => "up", Clears::Down => "down", Clears::None => "none" },
            "accepted": accepts(d, 0.0),
        })
    };
    Some(json!({
        "metric": comparison.metric,
        "base": comparison.base,
        "verdict": verdict(&comparison),
        "arms": comparison.arms.iter().map(arm).collect::<Vec<_>>(),
        "by_source": comparison.by_source.iter().map(|(source, arms)| json!({
            "source": source, "arms": arms.iter().map(arm).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    }))
}
