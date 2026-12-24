//! Experiments end to end: the daemon runs a two-arm, three-item experiment, its pilot first,
//! through a stand-in `devin` CLI; a pilot failure stops it before the full run, a killed daemon's
//! successor resumes it without repeating succeeded calls, a failed call is recorded as failed,
//! and a cancel stops a call in flight. Experiments are written straight into the run database,
//! as the run tests write runs.

mod common;

use eevee_os::spawn::Spawn;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use common::Plugin;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stand-in for `devin -p` that answers by what the prompt holds, in the manner of
/// `crates/eval/tests/fixtures/fake-judge-cli` but keyed by content rather than call order,
/// since calls run concurrently and across daemons. A judge prompt ("Real answer:") gets scores
/// for labels A and B; a draft gets a reply naming its item and arm (the SITUATION-<item> and
/// SKILL-<arm> markers the test writes). Each call appends "<kind> <item> <arm>" to calls.log
/// beside it. Files beside it change a call: fail-<key> fails it, gate-<key> holds it (after
/// writing inflight-<key>) until the gate is removed, badlabels-<key> answers labels A and C;
/// <key> is draft-<item>-<arm> or judge-<item>-all. It reads the prompt with shell builtins rather
/// than grep, since every process it starts slows a loaded machine's tests.
const FAKE_DEVIN: &str = r#"#!/bin/sh
case "$1" in
  --version) echo 'devin 3000.11.234 (0a1b2c3)'; exit 0 ;;
  rm) exit 0 ;;
  list) echo '[]'; exit 0 ;;
esac
dir=${0%/*}
prev=""
for arg in "$@"; do
  case "$prev" in
    --prompt-file) prompt="$arg" ;;
    --export) printf '{"schema_version": "ATIF-v1.7", "session_id": "session", "steps": []}' >"$arg" ;;
  esac
  prev="$arg"
done
text=$(cat "$prompt")
item=${text#*SITUATION-}
item=${item%%[!a-z0-9]*}
case "$text" in
  *'Real answer:'*) kind=judge; arm=all ;;
  *) kind=draft; arm=${text#*SKILL-}; arm=${arm%%[!a-z]*} ;;
esac
key="$kind-$item-$arm"
echo "$kind $item $arm" >>"$dir/calls.log"
if [ -f "$dir/gate-$key" ]; then
  : >"$dir/inflight-$key"
  while [ -f "$dir/gate-$key" ]; do sleep 0.1; done
fi
if [ -f "$dir/fail-$key" ]; then
  echo "boom" >&2
  exit 1
fi
if [ "$kind" = judge ]; then
  if [ -f "$dir/badlabels-$key" ]; then
    echo '{"A": {"reasoning": 3}, "C": {"reasoning": 4}}'
  else
    echo '{"A": {"reasoning": 3}, "B": {"reasoning": 4}}'
  fi
else
  printf '{"reply": "draft for %s %s"}\n' "$item" "$arm"
fi
"#;

/// A stand-in for `claude -p --output-format json` that drafts like FAKE_DEVIN, the skill in its
/// `--system-prompt=` and the situation on stdin, and answers in Claude's envelope with the usage
/// and cost Claude reports; with unfit-draft-<item>-<arm> beside it, the answer lacks `reply`.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
[ "$1" = --version ] && echo '2.1.314 (Claude Code)' && exit 0
dir=${0%/*}
system=""
for arg in "$@"; do
  case "$arg" in --system-prompt=*) system="${arg#--system-prompt=}" ;; esac
done
user=$(cat)
item=${user#*SITUATION-}
item=${item%%[!a-z0-9]*}
arm=${system#*SKILL-}
arm=${arm%%[!a-z]*}
echo "draft $item $arm" >>"$dir/calls.log"
if [ -f "$dir/unfit-draft-$item-$arm" ]; then
  printf '{"type": "result", "structured_output": {"draft": "no reply"}, "total_cost_usd": 0.0025, "usage": {"input_tokens": 100, "cache_read_input_tokens": 20, "output_tokens": 40}}\n'
  exit 0
fi
printf '{"type": "result", "structured_output": {"reply": "draft for %s %s"}, "total_cost_usd": 0.0025, "usage": {"input_tokens": 100, "cache_read_input_tokens": 20, "output_tokens": 40}}\n' "$item" "$arm"
"#;

const ID: &str = "exp-test";

struct World {
    plugin: Plugin,
    path: String,
    bin: PathBuf,
    /// Daemons this test started, stopped when it ends even by a failed assertion.
    daemons: std::cell::RefCell<Vec<u32>>,
}

impl Drop for World {
    fn drop(&mut self) {
        for pid in self.daemons.borrow().iter() {
            // SAFETY: signals a daemon this test started; one already stopped ignores it.
            unsafe { libc::kill(*pid as i32, libc::SIGKILL) };
        }
    }
}

fn write(path: PathBuf, value: &Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, value.to_string()).unwrap();
}

impl World {
    /// Items i1 to i3 in a fixed tune split, and the base and labeled arms' skills.
    fn new() -> World {
        let plugin = Plugin::bare();
        let root = plugin.folder.path().to_path_buf();
        for arm in ["base", "labeled"] {
            let skill = root.join("skills").join(arm);
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                format!("SKILL-{arm}: write plainly.\n"),
            )
            .unwrap();
        }
        for n in 1..=3 {
            write(
                root.join(format!("data/items/i{n}.json")),
                &json!({"id": format!("i{n}"), "source": "slack",
                        "at": format!("2026-11-0{n}T12:00:00Z"),
                        "situation": format!("SITUATION-i{n}: should we ship?")}),
            );
            write(
                root.join(format!("data/answers/i{n}.json")),
                &json!({"id": format!("i{n}"), "real": format!("The real reply {n}")}),
            );
        }
        let lists = r#"{"dev":[],"test":[],"tune":["i1","i2","i3"]}"#;
        let mut split: Value = serde_json::from_str(lists).unwrap();
        split["sha256"] = json!(hex::encode(Sha256::digest(lists.as_bytes())));
        split["fixed_at"] = json!("2026-12-01T00:00:00Z");
        write(root.join("data/split.json"), &split);
        let path = common::fake_bin(&root, &[("devin", FAKE_DEVIN), ("claude", FAKE_CLAUDE)]);
        World {
            plugin,
            path,
            bin: root.join("bin"),
            daemons: Default::default(),
        }
    }

    fn plan(&self) -> Value {
        let root = self.plugin.folder.path();
        let skill = |arm: &str| root.join("skills").join(arm).display().to_string();
        json!({
            "question": "Do labeled examples help?",
            "dataset": root.join("data").display().to_string(),
            "split": "tune",
            "arms": [{"id": "base", "skill_dir": skill("base")},
                     {"id": "labeled", "skill_dir": skill("labeled")}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 2, "metrics": ["reasoning"]},
            ],
            "primary_metric": "reasoning",
            "pilot_items": 1,
        })
    }

    fn daemon(&self) -> Child {
        self.daemon_with(&[])
    }

    /// `daemon` with more environment variables.
    fn daemon_with(&self, env: &[(&str, &str)]) -> Child {
        let mut env = env.to_vec();
        env.push(("PATH", self.path.as_str()));
        let child = self
            .plugin
            .command(&["daemon"], &env)
            .stderr(std::process::Stdio::null())
            .spawn_locked()
            .unwrap();
        self.daemons.borrow_mut().push(child.id());
        child
    }

    fn wait_for(&self, what: &str, mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn db(&self) -> Connection {
        Connection::open(self.plugin.db()).unwrap()
    }

    /// Hands the experiment to the running daemon, as `experiment-start` will: pilot,
    /// unclaimed, its plan not yet pinned.
    fn start(&self) {
        self.start_plan(&self.plan());
    }

    /// `start` with another plan.
    fn start_plan(&self, plan: &Value) {
        self.wait_for("the experiment tables", || {
            Connection::open(self.plugin.db()).is_ok_and(|db| {
                db.query_row(
                    "SELECT 1 FROM sqlite_master WHERE name = 'experiment_events'",
                    [],
                    |_| Ok(()),
                )
                .is_ok()
            })
        });
        self.db()
            .execute(
                "INSERT INTO experiments (experiment_id, status, created_at, plan, plan_revision) \
                 VALUES (?, 'pilot', '2026-12-04T00:00:00+00:00', ?, 1)",
                (ID, plan.to_string()),
            )
            .unwrap();
    }

    fn column(&self, column: &str) -> Value {
        self.db()
            .query_row(
                &format!("SELECT {column} FROM experiments WHERE experiment_id = ?"),
                [ID],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
            .map_or(Value::Null, Value::String)
    }

    fn status(&self) -> String {
        self.column("status")
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn result(&self) -> Value {
        serde_json::from_str(self.column("result").as_str().unwrap()).unwrap()
    }

    /// Each recorded call: its ID, status, attempts, and result.
    fn calls(&self) -> Vec<(String, String, i64, Value)> {
        let db = self.db();
        let mut statement = db
            .prepare(
                "SELECT call_id, status, attempt, result_json FROM experiment_calls \
                 WHERE experiment_id = ? ORDER BY call_id",
            )
            .unwrap();
        statement
            .query_map([ID], |row| {
                let result: String = row.get(3)?;
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    serde_json::from_str(&result).unwrap(),
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn succeeded(&self, prefix: &str) -> usize {
        self.calls()
            .iter()
            .filter(|(id, status, _, _)| id.starts_with(prefix) && status == "succeeded")
            .count()
    }

    fn phases(&self) -> Vec<String> {
        self.events().into_iter().map(|(phase, ..)| phase).collect()
    }

    /// The milestones among the events: every phase but each call's and judge's.
    fn milestones(&self) -> Vec<String> {
        self.phases()
            .into_iter()
            .filter(|phase| !phase.starts_with("call_") && phase != "judge_labels")
            .collect()
    }

    /// Each event's phase, message, and details, in order.
    fn events(&self) -> Vec<(String, String, Value)> {
        let db = self.db();
        let mut statement = db
            .prepare(
                "SELECT phase, message, details_json FROM experiment_events \
                 WHERE experiment_id = ? ORDER BY sequence",
            )
            .unwrap();
        statement
            .query_map([ID], |row| {
                let details: String = row.get(2)?;
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    serde_json::from_str(&details).unwrap(),
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// The details of each event in `phase`.
    fn details(&self, phase: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|(found, ..)| found == phase)
            .map(|(.., details)| details)
            .collect()
    }

    /// The stand-in's calls, in the order they started.
    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.bin.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn times(&self, call: &str) -> usize {
        self.log().iter().filter(|line| *line == call).count()
    }

    fn touch(&self, name: &str) {
        std::fs::write(self.bin.join(name), "").unwrap();
    }

    /// The experiment's copy of `arm`'s skill folder.
    fn snapshot(&self, arm: &str) -> PathBuf {
        self.plugin
            .folder
            .path()
            .join(format!("state/golem/experiments/{ID}/pinned-skills/{arm}"))
    }

    /// Ended and archived (or failed to archive), the last thing an ended experiment records.
    fn finished(&self) -> bool {
        matches!(self.status().as_str(), "done" | "failed" | "cancelled")
            && self
                .phases()
                .last()
                .is_some_and(|phase| phase == "archived" || phase == "archive_failed")
    }
}

fn stop(mut child: Child) {
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let _ = child.wait();
}

#[test]
fn the_pilot_runs_first_then_every_item_and_each_arm_gets_its_judged_rows() {
    let world = World::new();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "done", "{}", world.column("error"));
    let calls = world.calls();
    assert_eq!(calls.len(), 12, "{calls:?}");
    assert!(
        calls
            .iter()
            .all(|(_, status, attempt, _)| status == "succeeded" && *attempt == 1)
    );
    // The pilot item's four calls came before any other item's.
    let log = world.log();
    assert_eq!(log.len(), 12, "{log:?}");
    assert!(log[..4].iter().all(|line| line.contains(" i1 ")), "{log:?}");
    let result = world.result();
    assert_eq!(result["base"], "base");
    assert_eq!(
        result["calls"],
        json!({"total": 12, "succeeded": 12, "failed": 0})
    );
    let comparison = &result["comparison"];
    assert_eq!(comparison["base"], "base", "{comparison}");
    assert_eq!(
        comparison["arms"].as_array().map(Vec::len),
        Some(1),
        "{comparison}"
    );
    assert!(
        comparison["verdict"]
            .as_str()
            .is_some_and(|v| v.contains(" vs base: ")),
        "{comparison}"
    );
    assert_eq!(result["ran_without"], json!([]));
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(
        (
            rows[0]["item"].clone(),
            rows[0]["source"].clone(),
            rows[0]["arm"].clone()
        ),
        (json!("i1"), json!("slack"), json!("base"))
    );
    // Two judges, each scoring the arm under the label it was shown: item 0's first judge saw
    // base as A (3), its second saw base as B (4).
    assert_eq!(
        rows[0]["scores"],
        json!([{"reasoning": 3.0}, {"reasoning": 4.0}])
    );
    let pinned: Value =
        serde_json::from_str(world.column("pinned_plan").as_str().unwrap()).unwrap();
    assert_eq!(
        pinned["skills"]["labeled"],
        "SKILL-labeled: write plainly.\n"
    );
    // The result names the copy of each arm's skill folder the experiment took at its start.
    let snapshots = &result["skill_snapshots"];
    for arm in ["base", "labeled"] {
        assert!(
            snapshots[arm]
                .as_str()
                .is_some_and(|digest| digest.len() == 64),
            "{snapshots}"
        );
        assert_eq!(
            std::fs::read_to_string(world.snapshot(arm).join("SKILL.md")).unwrap(),
            format!("SKILL-{arm}: write plainly.\n")
        );
    }
    assert_eq!(&pinned["skill_snapshots"], snapshots);
    assert_eq!(
        world.milestones(),
        [
            "pinned",
            "pilot_started",
            "pilot_passed",
            "running",
            "scored",
            "done",
            "archived"
        ]
    );

    // The pinned plan's event names what runs and on what.
    let pinned = &world.details("pinned")[0];
    assert_eq!(pinned["items"], 3);
    assert_eq!(pinned["arms"], json!(["base", "labeled"]));
    assert_eq!(pinned["judges"], 2);
    assert_eq!(pinned["steps"][1]["provider"], "devin");
    assert_eq!(pinned["safeguard_exceptions"], json!([]));
    assert!(
        pinned["dataset_sha256"]
            .as_str()
            .is_some_and(|sha| sha.len() == 64),
        "{pinned}"
    );

    // Every call started and succeeded once, its end carrying its duration and outcome.
    assert_eq!(world.details("call_started").len(), 12);
    let succeeded = world.details("call_succeeded");
    assert_eq!(succeeded.len(), 12);
    for details in &succeeded {
        assert_eq!(
            (
                &details["outcome"],
                &details["provider"],
                &details["model"],
                &details["attempt"],
                &details["tries"],
            ),
            (
                &json!("succeeded"),
                &json!("devin"),
                &json!("m"),
                &json!(1),
                &json!(1),
            ),
            "{details}"
        );
        assert!(details["duration_ms"].as_i64().is_some(), "{details}");
        assert!(
            details["answer_chars"].as_u64().is_some_and(|n| n > 0),
            "{details}"
        );
        assert!(
            details["arm"].is_string() != details["judge"].is_number(),
            "a call names its arm or its judge: {details}"
        );
    }
    let draft = succeeded
        .iter()
        .find(|details| details["call_id"] == "draft/i1/base")
        .unwrap();
    assert_eq!(
        (
            &draft["step"],
            &draft["item"],
            &draft["arm"],
            &draft["phase"]
        ),
        (
            &json!("draft"),
            &json!("i1"),
            &json!("base"),
            &json!("pilot")
        )
    );

    // Each judge's labels: item 0's first judge saw base as A, its second saw base as B.
    let labels = world.details("judge_labels");
    assert_eq!(labels.len(), 6);
    let seen = |call_id: &str| {
        labels
            .iter()
            .find(|details| details["call_id"] == call_id)
            .map(|details| details["labels"].clone())
            .unwrap()
    };
    assert_eq!(seen("judge/i1/1"), json!({"A": "base", "B": "labeled"}));
    assert_eq!(seen("judge/i1/2"), json!({"A": "labeled", "B": "base"}));

    // The score names each arm's difference from the base, its interval, and the verdict.
    let scored = &world.details("scored")[0];
    assert_eq!(scored["metric"], "reasoning");
    assert_eq!(scored["verdict"], comparison["verdict"]);
    let arm = &scored["arms"][0];
    assert_eq!(arm["arm"], "labeled", "{scored}");
    assert!(
        arm["delta"].is_number() && arm["lo"].is_number() && arm["hi"].is_number(),
        "{scored}"
    );

    // experiment-results lists every call with its duration, and the running totals.
    let results = world
        .plugin
        .run(&["experiment-results", "--item", ID])
        .json();
    let calls = results["calls_detail"].as_array().unwrap();
    assert_eq!(calls.len(), 12, "{results}");
    assert!(
        calls.iter().all(|call| call["status"] == "succeeded"
            && call["duration_ms"].is_number()
            && call["finished_at"].is_string()),
        "{calls:?}"
    );
    let judge = calls
        .iter()
        .find(|call| call["call_id"] == "judge/i2/1")
        .unwrap();
    assert_eq!(
        (
            &judge["step"],
            &judge["item"],
            &judge["arm"],
            &judge["attempt"]
        ),
        (&json!("judge"), &json!("i2"), &Value::Null, &json!(1))
    );
    let timeline = results["timeline"].as_array().unwrap();
    let last = timeline.last().unwrap();
    assert_eq!(
        (&last["succeeded"], &last["failed"]),
        (&json!(12), &json!(0))
    );
    let totals: Vec<i64> = timeline
        .iter()
        .map(|point| point["succeeded"].as_i64().unwrap())
        .collect();
    assert!(
        totals.windows(2).all(|pair| pair[0] < pair[1]),
        "{totals:?}"
    );
    // It lists every judged item's scores, both judges' for each arm.
    let per_item = results["item_scores"].as_array().unwrap();
    let mut listed: Vec<&str> = per_item
        .iter()
        .map(|entry| entry["item"].as_str().unwrap())
        .collect();
    let judged = world.result();
    let mut items: Vec<&str> = judged["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["item"].as_str().unwrap())
        .collect();
    listed.sort_unstable();
    items.sort_unstable();
    items.dedup();
    assert_eq!(listed, items, "{results}");
    for entry in per_item {
        let judges: Vec<usize> = entry["scores"]
            .as_object()
            .unwrap()
            .values()
            .map(|scores| scores.as_array().unwrap().len())
            .collect();
        assert_eq!(judges, [2, 2], "{entry}");
    }

    // experiment-status shows the events with their details.
    let status = world
        .plugin
        .run(&["experiment-status", "--item", ID])
        .json();
    let events = status["events"].as_array().unwrap();
    assert_eq!(status["event_count"], json!(events.len()));
    assert!(
        events.iter().any(|event| event["phase"] == "call_succeeded"
            && event["details"]["duration_ms"].is_number()),
        "{status}"
    );
}

#[test]
fn a_pilot_failure_stops_the_experiment_before_the_full_run() {
    let world = World::new();
    world.touch("badlabels-judge-i1-all");
    let daemon = world.daemon();
    world.start();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "failed");
    let error = world.column("error");
    let error = error.as_str().unwrap();
    assert!(
        error.starts_with("The pilot failed, so the full run didn't start: judge/i1/1: judge label mapping inconsistent"),
        "{error}"
    );
    assert!(
        world.log().iter().all(|line| line.contains(" i1 ")),
        "no other item ran: {:?}",
        world.log()
    );
    // Each judge asked three times before its call failed.
    assert_eq!(world.times("judge i1 all"), 6);
    let calls = world.calls();
    let judged: Vec<(&str, &str)> = calls
        .iter()
        .filter(|(id, ..)| id.starts_with("judge/"))
        .map(|(id, status, ..)| (id.as_str(), status.as_str()))
        .collect();
    assert_eq!(judged, [("judge/i1/1", "failed"), ("judge/i1/2", "failed")]);
    assert_eq!(world.succeeded("draft/i1/"), 2);
    assert_eq!(
        world.milestones(),
        [
            "pinned",
            "pilot_started",
            "pilot_failed",
            "failed",
            "archived"
        ]
    );
    let pilot_failed = &world.details("pilot_failed")[0];
    assert_eq!(pilot_failed["call_id"], "judge/i1/1", "{pilot_failed}");
    // Each judge's first two answers were asked again, with why.
    let retried = world.details("call_retried");
    assert_eq!(retried.len(), 4, "{retried:?}");
    for details in &retried {
        assert_eq!(details["outcome"], "retried");
        assert!(
            details["error"]
                .as_str()
                .is_some_and(|why| why.starts_with("judge label mapping inconsistent")),
            "{details}"
        );
    }
    let failed = world
        .details("call_failed")
        .into_iter()
        .find(|details| details["call_id"] == "judge/i1/1")
        .unwrap();
    assert_eq!(
        (
            &failed["outcome"],
            &failed["tries"],
            &failed["judge"],
            &failed["step"]
        ),
        (&json!("failed"), &json!(3), &json!(1), &json!("judge")),
        "{failed}"
    );
    assert!(failed["duration_ms"].is_number(), "{failed}");
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|error| error.contains("(after 3 attempts)")),
        "{failed}"
    );
    assert!(world.details("judge_labels").is_empty());
}

#[test]
fn a_killed_daemons_successor_resumes_without_repeating_succeeded_calls() {
    let world = World::new();
    world.touch("gate-draft-i3-labeled");
    let mut daemon = world.daemon();
    world.start();
    world.wait_for("every other draft to succeed while one is held", || {
        world.bin.join("inflight-draft-i3-labeled").exists() && world.succeeded("draft/") == 5
    });
    daemon.kill().unwrap();
    let _ = daemon.wait();
    assert_eq!(world.status(), "running");
    assert_ne!(world.column("stage_claim"), Value::Null);

    std::fs::remove_file(world.bin.join("gate-draft-i3-labeled")).unwrap();
    let daemon = world.daemon();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "done", "{}", world.column("error"));
    for item in ["i1", "i2", "i3"] {
        for arm in ["base", "labeled"] {
            let held = item == "i3" && arm == "labeled";
            assert_eq!(
                world.times(&format!("draft {item} {arm}")),
                if held { 2 } else { 1 },
                "draft {item} {arm}"
            );
        }
        assert_eq!(world.times(&format!("judge {item} all")), 2, "judge {item}");
    }
    assert!(
        world
            .calls()
            .iter()
            .all(|(_, status, attempt, _)| status == "succeeded" && *attempt == 1)
    );
    assert_eq!(world.result()["rows"].as_array().unwrap().len(), 6);
    // The successor said what it kept: the pilot's four calls and three of the full run's drafts.
    let resumed = world.details("plan_resumed");
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(
        (&resumed[0]["succeeded_calls"], &resumed[0]["failed_calls"]),
        (&json!(7), &json!(0))
    );
}

/// A stand-in for the Smol CLI that appends each command to smol.log beside it and fails
/// `machine create`, so a tool-using call ends before any agent runs.
const FAKE_SMOL: &str = r#"#!/bin/sh
[ "$1" = --version ] && echo "smol 1.40.5" && exit 0
dir=${0%/*}
echo "$*" >>"$dir/smol.log"
[ "$1 $2" = "machine create" ] && exit 1
exit 0
"#;

#[test]
fn a_tool_using_draft_shares_the_copy_of_the_skill_folder_taken_at_start() {
    let world = World::new();
    let root = world.plugin.folder.path();
    common::fake_bin(root, &[("smol", FAKE_SMOL)]);
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".local/share/devin")).unwrap();
    std::fs::write(home.join(".local/share/devin/credentials.toml"), "token").unwrap();
    let digest = format!("sha256:{}", "a".repeat(64));
    let runtime = root.join("runtime.json");
    write(
        runtime.clone(),
        &json!({"schema_version": "1", "image": format!("ghcr.io/x/r@{digest}"),
                "image_digest": digest, "timeout_seconds": 60,
                "environment_overrides": {"HOME": "/root", "PWD": "/workspace"},
                "executables": ["devin"]}),
    );
    let mut plan = world.plan();
    plan["steps"][0]["tools"] = json!(true);
    let daemon = world.daemon_with(&[("SMOLMACHINES_RUNTIME", runtime.to_str().unwrap())]);
    world.start_plan(&plan);
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "failed");
    let log = std::fs::read_to_string(world.bin.join("smol.log")).unwrap();
    let creates: Vec<&str> = log
        .lines()
        .filter(|line| line.starts_with("machine create"))
        .collect();
    assert!(!creates.is_empty(), "{log}{}", world.column("error"));
    // Each warm machine shares its arm's copy at /skill, never the arm's own folder.
    for line in creates {
        let shared = line
            .split(" -v ")
            .find_map(|volume| volume.split(' ').next()?.strip_suffix(":/skill:ro"))
            .unwrap_or_else(|| panic!("no /skill in {line}"));
        let arm = Path::new(shared).file_name().unwrap().to_str().unwrap();
        assert_eq!(
            Path::new(shared),
            world.snapshot(arm).canonicalize().unwrap(),
            "{line}"
        );
    }
}

/// A plan read doesn't read the local Smol image, which can be hundreds of MB; the daemon checks
/// its digest when it pins the plan, and fails the experiment before any model call when it
/// doesn't match.
#[test]
fn a_local_images_digest_is_checked_at_the_pin_not_at_each_plan_read() {
    let world = World::new();
    let root = world.plugin.folder.path();
    let image = root.join("agent.smolmachine");
    std::fs::write(&image, b"image bytes").unwrap();
    let runtime = root.join("runtime.json");
    write(
        runtime.clone(),
        &json!({"schema_version": "1", "image": image,
                "image_digest": format!("sha256:{}", "b".repeat(64)), "timeout_seconds": 60,
                "environment_overrides": {"HOME": "/root", "PWD": "/workspace"},
                "executables": ["devin"]}),
    );
    let env = [("SMOLMACHINES_RUNTIME", runtime.to_str().unwrap())];
    let mut plan = world.plan();
    plan["steps"][0]["tools"] = json!(true);

    let created = world.plugin.run_with(&["experiment-new"], &env).json();
    let id = created["experiment_id"].as_str().unwrap();
    let planned = world
        .plugin
        .run_with(
            &[
                "experiment-plan",
                "--item",
                id,
                "--revision",
                "1",
                &plan.to_string(),
            ],
            &env,
        )
        .json();
    let codes: Vec<&Value> = (planned["problems"].as_array().unwrap().iter())
        .map(|problem| &problem["code"])
        .collect();
    assert!(
        !codes.contains(&&json!("invalid_sandbox_runtime")),
        "{planned}"
    );

    let daemon = world.daemon_with(&env);
    world.start_plan(&plan);
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "failed");
    let error = world.column("error");
    assert!(
        error
            .as_str()
            .unwrap()
            .contains("does not match image_digest"),
        "{error}"
    );
    assert!(world.calls().is_empty(), "no model call ran");
}

/// A stand-in for the Smol CLI whose `machine ls` lists machines.json beside it and which
/// appends every other command to smol.log.
const LISTING_SMOL: &str = r#"#!/bin/sh
[ "$1" = --version ] && echo "smol 1.40.5" && exit 0
dir=${0%/*}
[ "$1 $2" = "machine ls" ] && cat "$dir/machines.json" && exit 0
echo "$*" >>"$dir/smol.log"
exit 0
"#;

#[test]
fn a_starting_daemon_deletes_only_its_database_s_leftover_machines() {
    let world = World::new();
    let root = world.plugin.folder.path();
    common::fake_bin(root, &[("smol", LISTING_SMOL)]);
    let db = root.canonicalize().unwrap().join("runs.db");
    let owner = hex::encode(&Sha256::digest(db.to_string_lossy().as_bytes())[..4]);
    let ours = format!("golem-{owner}-warm-0a0b0c0d");
    let branch = format!("golem-{owner}-hillclimb-01020304");
    let machines = json!([
        {"name": ours, "parent_machine": null},
        {"name": branch, "parent_machine": ours},
        {"name": "golem-ffffffff-warm-0a0b0c0d", "parent_machine": null},
        {"name": "hillclimb-0a0b0c0d", "parent_machine": null},
        {"name": "devbox"},
    ]);
    write(world.bin.join("machines.json"), &machines);
    let runtime = root.join("runtime.json");
    std::fs::write(&runtime, "{}").unwrap();
    let daemon = world.daemon_with(&[("SMOLMACHINES_RUNTIME", runtime.to_str().unwrap())]);
    let log = world.bin.join("smol.log");
    let removed = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.strip_prefix("machine rm --name ")?.split(' ').next())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    world.wait_for("the leftovers to be deleted", || removed().len() == 2);
    stop(daemon);
    // The branch goes first: Smol refuses to delete a machine that still has branches. Another
    // database's machines, and machines Golem didn't name, stay.
    assert_eq!(removed(), [branch, ours]);
}

#[test]
fn an_ended_experiment_is_archived_with_each_draft_runs_transcript_and_no_loose_copies() {
    let world = World::new();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the archive", || !world.details("archived").is_empty());
    stop(daemon);
    assert_eq!(world.status(), "done", "{}", world.column("error"));

    let state = world.plugin.state();
    let archive = state.join("archives").join(format!("{ID}.tar.xz"));
    assert_eq!(
        world.details("archived")[0]["path"],
        json!(archive.display().to_string())
    );
    let listed = std::process::Command::new("/usr/bin/tar")
        .arg("-tJf")
        .arg(&archive)
        .output_locked()
        .unwrap();
    let members = String::from_utf8(listed.stdout).unwrap();
    for item in ["i1", "i2", "i3"] {
        for arm in ["base", "labeled"] {
            let member = format!("./transcripts/draft/{item}/{arm}/a1-1.json");
            assert!(
                members.lines().any(|m| m == member),
                "{member} in {members}"
            );
        }
    }
    assert!(
        !members.contains("transcripts/judge"),
        "judge calls leave no transcripts: {members}"
    );
    for member in [
        "./experiment.json",
        "./calls.jsonl",
        "./events.jsonl",
        "./dataset/split.json",
    ] {
        assert!(
            members.lines().any(|m| m == member),
            "{member} in {members}"
        );
    }
    assert!(
        !state
            .join("experiments")
            .join(ID)
            .join("transcripts")
            .exists()
    );
}

#[test]
fn a_plan_whose_dataset_starts_with_a_tilde_is_archived_with_that_dataset() {
    let world = World::new();
    let root = world.plugin.folder.path();
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::rename(root.join("data"), home.join("data")).unwrap();
    let mut plan = world.plan();
    plan["dataset"] = json!("~/data");
    let daemon = world.daemon();
    world.start_plan(&plan);
    world.wait_for("the archive", || {
        !world.details("archived").is_empty() || !world.details("archive_failed").is_empty()
    });
    stop(daemon);
    assert_eq!(world.status(), "done", "{}", world.column("error"));
    assert!(
        world.details("archive_failed").is_empty(),
        "{:?}",
        world.details("archive_failed")
    );
    let archive = world
        .plugin
        .state()
        .join("archives")
        .join(format!("{ID}.tar.xz"));
    let listed = std::process::Command::new("/usr/bin/tar")
        .arg("-tJf")
        .arg(&archive)
        .output_locked()
        .unwrap();
    let members = String::from_utf8(listed.stdout).unwrap();
    assert!(
        members.lines().any(|m| m == "./dataset/split.json"),
        "{members}"
    );
}

#[test]
fn calls_record_no_prompts_when_the_export_sends_no_content() {
    calls_record_their_prompts_only_when_the_export_sends_them("off", false);
}

#[test]
fn calls_record_their_prompts_when_the_export_sends_prompts_and_answers() {
    calls_record_their_prompts_only_when_the_export_sends_them("on", true);
}

/// Runs an experiment whose export's `otel_export_content` is `content`, and checks that its
/// calls record their prompts exactly when `recorded`.
fn calls_record_their_prompts_only_when_the_export_sends_them(content: &str, recorded: bool) {
    // Nothing listens on the endpoint, so each export fails at once and the run goes on.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let world = World::new();
    world
        .plugin
        .write_settings(&json!({"otel_export": "on", "otel_export_content": content}));
    let daemon = world.daemon_with(&[("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())]);
    world.start();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "done", "{}", world.column("error"));
    let calls = world.calls();
    assert_eq!(calls.len(), 12);
    for (call_id, _, _, result) in &calls {
        assert_eq!(
            result.get("prompt").is_some(),
            recorded,
            "{content}: {call_id}"
        );
    }
    if recorded {
        let (_, _, _, draft) = &calls[0];
        let prompt = draft["prompt"].to_string();
        assert!(
            prompt.contains("SKILL-base") && prompt.contains("SITUATION-i1"),
            "{prompt}"
        );
    }
}

#[test]
fn resuming_refuses_when_the_copy_of_a_skill_folder_is_gone() {
    let world = World::new();
    world.touch("fail-draft-i1-base");
    let daemon = world.daemon();
    world.start();
    world.wait_for("the pilot to fail", || world.finished());
    assert_eq!(world.status(), "failed");
    std::fs::remove_file(world.bin.join("fail-draft-i1-base")).unwrap();
    std::fs::remove_dir_all(world.snapshot("labeled")).unwrap();
    world
        .db()
        .execute(
            "UPDATE experiments SET status = 'pilot', stage_claim = NULL, error = NULL, \
             result = NULL WHERE experiment_id = ?",
            [ID],
        )
        .unwrap();
    world.wait_for("the resumed experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "failed");
    let error = world.column("error");
    let error = error.as_str().unwrap();
    assert!(
        error.contains("arm labeled's skill folder") && error.contains("is missing"),
        "{error}"
    );
}

#[test]
fn a_failed_call_is_recorded_as_failed_and_fails_the_experiment_keeping_its_rows() {
    let world = World::new();
    world.touch("fail-draft-i3-labeled");
    let daemon = world.daemon();
    world.start();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "failed");
    let error = world.column("error");
    let error = error.as_str().unwrap();
    assert!(
        error
            .starts_with("3 of 12 calls failed; the first: draft/i3/labeled: devin judge exited 1"),
        "{error}"
    );
    let calls = world.calls();
    let status = |id: &str| {
        let (_, status, attempt, result) = calls.iter().find(|(found, ..)| found == id).unwrap();
        (
            status.clone(),
            *attempt,
            result["error"].as_str().unwrap_or_default().to_string(),
        )
    };
    let (failed, attempt, why) = status("draft/i3/labeled");
    assert_eq!((failed.as_str(), attempt), ("failed", 1));
    assert!(why.starts_with("devin judge exited 1"), "{why}");
    for judge in ["judge/i3/1", "judge/i3/2"] {
        assert_eq!(
            status(judge),
            (
                "failed".to_string(),
                1,
                "needs draft/i3/labeled, which failed".to_string()
            )
        );
    }
    assert_eq!(
        world.times("draft i3 labeled"),
        1,
        "a provider error isn't asked again"
    );
    assert_eq!(world.succeeded(""), 9);
    let result = world.result();
    assert_eq!(
        result["calls"],
        json!({"total": 12, "succeeded": 9, "failed": 3})
    );
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "i3 has no judged rows");
    assert!(rows.iter().all(|row| row["item"] != "i3"));

    // The failed calls' events carry the error, and the partial result was still scored.
    assert_eq!(
        world.milestones(),
        [
            "pinned",
            "pilot_started",
            "pilot_passed",
            "running",
            "scored",
            "failed",
            "archived"
        ]
    );
    let failed = world.details("call_failed");
    assert_eq!(failed.len(), 3, "{failed:?}");
    let draft = failed
        .iter()
        .find(|details| details["call_id"] == "draft/i3/labeled")
        .unwrap();
    assert_eq!(
        (
            &draft["outcome"],
            &draft["arm"],
            &draft["phase"],
            &draft["attempt"],
            &draft["tries"]
        ),
        (
            &json!("failed"),
            &json!("labeled"),
            &json!("running"),
            &json!(1),
            &json!(1)
        ),
        "{draft}"
    );
    assert!(
        draft["error"]
            .as_str()
            .is_some_and(|error| error.starts_with("devin judge exited 1")),
        "{draft}"
    );
    assert!(draft["duration_ms"].is_number(), "{draft}");
    let calls = world
        .plugin
        .run(&["experiment-results", "--item", ID])
        .json()["calls_detail"]
        .clone();
    let failed_rows = calls
        .as_array()
        .unwrap()
        .iter()
        .filter(|call| call["status"] == "failed")
        .count();
    assert_eq!(failed_rows, 3, "{calls}");
}

#[test]
fn claudes_reported_usage_is_recorded_shown_as_the_actual_and_informs_the_next_estimate() {
    let world = World::new();
    let daemon = world.daemon();
    let mut plan = world.plan();
    plan["steps"][0]["provider"] = json!("claude");
    plan["steps"][0]["model"] = json!("claude-sonnet-5");
    world.start_plan(&plan);
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "done", "{}", world.column("error"));
    let drafts: Vec<Value> = world
        .calls()
        .into_iter()
        .filter(|(call, ..)| call.starts_with("draft/"))
        .map(|(.., result)| result["usage"].clone())
        .collect();
    assert_eq!(drafts.len(), 6);
    assert!(drafts.iter().all(|usage| *usage
        == json!({"input_tokens": 100, "cache_read_input_tokens": 20, "output_tokens": 40,
                  "cost_usd": 0.0025})));

    // Each call records the effort Golem gave its CLI: Claude's drafts `high`, and Devin's
    // judges, whose model names carry their level, none.
    let efforts: Vec<(String, Value)> = world
        .calls()
        .into_iter()
        .map(|(call, .., result)| (call, result["effort"].clone()))
        .collect();
    assert!(
        efforts.iter().all(|(call, effort)| *effort
            == if call.starts_with("draft/") {
                json!("high")
            } else {
                Value::Null
            }),
        "{efforts:?}"
    );

    // The status shows what the calls that reported usage spent; Devin's judges report none.
    let status = world
        .plugin
        .run(&["experiment-status", "--item", ID])
        .json();
    let spent = &status["cost_actual"];
    assert_eq!(
        (&spent["calls"], &spent["reported"], &spent["usd"]),
        (&json!(12), &json!(6), &json!(0.015))
    );
    assert_eq!(
        (&spent["input_tokens"], &spent["output_tokens"]),
        (&json!(720), &json!(240))
    );
    assert_eq!(
        spent["summary"],
        "Actual: $0.01 (Claude Code's figure at API prices) and 960 tokens for the 6 of 12 \
         finished calls that reported usage; only Claude reports it to Golem."
    );
    assert_eq!(
        status["cost_estimate"],
        Value::Null,
        "this test started it without the action"
    );

    // The next plan's draft estimate takes its output per call from those six calls.
    let created = world.plugin.run(&["experiment-new"]).json();
    let id = created["experiment_id"].as_str().unwrap();
    let planned = world
        .plugin
        .run(&[
            "experiment-plan",
            "--item",
            id,
            "--revision",
            "1",
            &plan.to_string(),
        ])
        .json();
    let draft = &planned["cost_estimate"]["steps"][0];
    assert_eq!(draft["output_tokens"], json!({"low": 240.0, "high": 300.0}));
    assert!(
        draft["output_basis"]
            .as_str()
            .unwrap()
            .contains("6 past draft or custom calls"),
        "{draft}"
    );
}

#[test]
fn a_call_whose_answers_never_fit_still_counts_the_usage_its_tries_reported() {
    let world = World::new();
    world.touch("unfit-draft-i1-labeled");
    let daemon = world.daemon();
    let mut plan = world.plan();
    plan["steps"][0]["provider"] = json!("claude");
    plan["steps"][0]["model"] = json!("claude-sonnet-5");
    world.start_plan(&plan);
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);
    assert_eq!(world.status(), "failed");
    assert_eq!(world.times("draft i1 labeled"), 3);
    let calls = world.calls();
    let (_, status, _, result) = calls
        .iter()
        .find(|(id, ..)| id == "draft/i1/labeled")
        .unwrap();
    assert_eq!(status, "failed");
    let usage = &result["usage"];
    assert_eq!(
        (
            &usage["input_tokens"],
            &usage["cache_read_input_tokens"],
            &usage["output_tokens"]
        ),
        (&json!(300), &json!(60), &json!(120)),
        "{result}"
    );
    let spent = world
        .plugin
        .run(&["experiment-status", "--item", ID])
        .json()["cost_actual"]
        .clone();
    assert_eq!(
        (&spent["reported"], &spent["usd"]),
        (&json!(2), &json!(0.01)),
        "{spent}"
    );
}

#[test]
fn an_experiment_cancelled_while_the_daemon_is_stopped_is_archived_when_a_daemon_starts() {
    let world = World::new();
    world.touch("gate-draft-i1-labeled");
    let daemon = world.daemon();
    world.start();
    let transcripts = world
        .plugin
        .state()
        .join("experiments")
        .join(ID)
        .join("transcripts");
    world.wait_for("a draft's transcript and the held draft", || {
        transcripts.exists() && world.bin.join("inflight-draft-i1-labeled").exists()
    });
    stop(daemon);
    world.plugin.run(&["experiment-cancel", "--item", ID]);
    assert_eq!(world.status(), "cancelled");
    std::fs::remove_file(world.bin.join("gate-draft-i1-labeled")).unwrap();

    let daemon = world.daemon();
    world.wait_for("the archive", || !world.details("archived").is_empty());
    stop(daemon);
    assert!(
        world
            .plugin
            .state()
            .join("archives")
            .join(format!("{ID}.tar.xz"))
            .exists()
    );
    assert!(!transcripts.exists());
}

/// The `experiment.json` in `world`'s archive.
fn archived_record(world: &World) -> Value {
    let archive = world
        .plugin
        .state()
        .join("archives")
        .join(format!("{ID}.tar.xz"));
    let out = std::process::Command::new("/usr/bin/tar")
        .arg("-xOJf")
        .arg(&archive)
        .arg("./experiment.json")
        .output_locked()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn an_archive_says_the_dataset_is_as_the_experiment_pinned_it() {
    let world = World::new();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the archive", || !world.details("archived").is_empty());
    stop(daemon);
    assert_eq!(archived_record(&world)["dataset_changed"], json!(false));
}

/// Edited while the drafts ran, the archive holds the dataset as it is now, which the judges
/// didn't all compare against, and says so.
#[test]
fn an_archive_says_the_dataset_changed_since_the_experiment_pinned_it() {
    let world = World::new();
    world.touch("gate-draft-i1-labeled");
    let daemon = world.daemon();
    world.start();
    world.wait_for("the held draft", || {
        world.bin.join("inflight-draft-i1-labeled").exists()
    });
    let answer = world.plugin.folder.path().join("data/answers/i1.json");
    let edited = std::fs::read_to_string(&answer)
        .unwrap()
        .replace('}', ", \"edited\": true}");
    std::fs::write(&answer, edited).unwrap();
    std::fs::remove_file(world.bin.join("gate-draft-i1-labeled")).unwrap();
    world.wait_for("the archive", || !world.details("archived").is_empty());
    stop(daemon);
    assert_eq!(archived_record(&world)["dataset_changed"], json!(true));
}

#[test]
fn an_archive_that_keeps_failing_records_its_failure_once_across_daemon_starts() {
    let world = World::new();
    world.touch("gate-draft-i1-labeled");
    let daemon = world.daemon();
    world.start();
    world.wait_for("the held draft", || {
        world.bin.join("inflight-draft-i1-labeled").exists()
    });
    // The dataset goes before the end, so its archive can't be written.
    std::fs::remove_dir_all(world.plugin.folder.path().join("data")).unwrap();
    std::fs::remove_file(world.bin.join("gate-draft-i1-labeled")).unwrap();
    world.wait_for("the failed archive", || {
        !world.details("archive_failed").is_empty()
    });
    stop(daemon);

    // Each start tries again, and a failure like the last one adds no event.
    for start in 0..2 {
        let log = world
            .plugin
            .folder
            .path()
            .join(format!("daemon-{start}.log"));
        let child = world
            .plugin
            .command(&["daemon"], &[("PATH", world.path.as_str())])
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn_locked()
            .unwrap();
        world.wait_for("the daemon to serve", || {
            std::fs::read_to_string(&log).is_ok_and(|text| text.contains("serving"))
        });
        stop(child);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("could not be archived"), "{text}");
    }
    assert_eq!(world.details("archive_failed").len(), 1);
}

/// Two daemons on one run database would each claim its experiments: the second, even with a
/// state folder of its own (and so a `run.lock` of its own), refuses to start.
#[test]
fn a_second_daemon_on_the_same_run_database_refuses_to_start() {
    let world = World::new();
    let log = world.plugin.folder.path().join("first.log");
    let first = world
        .plugin
        .command(&["daemon"], &[("PATH", world.path.as_str())])
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn_locked()
        .unwrap();
    world.daemons.borrow_mut().push(first.id());
    world.wait_for("the first daemon to serve", || {
        std::fs::read_to_string(&log).is_ok_and(|text| text.contains("serving"))
    });

    let other_state = world.plugin.folder.path().join("other-state");
    let mut second = world
        .plugin
        .command(
            &["daemon"],
            &[
                ("PATH", world.path.as_str()),
                ("XDG_STATE_HOME", other_state.to_str().unwrap()),
            ],
        )
        .stderr(std::process::Stdio::piped())
        .spawn_locked()
        .unwrap();
    world.daemons.borrow_mut().push(second.id());
    world.wait_for("the second daemon to exit", || {
        second.try_wait().unwrap().is_some()
    });
    let refused = common::ran(second.wait_with_output().unwrap());
    stop(first);
    assert_eq!(refused.code, 2, "{}", refused.err);
    assert!(
        refused
            .err
            .contains("another Golem daemon already uses the run database"),
        "{}",
        refused.err
    );
}

#[test]
fn cancelling_an_experiment_stops_its_call_in_flight() {
    let world = World::new();
    world.touch("gate-draft-i1-labeled");
    let daemon = world.daemon();
    world.start();
    world.wait_for("the held draft to start", || {
        world.bin.join("inflight-draft-i1-labeled").exists()
    });
    world.plugin.run(&["experiment-cancel", "--item", ID]);
    let deadline = Instant::now() + Duration::from_secs(10);
    let stopped = || {
        world
            .details("call_cancelled")
            .iter()
            .any(|details| details["call_id"] == "draft/i1/labeled")
    };
    while !stopped() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let held = stopped();
    std::fs::remove_file(world.bin.join("gate-draft-i1-labeled")).unwrap();
    world.wait_for("the archive", || !world.details("archived").is_empty());
    stop(daemon);
    assert!(held, "the held draft kept running after the cancel");
    assert_eq!(world.status(), "cancelled");
}
