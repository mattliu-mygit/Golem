//! Where each kind of experiment call runs: the eevee config
//! (`EEVEE_CONFIG`) names a provider for `[golem] draft_calls`, `judge_calls`, or
//! `tool_calls`, and an experiment's start checks it: an image setting it needs, the provider's
//! capabilities, and its `check`. A config naming no provider for Golem leaves every call local.
//! The provider is `golem-fake-provider`, with its state in a temporary folder.

mod common;

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use common::Plugin;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stand-in for `devin -p`: a judge prompt ("Real answer:") gets scores for labels A and B, a
/// draft gets a reply. Each call appends its kind to calls.log beside it.
const FAKE_DEVIN: &str = r#"#!/bin/sh
dir=$(cd "$(dirname "$0")" && pwd)
case "$1" in
  --version) echo 'devin 3000.11.234 (0a1b2c3)'; exit 0 ;;
  rm) exit 0 ;;
  list) echo '[]'; exit 0 ;;
esac
prev=""
for arg in "$@"; do
  case "$prev" in
    --prompt-file) prompt="$arg" ;;
    --export) printf '{"schema_version": "ATIF-v1.7", "session_id": "session", "steps": []}' >"$arg" ;;
  esac
  prev="$arg"
done
if grep -q 'Real answer:' "$prompt"; then
  echo judge >>"$dir/calls.log"
  echo '{"A": {"reasoning": 3}, "B": {"reasoning": 4}}'
else
  echo draft >>"$dir/calls.log"
  echo '{"reply": "a draft"}'
fi
"#;

/// A stand-in for the Smol CLI that appends each command to smol.log beside it and fails
/// `machine create`, so a tool-using call that gets that far ends before any agent runs.
const FAKE_SMOL: &str = r#"#!/bin/sh
dir=$(cd "$(dirname "$0")" && pwd)
[ "$1" = --version ] && echo "smol 1.40.5" && exit 0
echo "$*" >>"$dir/smol.log"
[ "$1 $2" = "machine create" ] && exit 1
exit 0
"#;

const ID: &str = "exp-placement";

struct World {
    plugin: Plugin,
    path: String,
    bin: PathBuf,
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
    /// One item in a fixed tune split, and the base and labeled arms' skills.
    fn new() -> World {
        let plugin = Plugin::bare();
        let root = plugin.folder.path().to_path_buf();
        for arm in ["base", "labeled"] {
            let skill = root.join("skills").join(arm);
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(skill.join("SKILL.md"), format!("{arm}: write plainly.\n")).unwrap();
        }
        write(
            root.join("data/items/i1.json"),
            &json!({"id": "i1", "source": "slack", "at": "2026-11-01T12:00:00Z",
                    "situation": "Should we ship?"}),
        );
        write(
            root.join("data/answers/i1.json"),
            &json!({"id": "i1", "real": "The real reply"}),
        );
        let lists = r#"{"dev":[],"test":[],"tune":["i1"]}"#;
        let mut split: Value = serde_json::from_str(lists).unwrap();
        split["sha256"] = json!(hex::encode(Sha256::digest(lists.as_bytes())));
        split["fixed_at"] = json!("2026-12-01T00:00:00Z");
        write(root.join("data/split.json"), &split);
        let path = common::fake_bin(&root, &[("devin", FAKE_DEVIN), ("smol", FAKE_SMOL)]);
        World {
            plugin,
            path,
            bin: root.join("bin"),
            daemons: Default::default(),
        }
    }

    fn root(&self) -> &Path {
        self.plugin.folder.path()
    }

    /// A Devin draft step and a Devin judge step.
    fn plan(&self) -> Value {
        let skill = |arm: &str| self.root().join("skills").join(arm).display().to_string();
        json!({
            "question": "Do labeled examples help?",
            "dataset": self.root().join("data").display().to_string(),
            "split": "tune",
            "arms": [{"id": "base", "skill_dir": skill("base")},
                     {"id": "labeled", "skill_dir": skill("labeled")}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 1, "metrics": ["reasoning"]},
            ],
            "primary_metric": "reasoning",
            "pilot_items": 1,
        })
    }

    /// `plan` with a tool-using draft, and a Devin login. No Smol runtime: tool-using calls
    /// placed on a provider need none.
    fn tool_plan(&self) -> Value {
        let home = self.root().join("home");
        std::fs::create_dir_all(home.join(".local/share/devin")).unwrap();
        std::fs::write(home.join(".local/share/devin/credentials.toml"), "token").unwrap();
        let mut plan = self.plan();
        plan["steps"][0]["tools"] = json!(true);
        plan
    }

    /// Writes `text` as the eevee config and returns its path.
    fn config(&self, text: &str) -> PathBuf {
        let path = self.root().join("eevee.toml");
        std::fs::write(&path, text).unwrap();
        path
    }

    /// The fake provider's state folder.
    fn provider_state(&self) -> PathBuf {
        self.root().join("fake-provider")
    }

    /// The daemon with the stand-ins on PATH, the fake provider's state folder, and `env`.
    fn daemon(&self, env: &[(&str, &str)]) -> Child {
        let state = self.provider_state();
        let mut env = env.to_vec();
        env.push(("PATH", self.path.as_str()));
        env.push(("FAKE_PROVIDER_STATE", state.to_str().unwrap()));
        let child = self
            .plugin
            .command(&["daemon"], &env)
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

    /// Hands `plan` to the running daemon as `experiment-start` does: pilot, unclaimed.
    fn start(&self, plan: &Value) {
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

    fn column(&self, column: &str) -> String {
        self.db()
            .query_row(
                &format!("SELECT {column} FROM experiments WHERE experiment_id = ?"),
                [ID],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
            .unwrap_or_default()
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

    /// Ended and archived (or failed to archive), the last thing an ended experiment records.
    fn finished(&self) -> bool {
        matches!(
            self.column("status").as_str(),
            "done" | "failed" | "cancelled"
        ) && self
            .phases()
            .last()
            .is_some_and(|phase| phase == "archived" || phase == "archive_failed")
    }

    /// Starts a daemon with `env`, runs `plan` to its end, and stops the daemon.
    fn run(&self, plan: &Value, env: &[(&str, &str)]) {
        let daemon = self.daemon(env);
        self.start(plan);
        self.wait_for("the experiment to finish", || self.finished());
        stop(daemon);
    }

    /// The model calls the stand-in `devin` answered, in order.
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.bin.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn succeeded_calls(&self) -> i64 {
        self.db()
            .query_row(
                "SELECT COUNT(*) FROM experiment_calls \
                 WHERE experiment_id = ? AND status = 'succeeded'",
                [ID],
                |row| row.get(0),
            )
            .unwrap()
    }
}

fn stop(mut child: Child) {
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let _ = child.wait();
}

fn fake_provider() -> &'static str {
    env!("CARGO_BIN_EXE_golem-fake-provider")
}

/// Asserts the experiment ran locally to the end: two drafts and one judge call per arm pair,
/// all answered by the stand-in on the Mac.
fn assert_ran_locally(world: &World) {
    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    let mut calls = world.calls();
    calls.sort();
    assert_eq!(calls, ["draft", "draft", "judge"]);
    assert_eq!(world.succeeded_calls(), 3);
}

#[test]
fn an_experiment_whose_tool_calls_name_a_provider_without_an_image_fails_at_start_naming_tools_image()
 {
    let world = World::new();
    let plan = world.tool_plan();
    let config = world.config(&format!(
        "[providers.fake]\ncommand = {:?}\n\n[golem]\ntool_calls = \"fake\"\ncalls_image = \"x\"\n",
        fake_provider()
    ));
    world.run(&plan, &[("EEVEE_CONFIG", config.to_str().unwrap())]);
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert!(error.contains("[golem] tools_image"), "{error}");
    assert!(error.contains(&config.display().to_string()), "{error}");
    // Nothing ran: no warm machine, no model call.
    let smol = std::fs::read_to_string(world.bin.join("smol.log")).unwrap_or_default();
    assert!(!smol.contains("machine create"), "{smol}");
    assert_eq!(world.calls(), Vec::<String>::new());
}

#[test]
fn a_provider_lacking_a_network_allowlist_fails_the_start_with_its_name() {
    let world = World::new();
    let config = world.config(&format!(
        "[providers.fakeprov]\ncommand = {:?}\n\n[golem]\ndraft_calls = \"fakeprov\"\n\
         judge_calls = \"fakeprov\"\ncalls_image = \"registry.example/calls:1\"\n",
        fake_provider()
    ));
    world.run(
        &world.plan(),
        &[
            ("EEVEE_CONFIG", config.to_str().unwrap()),
            (
                "FAKE_PROVIDER_CAPABILITIES",
                r#"{"network_allowlist":false}"#,
            ),
        ],
    );
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert!(error.contains("fakeprov"), "{error}");
    assert!(error.contains("network_allowlist"), "{error}");
    assert_eq!(world.calls(), Vec::<String>::new());
}

#[test]
fn a_provider_lacking_stdin_fails_the_start_of_draft_and_judge_calls_with_its_name() {
    // Claude, Codex, and Cursor read a draft's or judge's prompt on stdin.
    let world = World::new();
    let config = world.config(&format!(
        "[providers.nostdin]\ncommand = {:?}\n\n[golem]\njudge_calls = \"nostdin\"\n\
         calls_image = \"registry.example/calls:1\"\n",
        fake_provider()
    ));
    world.run(
        &world.plan(),
        &[
            ("EEVEE_CONFIG", config.to_str().unwrap()),
            ("FAKE_PROVIDER_CAPABILITIES", r#"{"stdin":false}"#),
        ],
    );
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert!(
        error.contains("Provider nostdin can't run Golem's calls: it lacks stdin"),
        "{error}"
    );
    assert_eq!(world.calls(), Vec::<String>::new());
}

#[test]
fn a_provider_whose_check_fails_fails_the_start_with_its_reason() {
    let world = World::new();
    // A provider that answers `initialize`, then exits when the next request, `check`, comes.
    let script = world.root().join("dies-at-check");
    common::write_executable(
        &script,
        &format!(
            "#!/bin/sh\necho 'no credentials for this team' >&2\n\
             {{ IFS= read -r line; printf '%s\\n' \"$line\"; IFS= read -r line; }} | {:?} \"$@\"\n",
            fake_provider()
        ),
    );
    let config = world.config(&format!(
        "[providers.flaky]\ncommand = {:?}\n\n[golem]\njudge_calls = \"flaky\"\n\
         calls_image = \"registry.example/calls:1\"\n",
        script.display().to_string()
    ));
    world.run(&world.plan(), &[("EEVEE_CONFIG", config.to_str().unwrap())]);
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert!(error.contains("flaky"), "{error}");
    assert!(error.contains("no credentials for this team"), "{error}");
    assert!(error.contains("failed its check"), "{error}");
    assert_eq!(world.calls(), Vec::<String>::new());
}

#[test]
fn a_provider_that_never_answers_check_fails_the_start_with_its_no_response_reason() {
    let world = World::new();
    // A provider that answers `initialize` and never sees, so never answers, `check`.
    let script = world.root().join("silent-at-check");
    common::write_executable(
        &script,
        &format!(
            "#!/bin/sh\n\
             {{ IFS= read -r line; printf '%s\\n' \"$line\"; cat >/dev/null; }} | {:?} \"$@\"\n",
            fake_provider()
        ),
    );
    let config = world.config(&format!(
        "[providers.silent]\ncommand = {:?}\n\n[golem]\ndraft_calls = \"silent\"\n\
         calls_image = \"registry.example/calls:1\"\n",
        script.display().to_string()
    ));
    let started = Instant::now();
    world.run(
        &world.plan(),
        &[
            ("EEVEE_CONFIG", config.to_str().unwrap()),
            ("GOLEM_TEST_PROVIDER_CHECK_TIMEOUT", "1"),
            ("GOLEM_TEST_SWEEP_LIST_DEADLINE", "1"),
        ],
    );
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert!(
        error.contains("Provider silent failed its check"),
        "{error}"
    );
    assert!(error.contains("no_response"), "{error}");
    assert!(
        error.contains("didn't answer check within 1 seconds"),
        "{error}"
    );
    assert_eq!(world.calls(), Vec::<String>::new());
}

#[test]
fn kinds_naming_the_same_provider_share_one_provider_process() {
    let world = World::new();
    let starts = world.root().join("starts.log");
    let script = world.root().join("counting-provider");
    common::write_executable(
        &script,
        &format!(
            "#!/bin/sh\necho start >>{:?}\nexec {:?} \"$@\"\n",
            starts.display().to_string(),
            fake_provider()
        ),
    );
    let config = world.config(&format!(
        "[providers.fake]\ncommand = {:?}\n\n[golem]\ndraft_calls = \"fake\"\n\
         judge_calls = \"fake\"\ncalls_image = \"registry.example/calls:1\"\n",
        script.display().to_string()
    ));
    world.run(&world.plan(), &[("EEVEE_CONFIG", config.to_str().unwrap())]);
    // One start for the daemon's sweep of leftover environments, then one the experiment's draft
    // and judge calls share.
    assert_eq!(
        std::fs::read_to_string(&starts).unwrap_or_default(),
        "start\nstart\n",
        "{}",
        world.column("error")
    );
}

#[test]
fn with_no_config_every_call_runs_locally_as_before() {
    let world = World::new();
    // The harness clears the environment, so EEVEE_CONFIG is unset and the
    // config under the test's HOME doesn't exist.
    world.run(&world.plan(), &[]);
    assert_ran_locally(&world);
    assert!(!world.provider_state().exists());
}

#[test]
fn a_config_naming_no_provider_for_golem_runs_every_call_locally() {
    let world = World::new();
    let config = world.config(
        "default = \"local\"\n\n[providers.elsewhere]\ncommand = \"/nonexistent/provider\"\n\n\
         [whooper]\nreview = \"elsewhere\"\n\n[golem]\njudge_calls = \"local\"\n",
    );
    world.run(&world.plan(), &[("EEVEE_CONFIG", config.to_str().unwrap())]);
    assert_ran_locally(&world);
}

/// A Smol runtime whose image has Devin, written beside the world, and its path.
fn smol_runtime(world: &World) -> PathBuf {
    let root = world.root();
    let digest = format!("sha256:{}", "a".repeat(64));
    let runtime = root.join("runtime.json");
    write(
        runtime.clone(),
        &json!({"schema_version": "1", "workspace_root": root,
                "image": format!("ghcr.io/x/r@{digest}"), "image_digest": digest,
                "timeout_seconds": 60, "network_enabled": true,
                "environment_overrides": {"HOME": "/root", "PWD": "/workspace"},
                "executables": ["devin"]}),
    );
    runtime
}

/// The summary of `experiment-resume`'s estimate under `env`, after giving the ended experiment
/// a start's estimate, which the preview takes what the calls left may spend from.
fn resume_summary(world: &World, env: &[(&str, &str)]) -> String {
    world
        .db()
        .execute(
            "INSERT INTO experiment_events (experiment_id, sequence, at, phase, message, \
         details_json) SELECT ?1, MAX(sequence) + 1, '2026-12-04T00:00:00+00:00', \
         'cost_estimated', 'Estimated', ?2 FROM experiment_events WHERE experiment_id = ?1",
            (
                ID,
                json!({"summary": "", "calls": 0, "tokens": null, "usd": null, "priced_calls": 0,
                   "steps": [], "assumptions": []})
                .to_string(),
            ),
        )
        .unwrap();
    let mut env = env.to_vec();
    env.push(("PATH", world.path.as_str()));
    let printed = world
        .plugin
        .run_with(&["experiment-resume", "--item", ID, "--print"], &env);
    assert_eq!(printed.code, 0, "{}", printed.err);
    let request =
        std::fs::read_to_string(world.plugin.state().join("experiment-resume-request.json"))
            .unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    request["cost_estimate"]["summary"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Hands the ended experiment back to a daemon under `env`, as a resume does.
fn resume_with(world: &World, env: &[(&str, &str)]) {
    world
        .db()
        .execute(
            "UPDATE experiments SET status = 'pilot', stage_claim = NULL, error = NULL, \
         result = NULL WHERE experiment_id = ?",
            [ID],
        )
        .unwrap();
    let daemon = world.daemon(env);
    world.wait_for("the resumed experiment to finish", || world.finished());
    stop(daemon);
}

#[test]
fn resuming_after_the_config_moves_tool_calls_from_smol_to_a_provider_is_refused() {
    let world = World::new();
    let runtime = smol_runtime(&world);
    let runtime = runtime.to_str().unwrap();
    // On Smol, whose stand-in fails every machine, so the experiment fails.
    world.run(&world.tool_plan(), &[("SMOLMACHINES_RUNTIME", runtime)]);
    assert_eq!(world.column("status"), "failed");
    let config = world.config(&format!(
        "[providers.fake]\ncommand = {:?}\n\n[golem]\ntool_calls = \"fake\"\n\
         tools_image = \"registry.example/tools:1\"\n",
        fake_provider()
    ));
    let env = [
        ("EEVEE_CONFIG", config.to_str().unwrap()),
        ("SMOLMACHINES_RUNTIME", runtime),
    ];

    // The estimate keeps the tool-using calls on Smol and warns of the daemon's refusal.
    let summary = resume_summary(&world, &env);
    assert!(!summary.contains("tool-using calls on fake"), "{summary}");

    resume_with(&world, &env);
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert_eq!(
        error,
        "The tool-using calls' placement changed since the experiment started, from Smol on \
         this Mac to provider fake; they must run where the experiment started: restore the \
         eevee config, or start a new experiment"
    );
    assert!(
        summary.ends_with(&format!(" The resume will fail: {error}.")),
        "{summary}"
    );
}

#[test]
fn resuming_after_the_config_moves_tool_calls_from_a_provider_to_smol_is_refused() {
    let world = World::new();
    let runtime = smol_runtime(&world);
    let runtime = runtime.to_str().unwrap();
    let config = world.config(&format!(
        "[providers.fake]\ncommand = {:?}\n\n[golem]\ntool_calls = \"fake\"\n\
         tools_image = \"registry.example/tools:1\"\n",
        fake_provider()
    ));
    // On the provider, which holds no Devin secret, so the experiment fails.
    world.run(
        &world.tool_plan(),
        &[("EEVEE_CONFIG", config.to_str().unwrap())],
    );
    assert_eq!(world.column("status"), "failed");
    let pinned: Value = serde_json::from_str(&world.column("pinned_plan")).unwrap();
    assert_eq!(pinned["tools_provider"], "fake");
    assert_eq!(pinned["tools_image"], "registry.example/tools:1");
    let env = [("SMOLMACHINES_RUNTIME", runtime)];

    let summary = resume_summary(&world, &env);

    resume_with(&world, &env);
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert_eq!(
        error,
        "The tool-using calls' placement changed since the experiment started, from provider \
         fake to Smol on this Mac; they must run where the experiment started: restore the \
         eevee config, or start a new experiment"
    );
    assert!(
        summary.ends_with(&format!(" The resume will fail: {error}.")),
        "{summary}"
    );
    // Nothing ran on Smol.
    let smol = std::fs::read_to_string(world.bin.join("smol.log")).unwrap_or_default();
    assert!(!smol.contains("machine create"), "{smol}");
}

#[test]
fn resuming_after_the_config_changes_the_tool_calls_image_on_their_provider_is_refused() {
    let world = World::new();
    let config = |image: &str| {
        world.config(&format!(
            "[providers.fake]\ncommand = {:?}\n\n[golem]\ntool_calls = \"fake\"\n\
             tools_image = \"{image}\"\n",
            fake_provider()
        ))
    };
    let first = config("registry.example/tools:1");
    // On the provider, which holds no Devin secret, so the experiment fails.
    world.run(
        &world.tool_plan(),
        &[("EEVEE_CONFIG", first.to_str().unwrap())],
    );
    assert_eq!(world.column("status"), "failed");
    let pinned: Value = serde_json::from_str(&world.column("pinned_plan")).unwrap();
    assert_eq!(pinned["tools_image"], "registry.example/tools:1");
    let second = config("registry.example/tools:2");
    let env = [("EEVEE_CONFIG", second.to_str().unwrap())];

    let summary = resume_summary(&world, &env);

    resume_with(&world, &env);
    assert_eq!(world.column("status"), "failed");
    let error = world.column("error");
    assert_eq!(
        error,
        "The tool-using calls' image on provider fake changed since the experiment started, \
         from registry.example/tools:1 to registry.example/tools:2; they must run where the \
         experiment started: restore [golem] tools_image in the eevee config, or start a new \
         experiment"
    );
    // The preview warned of the same refusal.
    assert!(
        summary.ends_with(&format!(" The resume will fail: {error}.")),
        "{summary}"
    );
}
