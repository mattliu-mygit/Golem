//! Draft and judge calls on a provider: with `[golem] draft_calls` and `judge_calls` naming
//! `golem-fake-provider`, which offers no snapshots here, each call runs in an environment made
//! from `calls_image`, gets its files by `put` (eevee's run folder, `/tmp/eevee-run-<random>`),
//! and sends Devin's export back only through the login's redaction; every environment is
//! deleted by the end. The fake runs commands on the Mac with the Mac's absolute paths and maps
//! only `cwd`, `put`, and `get` into the environment's root, so the stand-in `devin` reads and
//! writes under `$FAKE_PROVIDER_ROOT`.

mod common;

use eevee_os::spawn::Spawn;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use common::Plugin;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stand-in for `devin -p` that runs only in a fake provider's environment. It checks the
/// login eevee's login step wrote from the `DEVIN_CREDS` secret under the run's home there
/// against `expected-login` beside it (Devin runs with the secret's variable unset), reads the
/// prompt the run `put` into the environment, copies the environment's `meta.json` beside it,
/// and answers:
/// a judge prompt ("Real answer:") gets scores for labels A and B, a draft writes its export
/// (`export-bytes` beside it, when present, pads it to that many bytes of message) and gets a
/// reply. A draft finding `kill-once` beside it removes it and kills the provider instead; one
/// finding `leak` writes the login into its export, as an agent reading its login file could;
/// one finding `export-link` makes its export a link to the login.
const FAKE_DEVIN: &str = r#"#!/bin/sh
dir=${0%/*}
case "$1" in
  --version) echo 'devin 3000.11.234 (0a1b2c3)'; exit 0 ;;
  rm|list) echo "$1" >>"$dir/local.log"; exit 1 ;;
esac
root="${FAKE_PROVIDER_ROOT:?runs only in a fake provider environment}"
login="$root$HOME/.local/share/devin/credentials.toml"
if ! cmp -s "$dir/expected-login" "$login"; then echo "no login at $login" >&2; exit 3; fi
prev=""
for arg in "$@"; do
  case "$prev" in
    --prompt-file) prompt="$root$arg" ;;
    --export) export="$root$arg" ;;
  esac
  prev="$arg"
done
cp "$root/../meta.json" "$dir/meta-$$.json"
if case "$(cat "$prompt")" in *'Real answer:'*) true ;; *) false ;; esac; then
  echo judge >>"$dir/calls.log"
  echo '{"A": {"reasoning": 3}, "B": {"reasoning": 4}}'
  exit 0
fi
if [ -e "$dir/kill-once" ]; then
  rm -f "$dir/kill-once"
  kill -9 "$PPID"
  sleep 2
  exit 1
fi
if [ -e "$dir/export-bytes" ]; then
  printf '{"session_id":"s","steps":[{"message":"' >"$export"
  head -c "$(cat "$dir/export-bytes")" /dev/zero | tr '\0' x >>"$export"
  printf '"}]}' >>"$export"
elif [ -e "$dir/export-link" ]; then
  ln -s "$login" "$export"
elif [ -e "$dir/leak" ]; then
  printf '{"session_id":"s","steps":[{"message":"login %s"}]}' "$(cat "$login")" >"$export"
else
  printf '{"session_id":"s","steps":[]}' >"$export"
fi
echo draft >>"$dir/calls.log"
echo '{"reply": "a draft"}'
"#;

const ID: &str = "exp-remote";
const IMAGE: &str = "registry.example/golem-calls:1";
const SECRET: &str = "devin-login-from-the-secret";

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
    /// One item in a fixed tune split, the base and labeled arms' skills, and a config placing
    /// draft and judge calls on the fake provider.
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
        let path = common::fake_bin(&root, &[("devin", FAKE_DEVIN)]);
        std::fs::write(root.join("bin/expected-login"), SECRET).unwrap();
        World::place_on(&root, env!("CARGO_BIN_EXE_golem-fake-provider"));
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

    /// Writes the config placing draft and judge calls on the provider `command` starts.
    fn place_on(root: &Path, command: &str) {
        std::fs::write(
            root.join("eevee.toml"),
            format!(
                "[providers.fake]\ncommand = {command:?}\n\n[golem]\ndraft_calls = \"fake\"\n\
                 judge_calls = \"fake\"\ncalls_image = {IMAGE:?}\n"
            ),
        )
        .unwrap();
    }

    /// Puts the fake behind a wrapper that records every message either way in requests.log
    /// and responses.log beside it. A provider killed mid-call leaves the wrapper waiting, so the
    /// dying test doesn't use it.
    fn record_messages(&self) {
        let wrapper = format!(
            "#!/bin/sh\ndir=$(cd \"$(dirname \"$0\")\" && pwd)\n\
             tee -a \"$dir/requests.log\" | {:?} \"$@\" | tee -a \"$dir/responses.log\"\n",
            env!("CARGO_BIN_EXE_golem-fake-provider")
        );
        let provider = self.bin.join("provider");
        common::write_executable(&provider, &wrapper);
        World::place_on(self.root(), provider.to_str().unwrap());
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

    fn provider_state(&self) -> PathBuf {
        self.root().join("fake-provider")
    }

    fn env(&self) -> Vec<(String, String)> {
        let config = self.root().join("eevee.toml");
        vec![
            ("PATH".into(), self.path.clone()),
            (
                "FAKE_PROVIDER_STATE".into(),
                self.provider_state().display().to_string(),
            ),
            ("FAKE_PROVIDER_SECRET_DEVIN_CREDS".into(), SECRET.into()),
            // Golem uses no snapshots, so a provider without them runs every call.
            (
                "FAKE_PROVIDER_CAPABILITIES".into(),
                r#"{"snapshots":false}"#.into(),
            ),
            ("EEVEE_CONFIG".into(), config.display().to_string()),
        ]
    }

    fn daemon(&self) -> Child {
        let env = self.env();
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let child = self
            .plugin
            .command(&["daemon"], &env)
            .stderr(std::process::Stdio::null())
            .spawn_locked()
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

    /// Hands the plan to the running daemon as `experiment-start` does: pilot, unclaimed.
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

    /// The model calls the stand-in `devin` answered, sorted.
    fn calls(&self) -> Vec<String> {
        let mut calls: Vec<String> = std::fs::read_to_string(self.bin.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        calls.sort();
        calls
    }

    /// Each recorded call's ID, status, and error.
    fn recorded_calls(&self) -> Vec<(String, String, String)> {
        let db = self.db();
        let mut statement = db
            .prepare(
                "SELECT call_id, status, result_json FROM experiment_calls WHERE experiment_id = ? \
                 ORDER BY call_id",
            )
            .unwrap();
        statement
            .query_map([ID], |row| {
                let result: String = row.get(2)?;
                let result: Value = serde_json::from_str(&result).unwrap_or_default();
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    result["error"].as_str().unwrap_or_default().to_string(),
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// The `meta.json` of every environment a stand-in ran in.
    fn environments_used(&self) -> Vec<Value> {
        std::fs::read_dir(&self.bin)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("meta-"))
            .map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).unwrap()).unwrap())
            .collect()
    }

    /// The fake's environments and snapshots that still exist.
    fn leftovers(&self) -> Vec<String> {
        ["envs", "snapshots"]
            .iter()
            .flat_map(|kind| {
                std::fs::read_dir(self.provider_state().join(kind))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(move |entry| format!("{kind}/{}", entry.file_name().to_string_lossy()))
            })
            .collect()
    }

    /// The archived transcript of `arm`'s draft of i1.
    fn transcript(&self, arm: &str) -> Vec<u8> {
        let archive = self
            .plugin
            .state()
            .join("archives")
            .join(format!("{ID}.tar.xz"));
        let output = std::process::Command::new("/usr/bin/tar")
            .arg("-xOJf")
            .arg(&archive)
            .arg(format!("./transcripts/draft/i1/{arm}/a1-1.json"))
            .output_locked()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }
}

fn stop(mut child: Child) {
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let _ = child.wait();
}

#[test]
fn a_draft_and_a_judge_run_in_fake_provider_environments_and_leave_none() {
    let world = World::new();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    assert_eq!(world.calls(), ["draft", "draft", "judge"]);
    let transcript: Value = serde_json::from_slice(&world.transcript("base")).unwrap();
    assert_eq!(
        transcript["session_id"], "s",
        "Devin's export came back by get"
    );
    assert!(
        !world.bin.join("local.log").exists(),
        "no Devin command ran on the Mac"
    );
    assert_eq!(world.leftovers(), Vec::<String>::new());

    let used = world.environments_used();
    assert_eq!(used.len(), 3, "one environment per call");
    let mut kinds: Vec<&str> = used
        .iter()
        .map(|meta| meta["labels"]["kind"].as_str().unwrap())
        .collect();
    kinds.sort();
    assert_eq!(kinds, ["draft", "draft", "judge"]);
    for meta in &used {
        let labels = &meta["labels"];
        assert_eq!(labels["product"], "golem");
        assert_eq!(labels["experiment"], ID);
        // The install's owner id, made on first use in its state folder.
        let owner = labels["owner"].as_str().unwrap();
        assert!(
            owner.len() == 16 && owner.bytes().all(|b| b.is_ascii_hexdigit()),
            "{labels}"
        );
        let kept = std::fs::read_to_string(world.plugin.state().join("provider-owner")).unwrap();
        assert_eq!(owner, kept.trim());
        let definition = &meta["definition"];
        assert_eq!(definition["image"], IMAGE);
        assert_eq!(definition["secrets"], json!(["DEVIN_CREDS"]));
        assert_eq!(
            definition["network"],
            json!({"mode": "allow", "hosts": ["api.devin.ai", "app.devin.ai"]})
        );
        assert_eq!(
            definition["lifetime_seconds"],
            600 + 360 + 300,
            "the 10-minute setup budget, the CLI's 360 s, and 5 minutes"
        );
    }
}

#[test]
fn a_provider_that_dies_mid_call_fails_the_call_retryably_and_resume_reruns_it() {
    let world = World::new();
    std::fs::write(world.bin.join("kill-once"), "").unwrap();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the pilot to fail", || world.finished());

    assert_eq!(world.column("status"), "failed");
    let failed: Vec<(String, String, String)> = world
        .recorded_calls()
        .into_iter()
        .filter(|(_, status, _)| status == "failed")
        .collect();
    assert!(!failed.is_empty(), "{:?}", world.recorded_calls());
    let (call, _, error) = failed
        .iter()
        .find(|(call, _, _)| call.starts_with("draft/"))
        .expect("a draft failed");
    assert!(
        error.contains("error_category=retryable_process_error"),
        "{call}: {error}"
    );
    assert!(error.contains("provider fake"), "{call}: {error}");
    assert!(error.contains("no_response"), "{call}: {error}");

    let env = world.env();
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let resume = |tail: &[&str]| {
        let mut args = vec!["experiment-resume", "--item", ID];
        args.extend(tail);
        world.plugin.run_with(&args, &env)
    };
    let fingerprint = resume(&["--print"]).fingerprint();
    let resumed = resume(&["--expect", &fingerprint]).json();
    assert_eq!(resumed["status"], "pilot");
    world.wait_for("the resumed experiment to finish", || world.finished());
    stop(daemon);

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    assert!(world.calls().contains(&"judge".to_string()));
}

#[test]
fn an_export_eevee_cant_read_back_fails_the_call_as_a_process_error() {
    let world = World::new();
    std::fs::write(world.bin.join("export-link"), "").unwrap();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the pilot to fail", || world.finished());
    stop(daemon);

    assert_eq!(world.column("status"), "failed");
    let (call, _, error) = world
        .recorded_calls()
        .into_iter()
        .find(|(call, status, _)| call.starts_with("draft/") && status == "failed")
        .expect("a draft failed");
    // Not a CLI that exited without a result: eevee couldn't read its output back.
    assert!(
        error.contains("error_category=process_error") && error.contains("error=unreadable"),
        "{call}: {error}"
    );
    assert!(
        error.contains("couldn't be read without its login"),
        "{call}: {error}"
    );
    assert!(!error.contains(SECRET), "{call}: {error}");
    assert_eq!(world.leftovers(), Vec::<String>::new());
}

#[test]
fn a_large_devin_export_comes_back_whole() {
    let world = World::new();
    let bytes = 20 * 1024 * 1024;
    std::fs::write(world.bin.join("export-bytes"), bytes.to_string()).unwrap();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    let expected = r#"{"session_id":"s","steps":[{"message":""}]}"#.len() + bytes;
    for arm in ["base", "labeled"] {
        assert_eq!(world.transcript(arm).len(), expected, "{arm}");
    }
    assert_eq!(world.leftovers(), Vec::<String>::new());
}

#[test]
fn a_devin_export_is_redacted_of_the_login_before_it_leaves_the_environment() {
    use base64::Engine;
    let world = World::new();
    world.record_messages();
    std::fs::write(world.bin.join("leak"), "").unwrap();
    let daemon = world.daemon();
    world.start();
    world.wait_for("the experiment to finish", || world.finished());
    stop(daemon);

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    for arm in ["base", "labeled"] {
        let transcript: Value = serde_json::from_slice(&world.transcript(arm)).unwrap();
        assert_eq!(
            transcript["steps"][0]["message"], "login [redacted]",
            "{arm}"
        );
    }
    // No message between Golem and the provider held the login, a tar's contents included.
    for log in ["requests.log", "responses.log"] {
        let text = std::fs::read_to_string(world.bin.join(log)).unwrap();
        assert!(!text.contains(SECRET), "{log}");
        for line in text.lines() {
            let message: Value = serde_json::from_str(line).unwrap();
            for field in ["tar_base64", "data_base64"] {
                let encoded = message["params"][field]
                    .as_str()
                    .or(message["result"][field].as_str());
                if let Some(encoded) = encoded {
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .unwrap();
                    assert!(
                        !String::from_utf8_lossy(&bytes).contains(SECRET),
                        "{log}: {field}"
                    );
                }
            }
        }
    }
}
