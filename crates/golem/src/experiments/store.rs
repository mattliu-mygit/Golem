//! Experiments in the run database, beside the chats and under the same daemon lock:
//! `experiments` holds each plan and its lifecycle, `experiment_calls` one row per model call
//! (a succeeded call is never overwritten, so a resumed experiment reuses it), with how long its
//! last attempt took and when it finished, and `experiment_events` the newest activity, each
//! event a short message and its structured details.
//!
//! Lifecycle: draft (the plan may change, compare-and-swap on `plan_revision`) → pilot (the
//! daemon pins the plan and runs the pilot) → running → done, or failed or cancelled. The
//! daemon claims a waiting experiment through `stage_claim` (NULL = waiting).
//!
//! These tables share the run database's schema version (`db::SCHEMA_VERSION`):
//! change them only together with a bump there.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use golem_eval::canonical_json::dumps;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

use crate::db::{SORTED, StoreError, StoreResult, getrandom, now};

/// The events an experiment keeps, newest first.
pub(super) const EVENT_LIMIT: i64 = 10_000;
/// The newest past calls a cost estimate reads usage from.
const PAST_CALLS_READ: i64 = 2_000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS experiments (
    experiment_id TEXT PRIMARY KEY,
    status TEXT NOT NULL,
    created_at TEXT NOT NULL,
    plan TEXT NOT NULL,
    pinned_plan TEXT,
    plan_revision INTEGER NOT NULL,
    progress TEXT,
    result TEXT,
    error TEXT,
    stage_claim TEXT
);
CREATE TABLE IF NOT EXISTS experiment_calls (
    experiment_id TEXT NOT NULL,
    call_id TEXT NOT NULL,
    step TEXT NOT NULL,
    item_id TEXT NOT NULL,
    arm_id TEXT,
    status TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    result_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    duration_ms INTEGER,
    finished_at TEXT,
    PRIMARY KEY (experiment_id, call_id),
    FOREIGN KEY (experiment_id) REFERENCES experiments(experiment_id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS experiment_events (
    experiment_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    at TEXT NOT NULL,
    phase TEXT NOT NULL,
    message TEXT NOT NULL,
    details_json TEXT NOT NULL,
    PRIMARY KEY (experiment_id, sequence),
    FOREIGN KEY (experiment_id) REFERENCES experiments(experiment_id) ON DELETE CASCADE
);
";

/// One `experiments` row, with the JSON columns parsed.
#[allow(dead_code, reason = "stage_claim is read only by tests")]
#[derive(Debug, Clone)]
pub struct Experiment {
    pub experiment_id: String,
    pub status: String,
    pub created_at: String,
    pub plan: Value,
    pub pinned_plan: Option<Value>,
    pub plan_revision: i64,
    pub progress: Option<Value>,
    pub result: Option<Value>,
    pub error: Option<String>,
    pub stage_claim: Option<String>,
}

/// A stored call: `succeeded` or `failed`, its result (`{"error": ...}` when it failed), and how
/// many attempts recorded it.
#[derive(Debug, Clone)]
pub struct Call {
    pub status: String,
    pub result: Value,
    pub attempt: i64,
}

/// A succeeded call's step, item, arm (none for a judge call), recorded result, and how long its
/// succeeded attempt took.
#[derive(Debug, Clone)]
pub struct CallResult {
    pub step: String,
    pub item: String,
    pub arm: Option<String>,
    pub result: Value,
    pub duration_ms: Option<i64>,
}

/// A recorded call with its last attempt: its ID, step, item, arm (none for a judge call),
/// status, attempts, recorded result, how long that attempt took, and when it finished.
#[derive(Debug, Clone)]
pub struct FinishedCall {
    pub call_id: String,
    pub step: String,
    pub item: String,
    pub arm: Option<String>,
    pub status: String,
    pub attempt: i64,
    pub result: Value,
    pub duration_ms: Option<i64>,
    pub finished_at: Option<String>,
}

/// What identifies a call's row.
pub struct CallRow<'a> {
    pub call_id: &'a str,
    pub step: &'a str,
    pub item_id: &'a str,
    /// None for a judge call, which sees every arm.
    pub arm_id: Option<&'a str>,
}

fn row_to_experiment(row: &rusqlite::Row) -> rusqlite::Result<Experiment> {
    let json = |name: &str| -> rusqlite::Result<Option<Value>> {
        Ok(row
            .get::<_, Option<String>>(name)?
            .and_then(|text| serde_json::from_str(&text).ok()))
    };
    Ok(Experiment {
        experiment_id: row.get("experiment_id")?,
        status: row.get("status")?,
        created_at: row.get("created_at")?,
        plan: json("plan")?.unwrap_or_default(),
        pinned_plan: json("pinned_plan")?,
        plan_revision: row.get("plan_revision")?,
        progress: json("progress")?,
        result: json("result")?,
        error: row.get("error")?,
        stage_claim: row.get("stage_claim")?,
    })
}

fn object(value: &Value, what: &str) -> StoreResult<String> {
    if !value.is_object() {
        return Err(StoreError::Invalid(format!("{what} must be a JSON object")));
    }
    Ok(dumps(value, &SORTED))
}

pub struct ExperimentStore {
    connection: Mutex<Connection>,
}

impl ExperimentStore {
    /// Opens the run database's experiment tables, creating them when they are new;
    /// `db::prepare` first checks the database's schema version.
    pub fn open(path: &Path) -> StoreResult<ExperimentStore> {
        crate::db::prepare(path)?;
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_millis(5000))?;
        connection.execute_batch(SCHEMA)?;
        Ok(ExperimentStore {
            connection: Mutex::new(connection),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn row(connection: &Connection, id: &str) -> StoreResult<Experiment> {
        connection
            .query_row(
                "SELECT * FROM experiments WHERE experiment_id = ?",
                params![id],
                row_to_experiment,
            )
            .optional()?
            .ok_or_else(|| StoreError::Invalid(format!("Experiment {id} not found")))
    }

    /// Ok when `changed` one row; else a conflict naming the experiment's status now.
    fn moved(connection: &Connection, id: &str, changed: usize, to: &str) -> StoreResult<()> {
        if changed == 1 {
            return Ok(());
        }
        let found = Self::row(connection, id)?;
        Err(StoreError::Conflict(format!(
            "Experiment {id} can't become {to}; current status is {}",
            found.status
        )))
    }

    pub fn get(&self, id: &str) -> StoreResult<Option<Experiment>> {
        match Self::row(&self.lock(), id) {
            Ok(found) => Ok(Some(found)),
            Err(StoreError::Invalid(_)) => Ok(None),
            Err(other) => Err(other),
        }
    }

    /// Pins the plan, its skills, and its dataset's digest once, while the pilot hasn't.
    pub fn pin(&self, id: &str, pinned: &Value) -> StoreResult<()> {
        let encoded = object(pinned, "pinned plan")?;
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET pinned_plan = ? \
             WHERE experiment_id = ? AND status = 'pilot' AND pinned_plan IS NULL",
            params![encoded, id],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(format!(
                "Experiment {id} changed while pinning its plan"
            )));
        }
        Ok(())
    }

    /// The experiments waiting for the daemon (pilot or running, unclaimed), oldest first.
    pub fn list_waiting(&self) -> StoreResult<Vec<String>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT experiment_id FROM experiments WHERE status IN ('pilot', 'running') \
             AND stage_claim IS NULL ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The pilot or running experiments some daemon claimed, with its claim.
    pub fn list_claimed(&self) -> StoreResult<Vec<(String, String)>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT experiment_id, stage_claim FROM experiments \
             WHERE status IN ('pilot', 'running') AND stage_claim IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Claims a waiting experiment for daemon instance `claim`; false when another claim or a
    /// status change came first.
    pub fn claim(&self, id: &str, claim: &str) -> StoreResult<bool> {
        let changed = self.lock().execute(
            "UPDATE experiments SET stage_claim = ? WHERE experiment_id = ? \
             AND status IN ('pilot', 'running') AND stage_claim IS NULL",
            params![claim, id],
        )?;
        Ok(changed == 1)
    }

    /// Hands an experiment an earlier daemon claimed back to the queue.
    pub fn release_claim(&self, id: &str, claim: &str) -> StoreResult<bool> {
        let changed = self.lock().execute(
            "UPDATE experiments SET stage_claim = NULL WHERE experiment_id = ? \
             AND status IN ('pilot', 'running') AND stage_claim = ?",
            params![id, claim],
        )?;
        Ok(changed == 1)
    }

    /// Moves a pilot that passed to the full run.
    pub fn set_running(&self, id: &str) -> StoreResult<()> {
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET status = 'running' \
             WHERE experiment_id = ? AND status = 'pilot'",
            params![id],
        )?;
        Self::moved(&connection, id, changed, "running")
    }

    pub fn record_progress(&self, id: &str, progress: &Value) -> StoreResult<()> {
        let encoded = object(progress, "progress")?;
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET progress = ? \
             WHERE experiment_id = ? AND status IN ('pilot', 'running')",
            params![encoded, id],
        )?;
        Self::moved(&connection, id, changed, "running")
    }

    pub fn finish(&self, id: &str, result: &Value) -> StoreResult<()> {
        let encoded = object(result, "result")?;
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET status = 'done', result = ? \
             WHERE experiment_id = ? AND status IN ('pilot', 'running')",
            params![encoded, id],
        )?;
        Self::moved(&connection, id, changed, "done")
    }

    /// Fails a pilot or running experiment, keeping the partial result when there is one; a
    /// cancelled experiment stays cancelled.
    pub fn fail(&self, id: &str, error: &str, result: Option<&Value>) -> StoreResult<()> {
        if error.trim().is_empty() {
            return Err(StoreError::Invalid(
                "error must be a nonblank string".into(),
            ));
        }
        let encoded = result.map(|value| object(value, "result")).transpose()?;
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET status = 'failed', error = ?, result = ? \
             WHERE experiment_id = ? AND status IN ('pilot', 'running')",
            params![error, encoded, id],
        )?;
        Self::moved(&connection, id, changed, "failed")
    }

    /// The stored call, if any.
    pub fn get_call(&self, id: &str, call_id: &str) -> StoreResult<Option<Call>> {
        let connection = self.lock();
        let found = connection
            .query_row(
                "SELECT status, result_json, attempt FROM experiment_calls \
                 WHERE experiment_id = ? AND call_id = ?",
                params![id, call_id],
                |row| {
                    let text: String = row.get(1)?;
                    Ok(Call {
                        status: row.get(0)?,
                        result: serde_json::from_str(&text).unwrap_or_default(),
                        attempt: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(found)
    }

    /// Records how a call ended, counting its attempts, with how long this attempt took and when
    /// it finished; a succeeded call is never overwritten.
    pub fn record_call(
        &self,
        id: &str,
        row: &CallRow,
        succeeded: bool,
        result: &Value,
        duration_ms: i64,
    ) -> StoreResult<()> {
        let encoded = object(result, "call result")?;
        let status = if succeeded { "succeeded" } else { "failed" };
        let finished_at = now();
        self.lock().execute(
            "INSERT INTO experiment_calls (experiment_id, call_id, step, item_id, arm_id, status, \
             attempt, result_json, created_at, duration_ms, finished_at) \
             VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?) \
             ON CONFLICT (experiment_id, call_id) DO UPDATE SET status = excluded.status, \
             attempt = experiment_calls.attempt + 1, result_json = excluded.result_json, \
             duration_ms = excluded.duration_ms, finished_at = excluded.finished_at \
             WHERE experiment_calls.status != 'succeeded'",
            params![
                id,
                row.call_id,
                row.step,
                row.item_id,
                row.arm_id,
                status,
                encoded,
                finished_at,
                duration_ms,
                finished_at
            ],
        )?;
        Ok(())
    }

    /// Appends one event with the next sequence, keeping the newest `EVENT_LIMIT` and the cost
    /// estimate the start recorded.
    pub fn append_event(
        &self,
        id: &str,
        phase: &str,
        message: &str,
        details: &Value,
    ) -> StoreResult<()> {
        self.append_event_keeping(id, phase, message, details, EVENT_LIMIT)
    }

    /// `append_event`, keeping the newest `limit` events.
    fn append_event_keeping(
        &self,
        id: &str,
        phase: &str,
        message: &str,
        details: &Value,
        limit: i64,
    ) -> StoreResult<()> {
        let encoded = object(details, "event details")?;
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::row(&transaction, id)?;
        let sequence: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(sequence), 0) + 1 FROM experiment_events WHERE experiment_id = ?",
            params![id],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO experiment_events (experiment_id, sequence, at, phase, message, \
             details_json) VALUES (?, ?, ?, ?, ?, ?)",
            params![id, sequence, now(), phase, message, encoded],
        )?;
        transaction.execute(
            "DELETE FROM experiment_events WHERE experiment_id = ? AND sequence <= ? \
             AND phase != ?",
            params![id, sequence - limit, super::cost::ESTIMATE_EVENT],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

/// A new experiment ID, which names its folder before its row exists.
pub fn new_id() -> String {
    let mut bytes = [0u8; 4];
    getrandom(&mut bytes);
    format!("exp-{}", hex::encode(bytes))
}

/// The writes and reads the experiment plugin actions make.
impl ExperimentStore {
    /// A new draft `id` holding `plan` at revision 1.
    pub fn create(&self, id: &str, plan: &Value) -> StoreResult<Experiment> {
        let encoded = object(plan, "plan")?;
        let connection = self.lock();
        connection.execute(
            "INSERT INTO experiments (experiment_id, status, created_at, plan, plan_revision) \
             VALUES (?, 'draft', ?, ?, 1)",
            params![id, now(), encoded],
        )?;
        Self::row(&connection, id)
    }

    /// Every experiment, newest first.
    pub fn list(&self) -> StoreResult<Vec<Experiment>> {
        let connection = self.lock();
        let mut statement =
            connection.prepare("SELECT * FROM experiments ORDER BY created_at DESC, rowid DESC")?;
        let rows = statement.query_map([], row_to_experiment)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest `limit` events, oldest first, each with its details, and how many the
    /// experiment keeps.
    pub fn events(&self, id: &str, limit: i64) -> StoreResult<(Vec<Value>, i64)> {
        let connection = self.lock();
        let count: i64 = connection.query_row(
            "SELECT COUNT(*) FROM experiment_events WHERE experiment_id = ?",
            params![id],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare(
            "SELECT sequence, at, phase, message, details_json FROM experiment_events \
             WHERE experiment_id = ? ORDER BY sequence DESC LIMIT ?",
        )?;
        let rows = statement.query_map(params![id, limit], |row| {
            let details: Value = serde_json::from_str(&row.get::<_, String>(4)?)
                .ok()
                .filter(Value::is_object)
                .unwrap_or_else(|| serde_json::json!({}));
            Ok(serde_json::json!({
                "sequence": row.get::<_, i64>(0)?,
                "at": row.get::<_, String>(1)?,
                "phase": row.get::<_, String>(2)?,
                "message": row.get::<_, String>(3)?,
                "details": details,
            }))
        })?;
        let mut events = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        events.reverse();
        Ok((events, count))
    }

    /// Every recorded call in the order its last attempt finished: its ID, step, item, arm (none
    /// for a judge), status, attempts, and that attempt's duration and finish time.
    pub fn calls_detail(&self, id: &str) -> StoreResult<Vec<Value>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT call_id, step, item_id, arm_id, status, attempt, duration_ms, finished_at \
             FROM experiment_calls WHERE experiment_id = ? ORDER BY finished_at, call_id",
        )?;
        let rows = statement.query_map(params![id], |row| {
            Ok(serde_json::json!({
                "call_id": row.get::<_, String>(0)?,
                "step": row.get::<_, String>(1)?,
                "item": row.get::<_, String>(2)?,
                "arm": row.get::<_, Option<String>>(3)?,
                "status": row.get::<_, String>(4)?,
                "attempt": row.get::<_, i64>(5)?,
                "duration_ms": row.get::<_, Option<i64>>(6)?,
                "finished_at": row.get::<_, Option<String>>(7)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every recorded call, in call ID order.
    pub fn finished_calls(&self, id: &str) -> StoreResult<Vec<FinishedCall>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT call_id, step, item_id, arm_id, status, attempt, result_json, duration_ms, \
             finished_at FROM experiment_calls WHERE experiment_id = ? ORDER BY call_id",
        )?;
        let rows = statement.query_map(params![id], |row| {
            let text: String = row.get(6)?;
            Ok(FinishedCall {
                call_id: row.get(0)?,
                step: row.get(1)?,
                item: row.get(2)?,
                arm: row.get(3)?,
                status: row.get(4)?,
                attempt: row.get(5)?,
                result: serde_json::from_str(&text).unwrap_or_default(),
                duration_ms: row.get(7)?,
                finished_at: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many of the experiment's calls succeeded and how many failed.
    pub fn call_counts(&self, id: &str) -> StoreResult<(i64, i64)> {
        Ok(self.lock().query_row(
            "SELECT COALESCE(SUM(status = 'succeeded'), 0), COALESCE(SUM(status = 'failed'), 0) \
             FROM experiment_calls WHERE experiment_id = ?",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// The details of the experiment's oldest event in `phase`, if it has one.
    pub fn first_event_details(&self, id: &str, phase: &str) -> StoreResult<Option<Value>> {
        let found: Option<String> = self
            .lock()
            .query_row(
                "SELECT details_json FROM experiment_events WHERE experiment_id = ? \
                 AND phase = ? ORDER BY sequence LIMIT 1",
                params![id, phase],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// Each finished call's step and recorded result, which holds its usage when its provider
    /// reported one.
    pub fn call_results(&self, id: &str) -> StoreResult<Vec<(String, Value)>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT step, result_json FROM experiment_calls WHERE experiment_id = ? \
             ORDER BY finished_at, call_id",
        )?;
        let rows = statement.query_map(params![id], |row| {
            let text: String = row.get(1)?;
            Ok((row.get(0)?, serde_json::from_str(&text).unwrap_or_default()))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every succeeded call's result, which a result's leaderboard reads each step's scores
    /// from; with `steps`, only those steps' calls.
    pub fn succeeded_calls(
        &self,
        id: &str,
        steps: Option<&[String]>,
    ) -> StoreResult<Vec<CallResult>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT step, item_id, arm_id, result_json, duration_ms FROM experiment_calls \
             WHERE experiment_id = ?1 AND status = 'succeeded' \
             AND (?2 IS NULL OR step IN (SELECT value FROM json_each(?2))) ORDER BY call_id",
        )?;
        let steps = steps.map(|steps| serde_json::json!(steps).to_string());
        let rows = statement.query_map(params![id, steps], |row| {
            let text: String = row.get(3)?;
            Ok(CallResult {
                step: row.get(0)?,
                item: row.get(1)?,
                arm: row.get(2)?,
                result: serde_json::from_str(&text).unwrap_or_default(),
                duration_ms: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Output tokens per call by step type, from the newest `PAST_CALLS_READ` succeeded calls
    /// that recorded usage in experiments that ended. Only ended experiments count, so a running
    /// one doesn't change a start's estimate, and its fingerprint, while the user confirms.
    ///
    /// The calls' query carries each call's experiment id, not its plan, and each plan is read
    /// and parsed once: carrying the plan put a copy of it, up to tens of KB, in every row the
    /// query sorts.
    pub fn past_output_tokens(&self) -> StoreResult<super::cost::Past> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT c.experiment_id, c.step, json_extract(c.result_json, '$.usage.output_tokens') \
             FROM experiment_calls c JOIN experiments e USING (experiment_id) \
             WHERE e.status IN ('done', 'failed', 'cancelled') AND c.status = 'succeeded' \
             AND json_type(c.result_json, '$.usage.output_tokens') = 'integer' \
             ORDER BY c.finished_at DESC LIMIT ?",
        )?;
        let rows = statement
            .query_map(params![PAST_CALLS_READ], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // Each experiment's step names and types, from its plan, read once.
        let mut kinds: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut past = super::cost::Past::default();
        for (experiment, step, output) in rows {
            if !kinds.contains_key(&experiment) {
                let plan: Option<String> = connection
                    .query_row(
                        "SELECT plan FROM experiments WHERE experiment_id = ?",
                        params![experiment],
                        |row| row.get(0),
                    )
                    .optional()?;
                let plan: Value = plan
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .unwrap_or_default();
                let steps = (plan["steps"].as_array().into_iter().flatten())
                    .filter_map(|found| {
                        Some((
                            found["name"].as_str()?.into(),
                            found["type"].as_str()?.into(),
                        ))
                    })
                    .collect();
                kinds.insert(experiment.clone(), steps);
            }
            if let (Some(kind), Ok(output)) = (kinds[&experiment].get(&step), u64::try_from(output))
            {
                let kind = if kind == "judge" { "judge" } else { "draft" };
                past.0.entry(kind.into()).or_default().push(output);
            }
        }
        Ok(past)
    }

    /// Hands a failed or cancelled experiment back to the daemon as a pilot: its pinned plan
    /// and succeeded calls are kept, so only the calls that didn't succeed run again.
    pub fn resume(&self, id: &str) -> StoreResult<Experiment> {
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET status = 'pilot', stage_claim = NULL, error = NULL, \
             result = NULL WHERE experiment_id = ? AND status IN ('failed', 'cancelled')",
            params![id],
        )?;
        Self::moved(&connection, id, changed, "pilot")?;
        Self::row(&connection, id)
    }

    /// Why a draft-only write at `expected_revision` changed nothing.
    fn refusal(connection: &Connection, id: &str, expected_revision: i64) -> StoreError {
        match Self::row(connection, id) {
            Err(error) => error,
            Ok(found) if found.status != "draft" => StoreError::Conflict(format!(
                "Experiment {id} is {}; only a draft's plan can change",
                found.status
            )),
            Ok(found) => StoreError::Conflict(format!(
                "Experiment {id} plan revision conflict: expected {expected_revision}, current {}",
                found.plan_revision
            )),
        }
    }

    /// Replaces a draft's plan if it is still at `expected_revision`, bumping the revision.
    pub fn save_plan(
        &self,
        id: &str,
        plan: &Value,
        expected_revision: i64,
    ) -> StoreResult<Experiment> {
        let encoded = object(plan, "plan")?;
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET plan = ?, plan_revision = plan_revision + 1 \
             WHERE experiment_id = ? AND status = 'draft' AND plan_revision = ?",
            params![encoded, id, expected_revision],
        )?;
        if changed != 1 {
            return Err(Self::refusal(&connection, id, expected_revision));
        }
        Self::row(&connection, id)
    }

    /// Hands a draft still at `expected_revision` to the daemon: pilot, unclaimed. The daemon
    /// pins the plan before its first model call.
    pub fn start(&self, id: &str, expected_revision: i64) -> StoreResult<Experiment> {
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET status = 'pilot', stage_claim = NULL \
             WHERE experiment_id = ? AND status = 'draft' AND plan_revision = ?",
            params![id, expected_revision],
        )?;
        if changed != 1 {
            return Err(Self::refusal(&connection, id, expected_revision));
        }
        Self::row(&connection, id)
    }

    /// Cancels a draft, pilot, or running experiment; the daemon stops its calls.
    pub fn cancel(&self, id: &str) -> StoreResult<()> {
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE experiments SET status = 'cancelled' \
             WHERE experiment_id = ? AND status IN ('draft', 'pilot', 'running')",
            params![id],
        )?;
        Self::moved(&connection, id, changed, "cancelled")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> (tempfile::TempDir, ExperimentStore) {
        let folder = tempfile::tempdir().unwrap();
        let store = ExperimentStore::open(&folder.path().join("runs.db")).unwrap();
        (folder, store)
    }

    fn started(store: &ExperimentStore) -> String {
        let draft = store.create(&new_id(), &json!({"question": "q"})).unwrap();
        store.start(&draft.experiment_id, 1).unwrap();
        draft.experiment_id
    }

    fn count(store: &ExperimentStore, sql: &str, id: &str) -> i64 {
        store
            .lock()
            .query_row(sql, params![id], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn past_output_tokens_reads_ended_experiments_calls_by_their_steps_type() {
        let (_folder, store) = store();
        let plan = json!({"question": "q", "steps": [
            {"name": "draft", "type": "draft"}, {"name": "grade", "type": "judge"},
            {"name": "check", "type": "custom"}]});
        let usage = |output: Value| json!({"answer": {}, "usage": {"output_tokens": output}});
        let mut ids = Vec::new();
        for (status, outputs) in [("done", [10, 20, 30]), ("running", [40, 50, 60])] {
            let draft = store.create(&new_id(), &plan).unwrap();
            let id = draft.experiment_id;
            store.start(&id, 1).unwrap();
            for (step, output) in ["draft", "grade", "check"].into_iter().zip(outputs) {
                let call = format!("{step}/i1/base");
                let row = CallRow {
                    call_id: &call,
                    step,
                    item_id: "i1",
                    arm_id: Some("base"),
                };
                store
                    .record_call(&id, &row, true, &usage(json!(output)), 5)
                    .unwrap();
            }
            // Neither a call without usage, a failed call, nor a step the plan lacks counts.
            for (call, succeeded, result) in [
                ("draft/i2/base", true, json!({"answer": {}})),
                ("draft/i3/base", false, usage(json!(99))),
                ("gone/i1/base", true, usage(json!(99))),
            ] {
                let row = CallRow {
                    call_id: call,
                    step: call.split('/').next().unwrap(),
                    item_id: "i",
                    arm_id: None,
                };
                store.record_call(&id, &row, succeeded, &result, 5).unwrap();
            }
            if status == "done" {
                store.finish(&id, &json!({})).unwrap();
            }
            ids.push(id);
        }
        let past = store.past_output_tokens().unwrap();
        // The running experiment's calls don't count; a custom step counts as a draft.
        let mut drafts = past.0["draft"].clone();
        drafts.sort_unstable();
        assert_eq!(drafts, [10, 30]);
        assert_eq!(past.0["judge"], [20]);
        assert_eq!(past.0.len(), 2);
    }

    #[test]
    fn a_plan_round_trips_and_changes_only_at_its_revision_while_a_draft() {
        let (_folder, store) = store();
        let draft = store
            .create(&new_id(), &json!({"question": "q", "steps": [1, 2]}))
            .unwrap();
        assert!(draft.experiment_id.starts_with("exp-"));
        assert_eq!((draft.status.as_str(), draft.plan_revision), ("draft", 1));
        assert_eq!(draft.plan, json!({"question": "q", "steps": [1, 2]}));
        let id = draft.experiment_id;
        let saved = store.save_plan(&id, &json!({"question": "r"}), 1).unwrap();
        assert_eq!(
            (saved.plan["question"].clone(), saved.plan_revision),
            (json!("r"), 2)
        );
        let stale = store
            .save_plan(&id, &json!({"question": "s"}), 1)
            .unwrap_err();
        assert_eq!(
            stale,
            StoreError::Conflict(format!(
                "Experiment {id} plan revision conflict: expected 1, current 2"
            ))
        );
        assert!(matches!(store.start(&id, 1), Err(StoreError::Conflict(_))));
        let started = store.start(&id, 2).unwrap();
        assert_eq!(
            (started.status.as_str(), started.stage_claim),
            ("pilot", None)
        );
        let late = store
            .save_plan(&id, &json!({"question": "t"}), 2)
            .unwrap_err();
        assert_eq!(
            late,
            StoreError::Conflict(format!(
                "Experiment {id} is pilot; only a draft's plan can change"
            ))
        );
        assert!(matches!(
            store.create(&new_id(), &json!([])),
            Err(StoreError::Invalid(_))
        ));
        assert_eq!(store.get("exp-none").unwrap().map(|e| e.status), None);
    }

    #[test]
    fn the_plan_is_pinned_once_and_the_pilot_moves_to_running() {
        let (_folder, store) = store();
        let id = started(&store);
        store.pin(&id, &json!({"plan": {}})).unwrap();
        assert!(matches!(
            store.pin(&id, &json!({"plan": {}})),
            Err(StoreError::Conflict(_))
        ));
        store.set_running(&id).unwrap();
        let found = store.get(&id).unwrap().unwrap();
        assert_eq!(found.status, "running");
        assert_eq!(found.pinned_plan, Some(json!({"plan": {}})));
        store
            .record_progress(&id, &json!({"phase": "running"}))
            .unwrap();
        store.finish(&id, &json!({"rows": []})).unwrap();
        let found = store.get(&id).unwrap().unwrap();
        assert_eq!(
            (found.status.as_str(), found.result),
            ("done", Some(json!({"rows": []})))
        );
        assert_eq!(
            store.set_running(&id).unwrap_err(),
            StoreError::Conflict(format!(
                "Experiment {id} can't become running; current status is done"
            ))
        );
    }

    #[test]
    fn a_claim_is_taken_once_and_released_only_by_its_holder() {
        let (_folder, store) = store();
        let id = started(&store);
        assert_eq!(store.list_waiting().unwrap(), std::slice::from_ref(&id));
        assert!(store.claim(&id, "a").unwrap());
        assert!(!store.claim(&id, "b").unwrap());
        assert!(store.list_waiting().unwrap().is_empty());
        assert_eq!(
            store.list_claimed().unwrap(),
            [(id.clone(), "a".to_string())]
        );
        assert!(!store.release_claim(&id, "b").unwrap());
        assert!(store.release_claim(&id, "a").unwrap());
        assert!(store.claim(&id, "b").unwrap());
    }

    #[test]
    fn a_failed_call_counts_attempts_and_a_succeeded_one_is_never_overwritten() {
        let (_folder, store) = store();
        let id = started(&store);
        let row = CallRow {
            call_id: "draft/i1/base",
            step: "draft",
            item_id: "i1",
            arm_id: Some("base"),
        };
        store
            .record_call(&id, &row, false, &json!({"error": "boom"}), 10)
            .unwrap();
        store
            .record_call(&id, &row, false, &json!({"error": "boom"}), 20)
            .unwrap();
        store
            .record_call(&id, &row, true, &json!({"answer": {"reply": "x"}}), 30)
            .unwrap();
        store
            .record_call(&id, &row, false, &json!({"error": "late"}), 40)
            .unwrap();
        let call = store.get_call(&id, "draft/i1/base").unwrap().unwrap();
        assert_eq!(
            (call.status.as_str(), call.result, call.attempt),
            ("succeeded", json!({"answer": {"reply": "x"}}), 3)
        );
        let attempts = count(
            &store,
            "SELECT attempt FROM experiment_calls WHERE experiment_id = ?",
            &id,
        );
        assert_eq!(attempts, 3);
        assert!(store.get_call(&id, "draft/i2/base").unwrap().is_none());
        // The succeeded attempt's duration and finish time stay; the late failure changed none.
        let detail = store.calls_detail(&id).unwrap();
        assert_eq!(detail.len(), 1);
        assert_eq!(
            (
                &detail[0]["call_id"],
                &detail[0]["step"],
                &detail[0]["item"],
                &detail[0]["arm"],
                &detail[0]["status"],
                &detail[0]["attempt"],
                &detail[0]["duration_ms"],
            ),
            (
                &json!("draft/i1/base"),
                &json!("draft"),
                &json!("i1"),
                &json!("base"),
                &json!("succeeded"),
                &json!(3),
                &json!(30),
            )
        );
        assert!(detail[0]["finished_at"].is_string(), "{detail:?}");
    }

    #[test]
    fn a_failure_needs_a_reason_and_cannot_overwrite_a_cancellation() {
        let (_folder, store) = store();
        let id = started(&store);
        assert!(matches!(
            store.fail(&id, " ", None),
            Err(StoreError::Invalid(_))
        ));
        store.cancel(&id).unwrap();
        assert!(matches!(
            store.fail(&id, "boom", Some(&json!({"rows": []}))),
            Err(StoreError::Conflict(_))
        ));
        let found = store.get(&id).unwrap().unwrap();
        assert_eq!((found.status.as_str(), found.error), ("cancelled", None));
    }

    #[test]
    fn a_failed_experiment_resumes_as_a_pilot_keeping_its_calls_and_events() {
        let (_folder, store) = store();
        let id = started(&store);
        assert!(matches!(store.resume(&id), Err(StoreError::Conflict(_))));
        let row = |call_id: &'static str| CallRow {
            call_id,
            step: "draft",
            item_id: "i1",
            arm_id: Some("base"),
        };
        store
            .record_call(&id, &row("draft/i1/base"), true, &json!({"answer": {}}), 5)
            .unwrap();
        store
            .record_call(&id, &row("draft/i1/x"), false, &json!({"error": "boom"}), 5)
            .unwrap();
        assert_eq!(store.call_counts(&id).unwrap(), (1, 1));
        for phase in ["pilot_started", "failed", "resumed"] {
            store
                .append_event(&id, phase, phase, &json!({"step": phase}))
                .unwrap();
        }
        let (events, count) = store.events(&id, 2).unwrap();
        assert_eq!(count, 3);
        let phases: Vec<&Value> = events.iter().map(|e| &e["phase"]).collect();
        assert_eq!(phases, [&json!("failed"), &json!("resumed")]);
        assert_eq!(events[1]["details"], json!({"step": "resumed"}));
        store.fail(&id, "boom", Some(&json!({"rows": []}))).unwrap();
        let resumed = store.resume(&id).unwrap();
        assert_eq!(
            (resumed.status.as_str(), resumed.error, resumed.result),
            ("pilot", None, None)
        );
        assert_eq!(store.call_counts(&id).unwrap(), (1, 1));
        assert_eq!(store.list().unwrap()[0].experiment_id, id);
    }

    #[test]
    fn events_get_monotonic_sequences_and_keep_the_newest() {
        let (_folder, store) = store();
        let id = started(&store);
        // A small limit stands in for EVENT_LIMIT, which would take 10,000 writes to reach.
        let limit = 20;
        for index in 0..limit + 5 {
            store
                .append_event_keeping(
                    &id,
                    "call_failed",
                    &format!("call {index}"),
                    &json!({}),
                    limit,
                )
                .unwrap();
        }
        let low = count(
            &store,
            "SELECT MIN(sequence) FROM experiment_events WHERE experiment_id = ?",
            &id,
        );
        let total = count(
            &store,
            "SELECT COUNT(*) FROM experiment_events WHERE experiment_id = ?",
            &id,
        );
        assert_eq!((low, total), (6, limit));
    }

    #[test]
    fn a_database_another_schema_wrote_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("runs.db");
        let store = ExperimentStore::open(&path).unwrap();
        started(&store);
        drop(store);
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version = 12")
            .unwrap();
        assert!(matches!(
            ExperimentStore::open(&path),
            Err(StoreError::Database(_))
        ));
    }
}
