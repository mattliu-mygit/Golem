//! Experiments end to end: the daemon runs a two-arm, three-item experiment, its pilot first,
//! through a stand-in `devin` CLI; a pilot failure stops it before the full run, a killed daemon's
//! successor resumes it without repeating succeeded calls, and a failed call is recorded as
//! failed. Experiments are written straight into the run database, as the run tests write runs.

mod common;

use std::path::PathBuf;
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
/// <key> is draft-<item>-<arm> or judge-<item>-all.
const FAKE_DEVIN: &str = r#"#!/bin/sh
dir=$(cd "$(dirname "$0")" && pwd)
case "$1" in
  rm) exit 0 ;;
  list) echo '[]'; exit 0 ;;
esac
prev=""
for arg in "$@"; do
  case "$prev" in
    --prompt-file) prompt="$arg" ;;
    --export) printf '{"session_id": "session"}' >"$arg" ;;
  esac
  prev="$arg"
done
item=$(grep -o 'SITUATION-[a-z0-9]*' "$prompt" | head -n 1 | cut -d- -f2)
if grep -q 'Real answer:' "$prompt"; then
  kind=judge
  arm=all
else
  kind=draft
  arm=$(grep -o 'SKILL-[a-z]*' "$prompt" | head -n 1 | cut -d- -f2)
fi
key="$kind-$item-$arm"
echo "$kind $item $arm" >>"$dir/calls.log"
if [ -f "$dir/gate-$key" ]; then
  touch "$dir/inflight-$key"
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
        let path = common::fake_bin(&root, &[("devin", FAKE_DEVIN)]);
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
        let child = self
            .plugin
            .command(&["daemon"], &[("PATH", self.path.as_str())])
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        self.daemons.borrow_mut().push(child.id());
        child
    }

    fn wait_for(&self, what: &str, condition: impl Fn() -> bool) {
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
                (ID, self.plan().to_string()),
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
        let db = self.db();
        let mut statement = db
            .prepare(
                "SELECT phase FROM experiment_events WHERE experiment_id = ? ORDER BY sequence",
            )
            .unwrap();
        statement
            .query_map([ID], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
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

    fn finished(&self) -> bool {
        matches!(self.status().as_str(), "done" | "failed" | "cancelled")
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
    assert_eq!(
        world.phases(),
        ["pinned", "pilot_started", "pilot_passed", "running", "done"]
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
    assert!(world.phases().contains(&"pilot_failed".to_string()));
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
}
