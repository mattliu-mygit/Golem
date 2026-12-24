//! Running a claimed experiment to its end in the daemon:
//!
//! ```text
//! pin the plan, its skills, a copy of each arm's skill folder, its dataset's digest, and where
//!     its tool-using calls run (a resumed experiment checks the digest, that the copies are
//!     there, and that the config still places its tool-using calls there)
//! pilot: the first pilot_items items through every step and arm; any failed call fails the
//!        experiment before the full run (an unparsable answer, a schema mismatch, a provider
//!        error such as a spend cap, judge labels that don't match)
//! full run: the remaining items, step by step, up to MAX_CALLS calls at once
//! result: judged rows per item and arm, and the score; failed calls fail the experiment with
//!         the partial result kept
//! ```
//!
//! Every call is recorded in `experiment_calls` as it ends, and a call that succeeded before is
//! reused, never repeated, so an experiment a stopped or killed daemon left resumes where it was.
//! Tool-free calls go through the confined CLI judge client, so Devin keeps its deny-all
//! configuration and its sessions are deleted; a kind of call the eevee config places on a provider
//! runs each of its calls in an environment there (`placement`, through eevee). A step with
//! `"tools": true` runs each call in its own branch of a warm Smol machine from the sandbox
//! runtime's image (`vm`), whose digest the experiment pins; a draft's warm machine shares the
//! arm's skill folder as the experiment copied it at its start, and the warm machines are deleted
//! when the experiment's run ends. When the config places tool-using calls on a provider, each runs
//! through eevee in an environment of its own there instead (`vm::Sandbox::from_placement`), with
//! the Smol runtime ignored and no Smol image pinned.
//!
//! The experiment's events let a reader follow it: the pinned plan, the pilot and full run
//! starting and ending, each call's start, retries, and end (with its step, item, arm or judge,
//! provider, model, attempt, duration, and outcome), each tool-using call's machine, each judge's
//! labels, the score, and a cancel or a daemon stop. Each event's message is a short sentence and
//! its details hold the same facts under stable snake_case keys; every text is redacted.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use golem_eval::hillclimb::{ArmDiff, Clears, accepts, compare, verdict};
use golem_eval::judges::cli::{Activity, CliError, CliJudge, Provider};
use golem_eval::judges::inference::{JsonSchemaSpec, Message};
use serde_json::{Map, Value, json};

use super::dataset::{self, Item};
use super::plan::{Plan, Problem, Step, placeholders};
use super::snapshot::{self, Snapshots};
use super::store::{CallRow, ExperimentStore};
use super::vm::{self, Sandbox, VmError};
use super::{Checked, archive, cost, placement, prompts};
use crate::db::StoreError;
use crate::smol::runtime::SandboxRuntime;

/// The tool-free calls' clients, by kind of call and CLI name.
type Clients = BTreeMap<(placement::Kind, &'static str), CliJudge>;

/// Model calls an experiment runs at once.
const MAX_CALLS: usize = 4;
/// How many times a call asks again when its answer doesn't fit.
const MAX_VALIDATION_ATTEMPTS: u32 = 3;
/// The longest text an event's details keep, such as a call's error.
const DETAIL_TEXT_LIMIT: usize = 2000;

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

/// `value` with every text in it redacted as event messages are and cut to DETAIL_TEXT_LIMIT.
fn redacted(value: Value) -> Value {
    match value {
        Value::String(_) => match crate::text::event_text(&value, DETAIL_TEXT_LIMIT) {
            Ok(text) => Value::String(text),
            Err(_) => value,
        },
        Value::Array(items) => Value::Array(items.into_iter().map(redacted).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, item)| (key, redacted(item)))
                .collect(),
        ),
        other => other,
    }
}

/// Appends an activity event with its message and details redacted; a failure to record it
/// never affects the experiment.
pub(super) fn event(store: &ExperimentStore, id: &str, phase: &str, message: &str, detail: Value) {
    let message =
        crate::text::event_text(&json!(message), 500).unwrap_or_else(|_| phase.to_string());
    if let Err(error) = store.append_event(id, phase, &message, &redacted(detail)) {
        eprintln!("Experiment {id} activity could not be recorded: {error}");
    }
}

/// A model's accepted answer and what `ask`'s reader made of it.
type Asked<T> = (Map<String, Value>, T);

/// A call's result as recorded: with the usage its provider reported, when it reported any, the
/// thinking level its CLI was given, when it was given one, and the prompt the attempt kept for
/// the OpenTelemetry export, when it kept one.
fn recorded(mut result: Value, at: &Attempt) -> Value {
    let usage = at.usage.take();
    if !usage.is_empty() {
        result["usage"] = Value::Object(usage);
    }
    if let Some(effort) = at.effort.get() {
        result["effort"] = json!(effort);
    }
    if let Some(prompt) = at.prompt.take() {
        result["prompt"] = prompt;
    }
    result
}

/// Keeps `messages` as the attempt's prompt when the OpenTelemetry export sends prompts and
/// answers; otherwise prompts are never recorded.
fn keep_prompt(at: &Attempt, messages: &[Message]) {
    if crate::telemetry::exports_content() {
        let messages = messages
            .iter()
            .map(|message| json!({"role": message.role, "content": message.content}))
            .collect();
        *at.prompt.borrow_mut() = Some(Value::Array(messages));
    }
}

/// A duration in milliseconds as seconds for a message, such as `2.5s`.
fn seconds(duration_ms: i64) -> String {
    format!("{:.1}s", duration_ms as f64 / 1000.0)
}

/// Hands the experiments an earlier daemon claimed back to the queue; their pinned plan and
/// succeeded calls are kept, and the rest run again.
pub fn recover(store: &ExperimentStore) {
    let claimed = match store.list_claimed() {
        Ok(claimed) => claimed,
        Err(error) => {
            eprintln!("golem daemon: listing experiments: {error}");
            return;
        }
    };
    for (id, claim) in claimed {
        match store.release_claim(&id, &claim) {
            Ok(true) => eprintln!("golem daemon: resuming {id}"),
            Ok(false) => {}
            Err(error) => eprintln!("golem daemon: recovering {id}: {error}"),
        }
    }
}

/// Runs the claimed experiment `id` to its end, or fails it; a cancel or a daemon stop ends it
/// with an event saying which.
pub fn run(store: &ExperimentStore, id: &str, cancel: &AtomicBool) {
    let cancelled = || matches!(store.get(id), Ok(Some(found)) if found.status == "cancelled");
    let error = match execute(store, id, cancel) {
        Ok(()) => {
            ended(store, id);
            return;
        }
        Err(Stop::Cancelled) if cancelled() => {
            event(
                store,
                id,
                "stopped",
                "Stopped the experiment's calls: it was cancelled",
                json!({"phase": "cancelled"}),
            );
            ended(store, id);
            return;
        }
        Err(Stop::Cancelled) => {
            event(
                store,
                id,
                "paused",
                "The daemon stopped; the experiment resumes when a daemon starts again",
                json!({"phase": "paused"}),
            );
            return;
        }
        Err(Stop::Failed(error)) => error,
    };
    if cancelled() {
        ended(store, id);
        return;
    }
    eprintln!("Experiment {id} failed: {error}");
    event(
        store,
        id,
        "failed",
        &error,
        json!({"phase": "failed", "error": error}),
    );
    if let Err(conflict) = store.fail(id, &error, None) {
        eprintln!("Experiment {id} could not be failed: {conflict}");
    }
    ended(store, id);
}

/// What runs once an experiment has ended (done, failed, or cancelled; not paused): the
/// optional OpenTelemetry export, then the archive, whose failure leaves the loose transcripts
/// for the next daemon start to pack (archive_ended).
fn ended(store: &ExperimentStore, id: &str) {
    crate::telemetry::export_experiment(store, id);
    archive(store, id);
}

/// Packs every ended experiment that still has loose transcripts, as the daemon starts: one
/// cancelled while no daemon ran, or while it was paused, which never ran `ended`, and one whose
/// archive failed.
pub fn archive_ended(store: &ExperimentStore) {
    let experiments = match store.list() {
        Ok(experiments) => experiments,
        Err(error) => {
            eprintln!("golem daemon: listing experiments to archive: {error}");
            return;
        }
    };
    for experiment in experiments {
        let id = &experiment.experiment_id;
        if matches!(experiment.status.as_str(), "done" | "failed" | "cancelled")
            && super::actions::folder(id).join("transcripts").is_dir()
        {
            archive(store, id);
        }
    }
}

/// Packs the ended experiment `id`, with an event saying how that went.
fn archive(store: &ExperimentStore, id: &str) {
    match archive::write(store, &crate::state::state_dir(), id) {
        Ok(archived) => {
            let path = archived.path.display().to_string();
            event(
                store,
                id,
                "archived",
                &format!("Archived the experiment ({} bytes)", archived.bytes),
                json!({"path": path, "bytes": archived.bytes}),
            );
        }
        Err(error) => {
            eprintln!("Experiment {id} could not be archived: {error}");
            // A start that tries again and fails as the last try did adds no event, so a failure
            // that lasts, such as a deleted dataset, doesn't fill the events at each daemon start.
            let newest = store
                .events(id, 1)
                .ok()
                .and_then(|(events, _)| events.into_iter().next());
            if newest.is_some_and(|e| {
                e["phase"] == "archive_failed" && e["details"]["error"] == json!(error)
            }) {
                return;
            }
            event(
                store,
                id,
                "archive_failed",
                &format!("The archive couldn't be written: {error}"),
                json!({"error": error}),
            );
        }
    }
}

fn execute(store: &ExperimentStore, id: &str, cancel: &AtomicBool) -> Result<(), Stop> {
    let Some(experiment) = store.get(id)? else {
        return Ok(());
    };
    if !matches!(experiment.status.as_str(), "pilot" | "running") {
        return Ok(());
    }
    // The providers the config names for the plan's kinds of call, started before anything is
    // pinned and kept up until the run ends; the one config read the run makes. A plan that
    // doesn't parse places nothing, and pinning or resuming it reports why.
    let plan = match &experiment.pinned_plan {
        None => &experiment.plan,
        Some(pinned) => &pinned["plan"],
    };
    let placements = match Plan::parse(plan) {
        Ok(plan) => placement::placements(&plan).map_err(Stop::Failed)?,
        Err(_) => BTreeMap::new(),
    };
    let tools = placements.get(&placement::Kind::Tool);
    let (checked, runtime, snapshots) = match &experiment.pinned_plan {
        None => pin(store, id, &experiment.plan, tools)?,
        Some(pinned) => resume(id, pinned, tools)?,
    };
    if experiment.pinned_plan.is_some() {
        let (succeeded, failed) = store.call_counts(id)?;
        let mut details = pinned_details(&checked, runtime.as_ref(), &snapshots);
        details["succeeded_calls"] = json!(succeeded);
        details["failed_calls"] = json!(failed);
        event(
            store,
            id,
            "plan_resumed",
            &format!(
                "Resumed the pinned plan: {succeeded} succeeded calls are kept and the rest run"
            ),
            details,
        );
    }
    // Declared after `placements`, so the calls' environments are deleted while the provider is
    // up.
    let sandbox = match placements.get(&placement::Kind::Tool) {
        Some(placed) => Some(Sandbox::from_placement(
            placed,
            placed.labels(id, placement::Kind::Tool),
        )),
        None => runtime.as_ref().map(Sandbox::from_runtime),
    };
    // One client per kind of call and CLI: a kind placed on a provider runs its calls there.
    let mut clients: Clients = BTreeMap::new();
    for step in &checked.plan.steps {
        if step.tools {
            continue;
        }
        let kind = placement::Kind::of(step);
        if let Some(provider) = Provider::parse(&step.provider) {
            clients
                .entry((kind, provider.name()))
                .or_insert_with(|| match placements.get(&kind) {
                    Some(placed) => CliJudge::on(provider, placed.for_calls(id, kind)),
                    None => CliJudge::new(provider),
                });
        }
    }
    let work = Work {
        store,
        id,
        checked: &checked,
        clients: &clients,
        sandbox: sandbox.as_ref(),
        snapshots: &snapshots,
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

/// The sandbox runtime the plan's tool-using steps run in, none when it has none or they run on a
/// provider (`tools_placed`), which ignores it; a missing or unusable runtime, an image without a
/// step's agent, or a local image whose digest isn't the document's, fails the experiment. The
/// digest is checked here, before the first model call, rather than at each read of the plan.
fn sandbox_runtime(plan: &Plan, tools_placed: bool) -> Result<Option<SandboxRuntime>, Stop> {
    if tools_placed || !plan.steps.iter().any(|step| step.tools) {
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
    let runtime = configured.and_then(Result::ok);
    if let Some(runtime) = &runtime {
        runtime.verify_image().map_err(|error| {
            Stop::Failed(format!(
                "The sandbox runtime tool-using steps run in is unusable: {error}"
            ))
        })?;
    }
    Ok(runtime)
}

/// What a pinned experiment runs: its checked plan, the sandbox runtime its tool-using steps run
/// in, and the digests of its copies of the arms' skill folders.
type Pinned = (Checked, Option<SandboxRuntime>, Snapshots);

/// Checks the plan and pins it with its skills, a copy of each arm's skill folder, its dataset's
/// digest, and where its tool-using steps run: the digest of the Smol image, or the provider
/// `tools` places them on and its image.
fn pin(
    store: &ExperimentStore,
    id: &str,
    plan: &Value,
    tools: Option<&placement::Placement>,
) -> Result<Pinned, Stop> {
    let checked = super::check_placed(plan, Some(tools.is_some())).map_err(|problems| {
        Stop::Failed(format!("The plan has problems: {}", listed(&problems)))
    })?;
    let runtime = sandbox_runtime(&checked.plan, tools.is_some())?;
    let snapshots = snapshot::take(id, &checked.plan).map_err(Stop::Failed)?;
    let pinned = json!({
        "plan": plan,
        "skills": checked.skills,
        "skill_snapshots": snapshots,
        "dataset_sha256": checked.dataset.sha256,
        "sandbox_image_digest": runtime.as_ref().map(|found| found.image_digest.clone()),
        "tools_provider": tools.map(|placed| &placed.name),
        "tools_image": tools.map(|placed| &placed.image),
    });
    store.pin(id, &pinned)?;
    let exceptions = checked.plan.safeguards.exceptions.len();
    let without = if exceptions == 0 {
        String::new()
    } else {
        format!(", without {exceptions} safeguards")
    };
    event(
        store,
        id,
        "pinned",
        &format!(
            "Pinned the plan: {} items, {} arms, {} steps{without}",
            checked.dataset.items.len(),
            checked.plan.arms.len(),
            checked.plan.steps.len()
        ),
        pinned_details(&checked, runtime.as_ref(), &snapshots),
    );
    Ok((checked, runtime, snapshots))
}

/// What a pinned plan runs, as an event's details: its items, arms, steps, and judges, the
/// safeguards it runs without, and the digests of its dataset, skill folder copies, and sandbox
/// image.
fn pinned_details(
    checked: &Checked,
    runtime: Option<&SandboxRuntime>,
    snapshots: &Snapshots,
) -> Value {
    let plan = &checked.plan;
    let items = checked.dataset.items.len();
    let steps: Vec<Value> = plan
        .steps
        .iter()
        .map(|step| {
            json!({
                "name": step.name, "type": step.kind, "provider": step.provider,
                "model": step.model, "tools": step.tools, "judges": step.judges,
                "metrics": step.metrics,
            })
        })
        .collect();
    json!({
        "phase": "pilot",
        "items": items,
        "split": plan.split,
        "pilot_items": plan.pilot_items.min(items),
        "arms": plan.arms.iter().map(|arm| arm.id.as_str()).collect::<Vec<_>>(),
        "steps": steps,
        "judges": plan.judge().map_or(0, |step| step.judges.unwrap_or(1)),
        "blind_judging": !plan.exception("blind_judging"),
        "primary_metric": plan.primary_metric,
        "safeguard_exceptions": plan.safeguards.exceptions,
        "dataset_sha256": checked.dataset.sha256,
        "skill_snapshots": snapshots,
        "sandbox_image_digest": runtime.map(|found| found.image_digest.as_str()),
    })
}

/// The pinned plan and skills, with the dataset and the sandbox runtime loaded again, which
/// must still match, the copies of the arms' skill folders, which must still be there, and the
/// tool-using calls still placed where they started (`tools` now).
fn resume(id: &str, pinned: &Value, tools: Option<&placement::Placement>) -> Result<Pinned, Stop> {
    let plan = Plan::parse(&pinned["plan"]).map_err(|found| Stop::Failed(found.to_string()))?;
    let skills = serde_json::from_value(pinned["skills"].clone())
        .map_err(|error| Stop::Failed(format!("The pinned skills are unreadable: {error}")))?;
    let snapshots: Snapshots =
        serde_json::from_value(pinned["skill_snapshots"].clone()).unwrap_or_default();
    for arm in plan.arms.iter().filter(|arm| arm.skill_dir.is_some()) {
        let copy = snapshot::dir(id, &arm.id);
        if !snapshots.contains_key(&arm.id) || !copy.is_dir() {
            return Err(Stop::Failed(format!(
                "The copy of arm {}'s skill folder the experiment took at its start is missing \
                 from {}; start a new experiment",
                arm.id,
                copy.display()
            )));
        }
    }
    let dataset = dataset::load(&plan).map_err(|problems| {
        Stop::Failed(format!("The dataset has problems: {}", listed(&problems)))
    })?;
    if pinned["dataset_sha256"].as_str() != Some(dataset.sha256.as_str()) {
        return Err(Stop::Failed(
            "The dataset changed since the experiment started; start a new experiment".into(),
        ));
    }
    if let Some(moved) = placement::ToolsPlace::pinned(pinned)
        .and_then(|started| started.moved_to(&placement::ToolsPlace::now(tools)))
    {
        return Err(Stop::Failed(moved));
    }
    let runtime = sandbox_runtime(&plan, tools.is_some())?;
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
    Ok((checked, runtime, snapshots))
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

/// One attempt at a job: its number among the job's recorded attempts (1, then 2 after one
/// failed run resumed), whether it runs in the pilot or the full run, how many times it has
/// asked its model so far, the usage those tries reported, summed (`cost`), and the effort its
/// CLI was given, which the call records whether it succeeds or fails.
struct Attempt<'j, 'a> {
    job: &'j Job<'a>,
    number: i64,
    phase: &'static str,
    tries: Cell<u32>,
    usage: RefCell<Map<String, Value>>,
    prompt: RefCell<Option<Value>>,
    /// The thinking level the CLI was given (`Provider::effort_name`), such as `high`; none
    /// when its model name carries the level or no CLI ran.
    effort: Cell<Option<&'static str>>,
}

/// Where one attempt at a draft call saves each CLI run's ATIF transcript:
/// `transcripts/<step>/<item>/<arm>/a<attempt>-<run>.json` in the experiment's folder, `run`
/// counting the attempt's CLI runs across its tries and retries.
struct Transcripts {
    folder: PathBuf,
    attempt: i64,
    runs: AtomicU32,
    /// Why transcripts couldn't be written, for the call's events.
    unsaved: Mutex<Vec<String>>,
}

impl Transcripts {
    fn new(id: &str, at: &Attempt) -> Transcripts {
        Transcripts {
            folder: super::actions::folder(id)
                .join("transcripts")
                .join(&at.job.call_id),
            attempt: at.number,
            runs: AtomicU32::new(0),
            unsaved: Mutex::new(Vec::new()),
        }
    }

    /// A transcript that can't be written never fails the call. A name an earlier run left, as a
    /// call the daemon restarted during does, is skipped, so no run's transcript replaces
    /// another's.
    fn save(&self, atif: Value) {
        let path = loop {
            let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
            let path = self.folder.join(format!("a{}-{run}.json", self.attempt));
            if !path.exists() {
                break path;
            }
        };
        if let Err(error) = eevee_os::fs::write_atomic(&path, atif.to_string().as_bytes(), 0o600) {
            let why = format!("{}: {error}", path.display());
            self.unsaved.lock().unwrap().push(why);
        }
    }
}

struct Work<'a> {
    store: &'a ExperimentStore,
    id: &'a str,
    checked: &'a Checked,
    clients: &'a Clients,
    /// Where tool-using calls run; none when no step uses tools.
    sandbox: Option<&'a Sandbox>,
    /// The digests of the experiment's copies of the arms' skill folders, by arm.
    snapshots: &'a Snapshots,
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

    /// An event about one attempt at a call: its call ID, step, item, arm (or judge number,
    /// from 1), provider, model, attempt, and phase, and `extra`.
    fn call_event(&self, at: &Attempt, phase: &str, message: &str, extra: Value) {
        let job = at.job;
        let mut details = json!({
            "call_id": job.call_id,
            "step": job.step.name,
            "item": self.checked.dataset.items[job.item].id,
            "provider": job.step.provider,
            "model": job.step.model,
            "attempt": at.number,
            "phase": at.phase,
        });
        match job.arm {
            Some(arm) => details["arm"] = json!(arm),
            None => details["judge"] = json!(job.judge + 1),
        }
        if job.step.tools {
            details["tools"] = json!(true);
        }
        if let (Some(fields), Value::Object(extra)) = (details.as_object_mut(), extra) {
            fields.extend(extra);
        }
        self.event(phase, message, details);
    }

    /// Records each transcript the attempt couldn't write as a call event.
    fn report_unsaved(&self, at: &Attempt, transcripts: &Transcripts) {
        for why in transcripts.unsaved.lock().unwrap().drain(..) {
            let message = format!("{}: transcript not saved: {why}", at.job.call_id);
            self.call_event(at, "transcript_unsaved", &message, json!({}));
        }
    }

    /// Records that an attempt asks its model again, and why, unless it has no tries left.
    fn retried(&self, at: &Attempt, why: &str) {
        let tries = at.tries.get();
        if tries >= MAX_VALIDATION_ATTEMPTS {
            return;
        }
        self.call_event(
            at,
            "call_retried",
            &format!(
                "{} asks again after try {tries} of {MAX_VALIDATION_ATTEMPTS}: {why}",
                at.job.call_id
            ),
            json!({"tries": tries, "outcome": "retried", "error": why}),
        );
    }

    /// The calls the plan's steps make for `items`.
    fn calls_for(&self, items: Range<usize>) -> usize {
        self.plan()
            .steps
            .iter()
            .map(|step| self.jobs(step, items.clone()).len())
            .sum()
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
        let total = self.calls_for(0..items);
        let pilot_calls = self.calls_for(0..pilot);
        let progress =
            |phase: &str| json!({"phase": phase, "total_calls": total, "pilot_items": pilot});
        self.store.record_progress(self.id, &progress("pilot"))?;
        self.event(
            "pilot_started",
            &format!(
                "Pilot: {pilot} of {items} items through every step and arm, {pilot_calls} calls"
            ),
            json!({"phase": "pilot", "pilot_items": pilot, "items": items,
                   "calls": pilot_calls, "total_calls": total}),
        );
        let failures = self.run(0..pilot, "pilot")?;
        if let Some((call_id, error)) = failures.first() {
            let message =
                format!("The pilot failed, so the full run didn't start: {call_id}: {error}");
            self.event(
                "pilot_failed",
                &message,
                json!({"phase": "pilot", "failed_calls": failures.len(), "call_id": call_id,
                       "error": error}),
            );
            return Err(Stop::Failed(message));
        }
        self.event(
            "pilot_passed",
            &format!("Pilot passed: {pilot_calls} calls succeeded"),
            json!({"phase": "pilot", "calls": pilot_calls}),
        );
        if in_pilot {
            self.store.set_running(self.id)?;
        }
        self.store.record_progress(self.id, &progress("running"))?;
        self.event(
            "running",
            &format!(
                "Full run: {} more items, {} calls",
                items - pilot,
                total - pilot_calls
            ),
            json!({"phase": "running", "items": items - pilot, "calls": total - pilot_calls}),
        );
        let failures = self.run(pilot..items, "running")?;
        let result = self.result(total, failures.len());
        self.scored(&result);
        let Some((call_id, error)) = failures.first() else {
            self.store.finish(self.id, &result)?;
            self.event(
                "done",
                &format!("Done: {total} calls succeeded"),
                json!({"phase": "done", "total_calls": total, "succeeded": total, "failed": 0}),
            );
            return Ok(());
        };
        let message = format!(
            "{} of {total} calls failed; the first: {call_id}: {error}. Succeeded calls are kept, \
             so a resumed experiment reruns only the failed ones.",
            failures.len()
        );
        self.event(
            "failed",
            &message,
            json!({"phase": "failed", "total_calls": total, "failed_calls": failures.len(),
                   "call_id": call_id, "error": error}),
        );
        self.store.fail(self.id, &message, Some(&result))?;
        Ok(())
    }

    /// Records the score: each arm's difference from the base on the primary metric, with its
    /// interval and whether the accept rule takes it, and the verdict.
    fn scored(&self, result: &Value) {
        let comparison = &result["comparison"];
        let rows = result["rows"].as_array().map_or(0, Vec::len);
        let Some(verdict) = comparison["verdict"].as_str() else {
            self.event(
                "scored",
                &format!("Scored {rows} judged rows; no arm shares an item with the base"),
                json!({"phase": "scoring", "rows": rows, "metric": result["primary_metric"],
                       "base": result["base"]}),
            );
            return;
        };
        self.event(
            "scored",
            &format!("Scored {rows} judged rows: {verdict}"),
            json!({"phase": "scoring", "rows": rows, "metric": comparison["metric"],
                   "base": comparison["base"], "verdict": verdict,
                   "arms": comparison["arms"]}),
        );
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

    /// Runs every step for `items` (the pilot's or the full run's, as `phase` says), step after
    /// step, up to MAX_CALLS calls at once; the calls that failed, by call ID.
    fn run(&self, items: Range<usize>, phase: &'static str) -> Result<Vec<(String, String)>, Stop> {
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
                            match self.call(job, phase) {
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

    /// Runs one call, or reuses it when it succeeded before, and records how it ended, how long
    /// it took, and its events.
    fn call(&self, job: &Job, phase: &'static str) -> Result<(), CallError> {
        let stored = self
            .store
            .get_call(self.id, &job.call_id)
            .map_err(store_failure)?;
        let number = match stored {
            Some(found) if found.status == "succeeded" => {
                self.keep(&job.call_id, found.result);
                return Ok(());
            }
            Some(found) => found.attempt + 1,
            None => 1,
        };
        let at = Attempt {
            job,
            number,
            phase,
            tries: Cell::new(0),
            usage: RefCell::default(),
            prompt: RefCell::default(),
            effort: Cell::new(None),
        };
        let item = &self.checked.dataset.items[job.item];
        let row = CallRow {
            call_id: &job.call_id,
            step: &job.step.name,
            item_id: &item.id,
            arm_id: job.arm,
        };
        self.call_event(
            &at,
            "call_started",
            &format!("{} started (attempt {number})", job.call_id),
            json!({}),
        );
        let started = Instant::now();
        let outcome = if job.step.kind == "judge" {
            self.judge(&at, item)
        } else {
            self.answer(&at, item)
        };
        let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let took = seconds(duration_ms);
        let tries = at.tries.get();
        match outcome {
            Ok(result) => {
                let result = recorded(result, &at);
                self.store
                    .record_call(self.id, &row, true, &result, duration_ms)
                    .map_err(store_failure)?;
                let answer_chars = result["answer"].to_string().chars().count();
                self.call_event(
                    &at,
                    "call_succeeded",
                    &format!("{} succeeded in {took}", job.call_id),
                    json!({"outcome": "succeeded", "duration_ms": duration_ms, "tries": tries,
                           "answer_chars": answer_chars}),
                );
                if let Some(labels) = result.get("labels") {
                    self.labels_event(&at, labels);
                }
                self.keep(&job.call_id, result);
                Ok(())
            }
            Err(CallError::Cancelled) => {
                self.call_event(
                    &at,
                    "call_cancelled",
                    &format!("{} stopped after {took}", job.call_id),
                    json!({"outcome": "cancelled", "duration_ms": duration_ms, "tries": tries}),
                );
                Err(CallError::Cancelled)
            }
            Err(CallError::Failed(error)) => {
                self.store
                    .record_call(
                        self.id,
                        &row,
                        false,
                        &recorded(json!({"error": error}), &at),
                        duration_ms,
                    )
                    .map_err(store_failure)?;
                self.call_event(
                    &at,
                    "call_failed",
                    &format!("{} failed after {took}: {error}", job.call_id),
                    json!({"outcome": "failed", "duration_ms": duration_ms, "tries": tries,
                           "error": error}),
                );
                Err(CallError::Failed(error))
            }
        }
    }

    /// Records which arm a judge saw under each label, once it judged.
    fn labels_event(&self, at: &Attempt, labels: &Value) {
        let shown: Vec<String> = labels
            .as_object()
            .into_iter()
            .flatten()
            .map(|(label, arm)| format!("{label}={}", arm.as_str().unwrap_or_default()))
            .collect();
        self.call_event(
            at,
            "judge_labels",
            &format!("{} saw {}", at.job.call_id, shown.join(", ")),
            json!({"labels": labels, "blind": !self.plan().exception("blind_judging")}),
        );
    }

    /// A draft or custom step's answer for one item and arm.
    fn answer(&self, at: &Attempt, item: &Item) -> Result<Value, CallError> {
        let job = at.job;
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
            let answer = self.answer_in_machine(at, item, &rendered, &schema)?;
            return Ok(json!({"answer": answer}));
        }
        let messages = if step.kind == "draft" {
            let skill = self.checked.skills.get(arm).and_then(Option::as_deref);
            prompts::draft(skill, item, &rendered)
        } else {
            prompts::custom(&rendered)
        };
        keep_prompt(at, &messages);
        let spec = JsonSchemaSpec {
            name: format!("experiment_{}", step.name),
            schema: schema.clone(),
            examples: Vec::new(),
        };
        let (answer, ()) = self.ask(at, &messages, &spec, |answer| {
            prompts::check_fields(answer, &schema)
        })?;
        Ok(json!({"answer": answer}))
    }

    /// A tool-using call's answer: each attempt runs in a fresh Smol branch, and the call asks
    /// again, at most MAX_VALIDATION_ATTEMPTS times, while its /out/answer.json is missing or
    /// doesn't fit; a machine, agent, or provider failure ends the call at once. A draft's branch
    /// shares the experiment's copy of the arm's skill folder at /skill. Each machine's life is
    /// recorded as the call's events.
    fn answer_in_machine(
        &self,
        at: &Attempt,
        item: &Item,
        rendered: &str,
        schema: &Value,
    ) -> Result<Map<String, Value>, CallError> {
        let job = at.job;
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
            .find(|arm| Some(arm.id.as_str()) == job.arm && arm.skill_dir.is_some())
            .filter(|_| draft)
            .map(|arm| snapshot::dir(self.id, &arm.id));
        let prompt = prompts::tools(item, draft, rendered, skill_dir.is_some(), schema);
        keep_prompt(at, &[Message::new("user", &prompt)]);
        let cancelled = || self.cancel.load(Ordering::SeqCst);
        let log = |phase: &str, message: String, details: Value| {
            self.call_event(at, phase, &format!("{}: {message}", job.call_id), details);
        };
        let call = vm::Call {
            provider,
            model: &step.model,
            item,
            skill_dir: skill_dir.as_deref(),
            prompt: &prompt,
            cancelled: &cancelled,
            log: &log,
        };
        let transcripts = Transcripts::new(self.id, at);
        let mut reason = String::new();
        for tries in 1..=MAX_VALIDATION_ATTEMPTS {
            at.tries.set(tries);
            let (answer, transcript) = vm::run(sandbox, &call);
            if let Some(atif) = transcript.filter(|_| draft) {
                transcripts.save(atif);
                self.report_unsaved(at, &transcripts);
            }
            let why = match answer {
                Ok(answer) => match prompts::check_fields(&answer, schema) {
                    Ok(()) => return Ok(answer),
                    Err(why) => why,
                },
                Err(VmError::Unusable(why)) => why,
                Err(VmError::Failed(error)) => return Err(CallError::Failed(error)),
                Err(VmError::Cancelled) => return Err(CallError::Cancelled),
            };
            self.retried(at, &why);
            reason = why;
        }
        Err(CallError::Failed(format!(
            "{reason} (after {MAX_VALIDATION_ATTEMPTS} attempts)"
        )))
    }

    /// One judge's scores of every arm's draft of an item.
    fn judge(&self, at: &Attempt, item: &Item) -> Result<Value, CallError> {
        let job = at.job;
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
        keep_prompt(at, &messages);
        let spec = prompts::judge_schema(&labels, metrics);
        let (answer, scores) = self.ask(at, &messages, &spec, |answer| {
            prompts::read_judgment(answer, &shown, metrics)
        })?;
        let shown: Map<String, Value> = shown
            .into_iter()
            .map(|(label, arm)| (label, json!(arm)))
            .collect();
        Ok(json!({"answer": answer, "labels": shown, "scores": scores}))
    }

    /// Asks the step's model until `read` accepts the answer, at most MAX_VALIDATION_ATTEMPTS
    /// times, recording each retry; a provider error ends the call at once (the client already
    /// retried it, a CLI's transport failure or an execution provider's passing one alike). Adds
    /// the usage each try's answer reported to the attempt's.
    fn ask<T>(
        &self,
        at: &Attempt,
        messages: &[Message],
        spec: &JsonSchemaSpec,
        read: impl Fn(&Map<String, Value>) -> Result<T, String>,
    ) -> Result<Asked<T>, CallError> {
        let step = at.job.step;
        let kind = placement::Kind::of(step);
        let client =
            Provider::parse(&step.provider).and_then(|p| self.clients.get(&(kind, p.name())));
        let Some(client) = client else {
            return Err(CallError::Failed(format!(
                "no client for provider {}",
                step.provider
            )));
        };
        at.effort.set(client.provider.effort_name());
        let transcripts = Transcripts::new(self.id, at);
        let save = |atif: Value| transcripts.save(atif);
        let transcript = (step.kind == "draft").then_some(&save as Activity);
        let mut reason = String::new();
        for tries in 1..=MAX_VALIDATION_ATTEMPTS {
            at.tries.set(tries);
            let asked = client.chat_json(
                &step.model,
                messages,
                Some(spec),
                &|_: Value| {},
                transcript,
            );
            self.report_unsaved(at, &transcripts);
            let answer = match asked {
                Ok((answer, response)) => {
                    cost::add_usage(&mut at.usage.borrow_mut(), &response.usage);
                    answer
                }
                Err(CliError::Cancelled) => return Err(CallError::Cancelled),
                Err(error) => return Err(CallError::Failed(error.to_string())),
            };
            match read(&answer) {
                Ok(found) => return Ok((answer, found)),
                Err(why) => {
                    self.retried(at, &why);
                    reason = why;
                }
            }
        }
        Err(CallError::Failed(format!(
            "{reason} (after {MAX_VALIDATION_ATTEMPTS} attempts)"
        )))
    }

    /// The result: a row per item and arm with each judge's scores (the shared scorer's
    /// `JudgedAnswer`), the call counts, the safeguards the plan ran without, and the digests of
    /// the arms' skill folder copies.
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
            "skill_snapshots": self.snapshots,
        })
    }
}

/// Each arm compared with the base on `metric`, from the judged rows: the shared scorer's paired
/// bootstrap (4,000 resamples, fixed seed so a result repeats), its verdict text, and whether each
/// arm clears the accept rule (interval above zero). `None` when no arm shares an item with the
/// base.
pub(super) fn score(rows: &[Value], base: &str, metric: &str) -> Option<Value> {
    let answers = super::compare::judged_answers(rows);
    let comparison = compare(
        &answers,
        base,
        metric,
        super::compare::RESAMPLES,
        super::compare::SEED,
    );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transcript_that_cant_be_written_is_kept_as_a_reason_and_numbering_goes_on() {
        let folder = tempfile::tempdir().unwrap();
        let blocker = folder.path().join("transcripts");
        std::fs::write(&blocker, "a file where the folder should be").unwrap();
        let transcripts = Transcripts {
            folder: blocker.join("draft/i1/base"),
            attempt: 1,
            runs: AtomicU32::new(0),
            unsaved: Mutex::default(),
        };

        transcripts.save(json!({"schema_version": "ATIF-v1.7"}));
        transcripts.save(json!({"schema_version": "ATIF-v1.7"}));

        let unsaved = transcripts.unsaved.into_inner().unwrap();
        assert_eq!(unsaved.len(), 2, "{unsaved:?}");
        assert!(unsaved[1].contains("a1-2.json"), "{unsaved:?}");
    }

    #[test]
    fn a_run_after_a_restart_skips_the_names_its_earlier_runs_left() {
        let folder = tempfile::tempdir().unwrap();
        let calls = folder.path().join("draft/i1/base");
        std::fs::create_dir_all(&calls).unwrap();
        std::fs::write(calls.join("a1-1.json"), "{}").unwrap();
        let transcripts = Transcripts {
            folder: calls.clone(),
            attempt: 1,
            runs: AtomicU32::new(0),
            unsaved: Mutex::default(),
        };

        transcripts.save(json!({"schema_version": "ATIF-v1.7"}));

        assert_eq!(
            std::fs::read_to_string(calls.join("a1-1.json")).unwrap(),
            "{}"
        );
        assert!(calls.join("a1-2.json").exists());
    }
}
