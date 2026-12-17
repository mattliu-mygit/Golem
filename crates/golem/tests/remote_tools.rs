//! Tool-using calls on a provider: with `[golem] tool_calls` naming `golem-fake-provider`, each
//! warm environment is made from `tools_image` and snapshotted, and each call runs in an
//! environment made from that snapshot, holding the arm's skill read-only at /skill and only its
//! own item's files at /in; its answer comes back from /out/answer.json by `get`. Devin's login
//! is the environment's `DEVIN_CREDS` secret and never a command's environment. No Smol runtime
//! is set. The fake runs commands on the Mac with the Mac's absolute paths and maps only `cwd`,
//! `put`, and `get` into the environment's root, so the stand-in `devin` reads and writes under
//! `$FAKE_PROVIDER_ROOT`. A wrapper records every request Golem sends the fake.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use common::Plugin;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stand-in for `devin`. Tool-free judge calls run on the Mac (`--prompt-file`) and score
/// labels A and B. A tool-using call (`-p`) runs only in a fake provider environment: it checks
/// the login the call wrote from the `DEVIN_CREDS` secret, records the item it found, every file
/// under /in, the skill's text, and whether the skill file or folder is writable, copies the
/// environment's `meta.json` beside it, writes a transcript, and answers in /out/answer.json.
/// With `hold` beside it, a tool-using call notes `held` and waits instead.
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
    --export) export="$arg" ;;
  esac
  prev="$arg"
done
if [ -n "$prompt" ]; then
  [ -n "$export" ] && printf '{"session_id": "judge", "steps": []}' >"$export"
  echo judge >>"$dir/calls.log"
  echo '{"A": {"reasoning": 3}, "B": {"reasoning": 4}}'
  exit 0
fi
root="${FAKE_PROVIDER_ROOT:?runs only in a fake provider environment}"
login="$HOME/.local/share/devin/credentials.toml"
if [ "$(cat "$login")" != "$DEVIN_CREDS" ]; then echo "no login at $login" >&2; exit 3; fi
item=$(cd "$root/in/items" && ls | sed 's/\.json$//')
seen=$(cd "$root/in" && find . -type f | sort | tr '\n' ' ')
skill=$(cat "$root/skill/SKILL.md")
writable=""
[ -w "$root/skill/SKILL.md" ] && writable="$writable file"
[ -w "$root/skill" ] && writable="$writable folder"
echo "$item|$seen|$skill|$writable" >>"$dir/tools.log"
cp "$root/../meta.json" "$dir/meta-$$.json"
if [ -e "$dir/hold" ]; then
  touch "$dir/held"
  sleep 600
fi
mkdir -p "$(dirname "$root$export")" "$root/out"
printf '{"schema_version": "ATIF-v1.7", "session_id": "tool-%s", "steps": []}' "$item" >"$root$export"
printf '{"reply": "draft of %s"}' "$item" >"$root/out/answer.json"
echo draft >>"$dir/calls.log"
"#;

const ID: &str = "exp-remote-tools";
const IMAGE: &str = "registry.example/golem-tools:1";
/// The `DEVIN_CREDS` secret's value, which only the fake provider holds.
const SECRET: &str = "devin-login-from-the-secret";
/// The Mac's stored Devin login, which Golem reads for the hosts and for redaction only.
const MAC_LOGIN: &str = "windsurf_api_key = \"mac-login-never-sent\"\n";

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
    /// Two items in a fixed tune split, the base and labeled arms' skills, the Mac's Devin login,
    /// and a config placing tool-using calls on the fake provider through a wrapper that records
    /// each request in requests.log and gives commands a home of their own.
    fn new() -> World {
        let plugin = Plugin::bare();
        let root = plugin.folder.path().to_path_buf();
        for arm in ["base", "labeled"] {
            let skill = root.join("skills").join(arm);
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(skill.join("SKILL.md"), format!("{arm} skill")).unwrap();
        }
        for item in ["i1", "i2"] {
            write(
                root.join(format!("data/items/{item}.json")),
                &json!({"id": item, "source": "slack", "at": "2026-11-01T12:00:00Z",
                        "situation": "Should we ship?"}),
            );
            write(
                root.join(format!("data/answers/{item}.json")),
                &json!({"id": item, "real": "The real reply"}),
            );
        }
        let lists = r#"{"dev":[],"test":[],"tune":["i1","i2"]}"#;
        let mut split: Value = serde_json::from_str(lists).unwrap();
        split["sha256"] = json!(hex::encode(Sha256::digest(lists.as_bytes())));
        split["fixed_at"] = json!("2026-12-01T00:00:00Z");
        write(root.join("data/split.json"), &split);
        let login = root.join("home/.local/share/devin");
        std::fs::create_dir_all(&login).unwrap();
        std::fs::write(login.join("credentials.toml"), MAC_LOGIN).unwrap();
        let wrapper = format!(
            "#!/bin/sh\ndir=$(cd \"$(dirname \"$0\")\" && pwd)\nmkdir -p \"$dir/guest-home\"\n\
             HOME=\"$dir/guest-home\"\nexport HOME\n\
             tee -a \"$dir/requests.log\" | {:?} \"$@\"\n",
            env!("CARGO_BIN_EXE_golem-fake-provider")
        );
        let path = common::fake_bin(&root, &[("devin", FAKE_DEVIN), ("provider", &wrapper)]);
        std::fs::write(
            root.join("execution-providers.toml"),
            format!(
                "[providers.fake]\ncommand = {:?}\n\n[golem]\ntool_calls = \"fake\"\n\
                 tools_image = {IMAGE:?}\n",
                root.join("bin/provider").display().to_string()
            ),
        )
        .unwrap();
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

    /// A tool-using Devin draft step and a tool-free Devin judge step, one item in the pilot.
    fn plan(&self) -> Value {
        let skill = |arm: &str| self.root().join("skills").join(arm).display().to_string();
        json!({
            "question": "Do labeled examples help?",
            "dataset": self.root().join("data").display().to_string(),
            "split": "tune",
            "arms": [{"id": "base", "skill_dir": skill("base")},
                     {"id": "labeled", "skill_dir": skill("labeled")}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m",
                 "tools": true},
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

    fn daemon(&self) -> Child {
        let config = self.root().join("execution-providers.toml");
        let state = self.provider_state();
        let env = [
            ("PATH", self.path.as_str()),
            ("FAKE_PROVIDER_STATE", state.to_str().unwrap()),
            ("FAKE_PROVIDER_SECRET_DEVIN_CREDS", SECRET),
            ("EXECUTION_PROVIDERS_CONFIG", config.to_str().unwrap()),
        ];
        let child = self
            .plugin
            .command(&["daemon"], &env)
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        self.daemons.borrow_mut().push(child.id());
        child
    }

    fn wait_for(&self, what: &str, within: Duration, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + within;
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
        self.wait_for("the experiment tables", Duration::from_secs(60), || {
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

    /// Runs the plan to its end and stops the daemon.
    fn run(&self) {
        let daemon = self.daemon();
        self.start();
        self.wait_for("the experiment to finish", Duration::from_secs(120), || {
            self.finished()
        });
        stop(daemon);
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

    /// What each tool-using call found: its item, the files under /in, the skill's text, and
    /// which of the skill's file and folder were writable; sorted.
    fn tool_calls(&self) -> Vec<String> {
        let mut found: Vec<String> = std::fs::read_to_string(self.bin.join("tools.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        found.sort();
        found
    }

    /// Each succeeded call's answer, by call ID.
    fn answers(&self) -> Vec<(String, Value)> {
        let db = self.db();
        let mut statement = db
            .prepare(
                "SELECT call_id, result_json FROM experiment_calls \
                 WHERE experiment_id = ? AND status = 'succeeded' ORDER BY call_id",
            )
            .unwrap();
        statement
            .query_map([ID], |row| {
                let result: String = row.get(1)?;
                let result: Value = serde_json::from_str(&result).unwrap_or_default();
                Ok((row.get(0)?, result["answer"].clone()))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// The `meta.json` of every environment a tool-using call ran in.
    fn environments_used(&self) -> Vec<Value> {
        std::fs::read_dir(&self.bin)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("meta-"))
            .map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).unwrap()).unwrap())
            .collect()
    }

    /// Every request Golem sent the fake, as the wrapper recorded it.
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.bin.join("requests.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The params of every request with `method`.
    fn sent(&self, method: &str) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|request| request["method"] == method)
            .map(|request| request["params"].clone())
            .collect()
    }

    /// The fake's environments and snapshots that still exist, and folders it couldn't remove.
    fn leftovers(&self) -> Vec<String> {
        ["envs", "snapshots", "trash"]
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

    /// The archived transcript of `arm`'s draft of `item`.
    fn transcript(&self, item: &str, arm: &str) -> Value {
        let archive = self
            .plugin
            .state()
            .join("archives")
            .join(format!("{ID}.tar.xz"));
        let output = std::process::Command::new("/usr/bin/tar")
            .arg("-xOJf")
            .arg(&archive)
            .arg(format!("./transcripts/draft/{item}/{arm}/a1-1.json"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn stop(mut child: Child) {
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let _ = child.wait();
}

#[test]
fn a_tool_using_call_runs_in_a_branch_of_the_warm_environment_and_reads_only_its_files() {
    let world = World::new();
    world.run();

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    assert_eq!(
        world.calls(),
        ["draft", "draft", "draft", "draft", "judge", "judge"]
    );
    // Each call saw its own item's file and nothing else at /in, and its arm's skill at /skill,
    // whose file and folder it couldn't write.
    assert_eq!(
        world.tool_calls(),
        [
            "i1|./items/i1.json |base skill|",
            "i1|./items/i1.json |labeled skill|",
            "i2|./items/i2.json |base skill|",
            "i2|./items/i2.json |labeled skill|",
        ]
    );
    let drafts: Vec<(String, Value)> = world
        .answers()
        .into_iter()
        .filter(|(call, _)| call.starts_with("draft/"))
        .collect();
    assert_eq!(drafts.len(), 4, "{drafts:?}");
    for (call, answer) in &drafts {
        let item = call.split('/').nth(1).unwrap();
        assert_eq!(answer["reply"], format!("draft of {item}"), "{call}");
    }
    assert_eq!(world.transcript("i2", "labeled")["session_id"], "tool-i2");

    // One warm environment per arm's skill folder, made from the image and snapshotted; each call
    // ran in an environment made from its arm's snapshot.
    let creates = world.sent("create");
    let (warm, branches): (Vec<&Value>, Vec<&Value>) = creates
        .iter()
        .partition(|create| create["from_snapshot"].is_null());
    assert_eq!(warm.len(), 2, "{creates:?}");
    assert_eq!(branches.len(), 4, "{creates:?}");
    assert_eq!(world.sent("snapshot").len(), 2);
    let from: BTreeSet<String> = branches
        .iter()
        .map(|create| create["from_snapshot"].as_str().unwrap().to_string())
        .collect();
    let deleted: BTreeSet<String> = world
        .sent("delete_snapshot")
        .iter()
        .map(|params| params["snapshot_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(from.len(), 2, "{from:?}");
    assert_eq!(from, deleted, "each warm snapshot is deleted at the end");
    for create in &creates {
        let definition = &create["definition"];
        assert_eq!(definition["image"], IMAGE);
        assert_eq!(definition["secrets"], json!(["DEVIN_CREDS"]));
        assert_eq!(
            definition["network"],
            json!({"mode": "allow", "hosts": ["api.devin.ai", "app.devin.ai"]})
        );
        let labels = &create["labels"];
        assert_eq!(labels["product"], "golem");
        assert_eq!(labels["experiment"], ID);
        assert_eq!(labels["kind"], "tool");
        assert_eq!(labels["job"], "tool_calls");
        let owner = labels["owner"].as_str().unwrap();
        assert!(
            owner.len() == 8 && owner.bytes().all(|b| b.is_ascii_hexdigit()),
            "{labels}"
        );
    }
    for create in &warm {
        assert_eq!(create["definition"]["lifetime_seconds"], 24 * 60 * 60);
    }
    let used = world.environments_used();
    assert_eq!(used.len(), 4, "one environment per call");
    for meta in &used {
        assert_eq!(
            meta["definition"]["lifetime_seconds"],
            1800 + 300,
            "the default tool-using timeout plus 5 minutes"
        );
    }
    assert_eq!(world.leftovers(), Vec::<String>::new());
}

#[test]
fn the_login_never_appears_in_an_exec_environment() {
    let world = World::new();
    world.run();

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    let execs = world.sent("exec");
    assert!(!execs.is_empty());
    for exec in &execs {
        let env = exec["env"].as_object().cloned().unwrap_or_default();
        assert!(!env.contains_key("DEVIN_CREDS"), "{exec}");
    }
    // The call's first commands write the login from the secret, with no login in their env.
    assert!(
        execs.iter().any(|exec| exec["argv"]
            .to_string()
            .contains(".local/share/devin/credentials.toml")),
        "{execs:?}"
    );
    for create in world.sent("create") {
        assert_eq!(create["definition"]["secrets"], json!(["DEVIN_CREDS"]));
    }
    // Neither the secret nor the Mac's stored login crosses to the provider in any request.
    let sent = std::fs::read_to_string(world.bin.join("requests.log")).unwrap();
    assert!(!sent.contains(SECRET));
    assert!(!sent.contains("mac-login-never-sent"));
}

#[test]
fn cancelling_an_experiment_deletes_every_environment_and_snapshot() {
    let world = World::new();
    std::fs::write(world.bin.join("hold"), "").unwrap();
    let daemon = world.daemon();
    world.start();
    let held = world.bin.join("held");
    world.wait_for("a call in flight", Duration::from_secs(120), || {
        held.exists()
    });
    assert!(!world.leftovers().is_empty());

    world.plugin.run(&["experiment-cancel", "--item", ID]);
    world.wait_for(
        "every environment and snapshot to be deleted",
        Duration::from_secs(10),
        || world.leftovers().is_empty(),
    );
    world.wait_for("the experiment to end", Duration::from_secs(60), || {
        world.finished()
    });
    stop(daemon);
    assert_eq!(world.column("status"), "cancelled");
    assert!(world.calls().is_empty(), "no call answered");
}
