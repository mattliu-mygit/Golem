//! Tool-using calls on a provider: with `[golem] tool_calls` naming `golem-fake-provider`, which
//! offers no snapshots here, each call runs in an environment made from `tools_image`, holding the
//! arm's skill read-only at /skill and only its own item's files at /in; its answer comes back
//! from /out/answer.json by `get`. Devin's login is the environment's `DEVIN_CREDS` secret, never
//! a command's environment, and the call's transcript is redacted of it. No Smol runtime is set,
//! or a broken one, which a provider's calls ignore. The fake runs commands on the Mac with the Mac's absolute paths and maps only `cwd`,
//! `put`, and `get` into the environment's root, so the stand-in `devin` reads and writes under
//! `$FAKE_PROVIDER_ROOT`. A wrapper records every request Golem sends the fake.

mod common;

use eevee_os::spawn::Spawn;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use common::Plugin;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stand-in for `devin`. Tool-free judge calls run on the Mac (no `FAKE_PROVIDER_ROOT`) and
/// score labels A and B. A tool-using call runs only in a fake provider environment: it checks
/// the login eevee wrote from the `DEVIN_CREDS` secret, which eevee unsets for Devin, records the item it found, every file
/// under /in, the skill's text, and whether the skill file or folder is writable, copies the
/// environment's `meta.json` beside it, writes a transcript that prints its environment and the
/// login file, as an agent with a shell could, and answers in /out/answer.json, with the login's
/// token when `leak-answer` is beside it. With `fail-loud` beside it, it prints the login and its
/// token on stdout and stderr and exits 7 instead; with `answer-folder` or `answer-link`, its
/// /out/answer.json is a folder holding the login file, or a link to it. With `race` (or
/// `race-fail`, which then exits 9) beside it, it leaves children running that keep printing the
/// login and, a second later, copy the login file over its answer.
/// With `hold` beside it, a tool-using call notes `held` and waits instead.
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
    --export) export="$arg" ;;
  esac
  prev="$arg"
done
if [ -z "$FAKE_PROVIDER_ROOT" ]; then
  [ -n "$export" ] && printf '{"session_id": "judge", "steps": []}' >"$export"
  echo judge >>"$dir/calls.log"
  echo '{"A": {"reasoning": 3}, "B": {"reasoning": 4}}'
  exit 0
fi
root="${FAKE_PROVIDER_ROOT:?runs only in a fake provider environment}"
login="$root$HOME/.local/share/devin/credentials.toml"
if [ -n "$DEVIN_CREDS" ] || [ "$(cat "$login")" != 'windsurf_api_key = "env-token-from-the-secret"' ]; then
  echo "no login at $login, or DEVIN_CREDS still set" >&2; exit 3
fi
token=$(sed -n 's/.*"\(.*\)".*/\1/p' "$login")
if [ -e "$dir/fail-loud" ]; then
  echo "out: $DEVIN_CREDS $token"
  echo "err: $DEVIN_CREDS $token" >&2
  exit 7
fi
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
leak=$( { env; cat "$login"; } | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' | tr -d '\t\r' | awk '{printf "%s\\n", $0}')
printf '{"schema_version": "ATIF-v1.7", "session_id": "tool-%s", "steps": [{"message": "%s"}]}' "$item" "$leak" >"$root$export"
reply="draft of $item"
if [ -e "$dir/leak-answer" ]; then
  reply="$reply with $token"
fi
if [ -e "$dir/answer-folder" ]; then
  mkdir -p "$root/out/answer.json"
  cp "$login" "$root/out/answer.json/"
elif [ -e "$dir/answer-link" ]; then
  ln -s "$login" "$root/out/answer.json"
else
  printf '{"reply": "%s"}' "$reply" >"$root/out/answer.json"
fi
if [ -e "$dir/race" ] || [ -e "$dir/race-fail" ]; then
  echo "early $token" >&2
  (
    i=0
    while [ $i -lt 60 ]; do
      echo "late $DEVIN_CREDS $token"
      echo "late $DEVIN_CREDS $token" >&2
      sleep 0.05
      i=$((i + 1))
    done
  ) &
  (sleep 1; cp "$login" "$root/out/answer.json") &
  [ -e "$dir/race-fail" ] && exit 9
fi
echo draft >>"$dir/calls.log"
"#;

const ID: &str = "exp-remote-tools";
const IMAGE: &str = "registry.example/golem-tools:1";
/// The `DEVIN_CREDS` secret's value, which only the fake provider holds: a login whose token
/// differs from the Mac's.
const SECRET: &str = "windsurf_api_key = \"env-token-from-the-secret\"";
/// The token in SECRET.
const SECRET_TOKEN: &str = "env-token-from-the-secret";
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
             tee -a \"$dir/requests.log\" | {:?} \"$@\" | tee -a \"$dir/responses.log\"\n",
            env!("CARGO_BIN_EXE_golem-fake-provider")
        );
        let path = common::fake_bin(&root, &[("devin", FAKE_DEVIN), ("provider", &wrapper)]);
        std::fs::write(
            root.join("eevee.toml"),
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
        self.daemon_with(&[])
    }

    /// The daemon with the stand-ins, the fake provider offering no snapshots, and `more`.
    fn daemon_with(&self, more: &[(&str, &str)]) -> Child {
        let config = self.root().join("eevee.toml");
        let state = self.provider_state();
        let mut env = vec![
            ("PATH", self.path.as_str()),
            ("FAKE_PROVIDER_STATE", state.to_str().unwrap()),
            ("FAKE_PROVIDER_SECRET_DEVIN_CREDS", SECRET),
            ("FAKE_PROVIDER_CAPABILITIES", r#"{"snapshots":false}"#),
            ("EEVEE_CONFIG", config.to_str().unwrap()),
        ];
        env.extend_from_slice(more);
        let child = self
            .plugin
            .command(&["daemon"], &env)
            .stderr(std::process::Stdio::null())
            .spawn_locked()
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
        self.run_with(&[]);
    }

    /// `run`, with more variables for the daemon.
    fn run_with(&self, more: &[(&str, &str)]) {
        let daemon = self.daemon_with(more);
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

    /// Each failed draft call's ID and recorded error.
    fn errors(&self) -> Vec<(String, String)> {
        let db = self.db();
        let mut statement = db
            .prepare(
                "SELECT call_id, result_json FROM experiment_calls \
                 WHERE experiment_id = ? AND status = 'failed' AND call_id LIKE 'draft/%' \
                 ORDER BY call_id",
            )
            .unwrap();
        statement
            .query_map([ID], |row| {
                let result: String = row.get(1)?;
                let result: Value = serde_json::from_str(&result).unwrap_or_default();
                Ok((
                    row.get(0)?,
                    result["error"].as_str().unwrap_or_default().to_string(),
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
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

    /// Every message between Golem and the fake, as the wrapper recorded them, with each base64
    /// field (a tar put or got, a command's output) decoded beside its line.
    fn provider_messages(&self) -> String {
        use base64::Engine;
        fn decoded(value: &Value, into: &mut String) {
            match value {
                Value::Object(fields) => {
                    for (key, field) in fields {
                        if key.ends_with("base64")
                            && let Some(text) = field.as_str()
                        {
                            let bytes = base64::engine::general_purpose::STANDARD
                                .decode(text)
                                .unwrap();
                            into.push_str(&String::from_utf8_lossy(&bytes));
                        }
                        decoded(field, into);
                    }
                }
                Value::Array(items) => items.iter().for_each(|item| decoded(item, into)),
                _ => {}
            }
        }
        let mut all = String::new();
        for log in ["requests.log", "responses.log"] {
            for line in std::fs::read_to_string(self.bin.join(log))
                .unwrap_or_default()
                .lines()
            {
                all.push_str(line);
                all.push('\n');
                decoded(&serde_json::from_str(line).unwrap(), &mut all);
            }
        }
        all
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
        serde_json::from_slice(&self.transcript_bytes(item, arm)).unwrap()
    }

    /// The archived transcript of `arm`'s draft of `item`, as its bytes.
    fn transcript_bytes(&self, item: &str, arm: &str) -> Vec<u8> {
        let archive = self
            .plugin
            .state()
            .join("archives")
            .join(format!("{ID}.tar.xz"));
        let output = std::process::Command::new("/usr/bin/tar")
            .arg("-xOJf")
            .arg(&archive)
            .arg(format!("./transcripts/draft/{item}/{arm}/a1-1.json"))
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
fn a_tool_using_call_runs_in_an_environment_of_its_own_and_reads_only_its_files() {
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

    // Each call's environment came from the image itself: no snapshot was made or used.
    let creates = world.sent("create");
    assert_eq!(creates.len(), 4, "one environment per call: {creates:?}");
    assert!(world.sent("snapshot").is_empty());
    for create in &creates {
        assert!(create["from_snapshot"].is_null(), "{create}");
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
        // The install's owner id, made on first use in its state folder.
        let owner = labels["owner"].as_str().unwrap();
        assert!(
            owner.len() == 16 && owner.bytes().all(|b| b.is_ascii_hexdigit()),
            "{labels}"
        );
        let kept = std::fs::read_to_string(world.plugin.state().join("provider-owner")).unwrap();
        assert_eq!(owner, kept.trim());
    }
    let used = world.environments_used();
    assert_eq!(used.len(), 4, "one environment per call");
    for meta in &used {
        assert_eq!(
            meta["definition"]["lifetime_seconds"],
            600 + 1800 + 300,
            "the 10-minute setup budget, Devin's 30 minutes, and 5 minutes"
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
    // Neither the secret nor the Mac's stored login is in any message either way.
    let messages = world.provider_messages();
    assert!(messages.contains("exec/output") || messages.contains("tar_base64"));
    assert!(!messages.contains(SECRET_TOKEN));
    assert!(!messages.contains("mac-login-never-sent"));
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

#[test]
fn a_transcript_is_redacted_of_the_login_the_environment_holds() {
    let world = World::new();
    std::fs::write(world.bin.join("leak-answer"), "").unwrap();
    world.run();

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    // Redacted in the environment, before Golem got anything: no message held the login.
    let messages = world.provider_messages();
    assert!(messages.contains("[redacted]"));
    assert!(!messages.contains(SECRET_TOKEN));
    for (call, answer) in world.answers() {
        if let Some(item) = call
            .strip_prefix("draft/")
            .and_then(|rest| rest.split('/').next())
        {
            assert_eq!(
                answer["reply"],
                format!("draft of {item} with [redacted]"),
                "{call}"
            );
        }
    }
    for item in ["i1", "i2"] {
        for arm in ["base", "labeled"] {
            let text = String::from_utf8(world.transcript_bytes(item, arm)).unwrap();
            // The agent printed its environment and the login file: both held the secret.
            assert!(text.contains("FAKE_PROVIDER_ROOT"), "{text}");
            assert!(text.contains("[redacted]"), "{text}");
            assert!(!text.contains(SECRET_TOKEN), "{item} {arm}: {text}");
        }
    }
}

#[test]
fn a_tool_call_on_a_provider_needs_no_devin_login_on_the_mac() {
    // The environment signs Devin in from the provider's secret.
    let world = World::new();
    std::fs::remove_file(
        world
            .root()
            .join("home/.local/share/devin/credentials.toml"),
    )
    .unwrap();
    world.run();

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    assert_eq!(world.tool_calls().len(), 4);
    // The export still comes back redacted, in the environment, of the login it held.
    let text = String::from_utf8(world.transcript_bytes("i1", "base")).unwrap();
    assert!(text.contains("[redacted]"), "{text}");
    assert!(!text.contains(SECRET_TOKEN), "{text}");
}

#[test]
fn a_broken_smol_runtime_doesnt_touch_tool_calls_on_a_provider() {
    let world = World::new();
    let runtime = world.root().join("runtime.json");
    std::fs::write(&runtime, "{}").unwrap();
    world.run_with(&[("SMOLMACHINES_RUNTIME", runtime.to_str().unwrap())]);

    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    assert_eq!(world.tool_calls().len(), 4);
    for meta in world.environments_used() {
        assert_eq!(meta["definition"]["lifetime_seconds"], 600 + 1800 + 300);
        assert_eq!(meta["definition"]["resources"]["memory"], "4096Mi");
    }
}

#[test]
fn a_failing_agents_output_reaches_golem_only_redacted() {
    let world = World::new();
    std::fs::write(world.bin.join("fail-loud"), "").unwrap();
    world.run();

    assert_eq!(world.column("status"), "failed");
    let errors = world.errors();
    assert!(!errors.is_empty());
    for (call, error) in &errors {
        assert!(error.contains("devin exited 7"), "{call}: {error}");
        assert!(error.contains("[redacted]"), "{call}: {error}");
        assert!(!error.contains(SECRET_TOKEN), "{call}: {error}");
    }
    assert!(!world.column("error").contains(SECRET_TOKEN));
    assert!(!world.provider_messages().contains(SECRET_TOKEN));
    assert_eq!(world.leftovers(), Vec::<String>::new());
}

#[test]
fn an_answer_that_is_a_link_or_a_folder_fails_the_call_and_nothing_is_fetched() {
    for marker in ["answer-link", "answer-folder"] {
        let world = World::new();
        std::fs::write(world.bin.join(marker), "").unwrap();
        world.run();

        assert_eq!(world.column("status"), "failed", "{marker}");
        let errors = world.errors();
        assert!(!errors.is_empty(), "{marker}");
        for (call, error) in &errors {
            assert!(
                error.contains("the call's files could not be read without Devin's login"),
                "{marker} {call}: {error}"
            );
        }
        let messages = world.provider_messages();
        assert!(!messages.contains(SECRET_TOKEN), "{marker}");
        assert!(
            !messages.contains("\"method\":\"get\""),
            "{marker}: nothing was fetched"
        );
        assert_eq!(world.leftovers(), Vec::<String>::new(), "{marker}");
    }
}

/// Runs the experiment with `marker` beside the stand-in, whose children keep printing the login
/// and copy it over the answer after the agent ends, and checks the login reached Golem nowhere.
fn what_a_child_the_agent_left_running_writes_never_reaches_golem(marker: &str) -> World {
    let world = World::new();
    std::fs::write(world.bin.join(marker), "").unwrap();
    world.run();

    let messages = world.provider_messages();
    assert!(!messages.contains(SECRET_TOKEN), "{marker}");
    assert!(
        !messages.contains("\"method\":\"get\""),
        "{marker}: nothing was fetched"
    );
    assert!(!world.column("error").contains(SECRET_TOKEN), "{marker}");
    assert_eq!(world.leftovers(), Vec::<String>::new(), "{marker}");
    world
}

#[test]
fn what_a_child_the_agent_left_running_writes_after_the_agent_ends_never_reaches_golem() {
    let world = what_a_child_the_agent_left_running_writes_never_reaches_golem("race");
    // The answer Golem used is the one the agent wrote, read before the child replaced it.
    assert_eq!(world.column("status"), "done", "{}", world.column("error"));
    for (call, answer) in world.answers() {
        if let Some(item) = call
            .strip_prefix("draft/")
            .and_then(|r| r.split('/').next())
        {
            assert_eq!(answer["reply"], format!("draft of {item}"), "{call}");
        }
    }
}

#[test]
fn what_a_child_of_a_failed_agent_writes_after_it_ends_never_reaches_golem() {
    let world = what_a_child_the_agent_left_running_writes_never_reaches_golem("race-fail");
    assert_eq!(world.column("status"), "failed");
    let errors = world.errors();
    assert!(!errors.is_empty());
    for (call, error) in &errors {
        assert!(error.contains("devin exited 9"), "{call}: {error}");
        assert!(!error.contains(SECRET_TOKEN), "{call}: {error}");
    }
}
