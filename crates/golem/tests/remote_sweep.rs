//! Provider environments a call never deleted, because a provider or the daemon died mid-call:
//! a daemon's start deletes the ones its install owns (the random id in
//! `<state>/provider-owner`) on every provider the eevee config (`EEVEE_CONFIG`) names for a
//! Golem kind of call, and leaves another install's and another product's alone, even when both
//! installs' run databases have the same path. Experiments wait for the sweep's lists. And the
//! estimate an experiment's start shows says where each kind of call runs. The providers are
//! `golem-fake-provider`, each with its state in a temporary folder.

mod common;

use eevee_os::spawn::Spawn;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::Plugin;
use eevee_sandbox::client::Provider;
use eevee_sandbox::types::{CreateRequest, EnvironmentDefinition, Network, Resources};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The owner tag Golem gives the run database `db`, which names its Smol machines: eight hex
/// digits of the SHA-256 of its canonical path (`smol::machine::owner_tag`). Provider
/// environments no longer carry it.
fn owner_tag(db: &Path) -> String {
    let path = db.canonicalize().unwrap();
    hex::encode(&Sha256::digest(path.to_string_lossy().as_bytes())[..4])
}

/// The fake provider with its state in `state`.
fn provider(state: &Path) -> Provider {
    Provider::spawn(
        &[env!("CARGO_BIN_EXE_golem-fake-provider").to_string()],
        &json!({}),
        &[(
            "FAKE_PROVIDER_STATE".to_string(),
            state.display().to_string(),
        )],
    )
    .unwrap()
}

/// Creates an environment carrying `labels` on the fake provider with its state in `state`.
fn create(state: &Path, labels: &[(&str, &str)], key: &str) {
    let labels: BTreeMap<String, String> = labels
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    provider(state)
        .create(&CreateRequest {
            definition: EnvironmentDefinition {
                image: "registry.example/golem-calls:1".into(),
                install: None,
                workdir: "/workspace".into(),
                resources: Resources {
                    cpu: "1".into(),
                    memory: "1Gi".into(),
                },
                lifetime_seconds: 3600,
                network: Network::Off,
                secrets: Vec::new(),
                services: None,
            },
            labels,
            idempotency_key: key.into(),
            from_snapshot: None,
        })
        .unwrap();
}

/// The `experiment` label of every environment on the fake provider with its state in `state`.
fn experiments_left(state: &Path) -> Vec<String> {
    let mut left: Vec<String> = provider(state)
        .list(&BTreeMap::new())
        .unwrap()
        .into_iter()
        .map(|listed| listed.labels["experiment"].clone())
        .collect();
    left.sort();
    left
}

/// A daemon this test started, killed when dropped so a failing test doesn't leave it running.
struct Daemon(std::process::Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts the daemon with `env`, its stderr going to `log`.
fn daemon(plugin: &Plugin, env: &[(&str, &str)], log: &Path) -> Daemon {
    Daemon(
        plugin
            .command(&["daemon"], env)
            .stderr(std::fs::File::create(log).unwrap())
            .spawn_locked()
            .unwrap(),
    )
}

impl Daemon {
    /// Stops the daemon as Prompting Time does and waits for it.
    fn stop(mut self) {
        // SAFETY: signals the daemon this test started.
        unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
        let _ = self.0.wait();
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// How many environments `log` says the daemon deleted.
fn deleted(log: &Path) -> usize {
    read(log)
        .lines()
        .filter(|line| line.contains("deleted leftover environment"))
        .count()
}

/// The labels of a Golem draft call's environment of `owner`'s for `experiment`.
fn golem_labels(owner: &str, experiment: &str) -> Vec<(&'static str, String)> {
    vec![
        ("owner", owner.to_string()),
        ("product", "golem".to_string()),
        ("experiment", experiment.to_string()),
        ("kind", "draft".to_string()),
        ("job", "draft_calls".to_string()),
    ]
}

fn create_with(state: &Path, labels: Vec<(&str, String)>, key: &str) {
    let labels: Vec<(&str, &str)> = labels.iter().map(|(k, v)| (*k, v.as_str())).collect();
    create(state, &labels, key);
}

fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_daemon_start_deletes_its_own_leftover_environments_and_not_another_owners() {
    let plugin = Plugin::new();
    let root = plugin.folder.path().to_path_buf();
    let path = common::fake_bin(&root, &[]);
    // This install's owner id, as an earlier start left it.
    let owner = "0123456789abcdef".to_string();
    std::fs::create_dir_all(plugin.state()).unwrap();
    std::fs::write(plugin.state().join("provider-owner"), format!("{owner}\n")).unwrap();
    let fake = env!("CARGO_BIN_EXE_golem-fake-provider");
    // Draft calls name a provider with no table, which the sweep skips; judge calls run on
    // `first` and tool-using calls on `second`, each a fake with state of its own; `unused` is
    // named for another product.
    let (first, second, unused) = (root.join("first"), root.join("second"), root.join("unused"));
    let second_command = root.join("bin/second");
    let unused_command = root.join("bin/unused");
    for (command, state) in [(&second_command, &second), (&unused_command, &unused)] {
        common::write_executable(
            command,
            &format!("#!/bin/sh\nFAKE_PROVIDER_STATE={state:?} exec {fake:?} \"$@\"\n"),
        );
    }
    let config = root.join("eevee.toml");
    std::fs::write(
        &config,
        format!(
            "[providers.first]\ncommand = {fake:?}\n\n\
             [providers.second]\ncommand = {:?}\n\n\
             [providers.unused]\ncommand = {:?}\n\n\
             [golem]\ndraft_calls = \"nowhere\"\njudge_calls = \"first\"\n\
             tool_calls = \"second\"\n\n\
             [whooper]\nreviews = \"unused\"\n",
            second_command.display().to_string(),
            unused_command.display().to_string(),
        ),
    )
    .unwrap();
    let ours = |experiment: &str| golem_labels(&owner, experiment);
    create_with(&first, ours("exp-old"), "a");
    create_with(&first, ours("exp-old-2"), "b");
    // Labeled with the run database's path tag, as environments were before install ids: that
    // tag isn't this install's.
    create_with(
        &first,
        golem_labels(&owner_tag(&plugin.db()), "exp-theirs"),
        "c",
    );
    let mut whooper = ours("exp-whooper");
    whooper[1].1 = "whooper".into();
    create_with(&first, whooper, "d");
    create_with(&second, ours("exp-tools"), "e");
    create_with(&unused, ours("exp-unused"), "f");

    let log = root.join("daemon.log");
    let config = config.display().to_string();
    let first_state = first.display().to_string();
    let running = daemon(
        &plugin,
        &[
            ("PATH", path.as_str()),
            ("EEVEE_CONFIG", config.as_str()),
            ("FAKE_PROVIDER_STATE", first_state.as_str()),
        ],
        &log,
    );
    wait_for("the daemon to log its 3 deletes and serve", || {
        deleted(&log) == 3 && read(&log).contains("serving")
    });
    running.stop();
    let logged = read(&log);
    assert_eq!(deleted(&log), 3, "{logged}");
    assert_eq!(experiments_left(&first), ["exp-theirs", "exp-whooper"]);
    assert_eq!(experiments_left(&second), Vec::<String>::new());
    // The unusable setting is logged and the other kinds' providers are swept anyway.
    assert!(
        logged.contains(
            "golem daemon: can't sweep leftover environments: [golem] draft_calls is unusable:"
        ),
        "{logged}"
    );
    // Another product's provider isn't Golem's to sweep.
    assert_eq!(experiments_left(&unused), ["exp-unused"]);
}

#[test]
fn two_installs_sharing_a_provider_and_a_database_path_never_sweep_each_others_environments() {
    // Two Macs with the same username and default run database path: one database path here,
    // each install with a state folder of its own, and one provider account (one fake's state).
    let plugin = Plugin::new();
    let root = plugin.folder.path().to_path_buf();
    let path = common::fake_bin(&root, &[]);
    let shared = root.join("shared");
    let config = root.join("eevee.toml");
    std::fs::write(
        &config,
        format!(
            "[providers.shared]\ncommand = {:?}\n\n\
             [providers.broken]\ncommand = \"/nonexistent/broken-provider\"\n\n\
             [golem]\ndraft_calls = \"shared\"\njudge_calls = \"shared\"\n\
             tool_calls = \"broken\"\n",
            env!("CARGO_BIN_EXE_golem-fake-provider")
        ),
    )
    .unwrap();
    let (config, shared_state) = (config.display().to_string(), shared.display().to_string());
    let install = |name: &str| {
        let state = root.join(name);
        let log = root.join(format!("{name}.log"));
        let state_text = state.display().to_string();
        let running = daemon(
            &plugin,
            &[
                ("PATH", path.as_str()),
                ("EEVEE_CONFIG", config.as_str()),
                ("FAKE_PROVIDER_STATE", shared_state.as_str()),
                ("XDG_STATE_HOME", state_text.as_str()),
            ],
            &log,
        );
        (running, state.join("golem/provider-owner"), log)
    };
    // Each install's first start makes its owner id.
    let mut owners = Vec::new();
    for name in ["mac-a", "mac-b"] {
        let (running, owner, log) = install(name);
        wait_for("the owner id and the broken provider's failure", || {
            owner.exists()
                && read(&log)
                    .contains("golem daemon: provider broken: can't sweep leftover environments:")
        });
        running.stop();
        owners.push(read(&owner).trim().to_string());
    }
    let (a, b) = (&owners[0], &owners[1]);
    assert_ne!(a, b);
    for owner in &owners {
        assert!(
            owner.len() == 16 && owner.bytes().all(|b| b.is_ascii_hexdigit()),
            "{owner}"
        );
        assert_ne!(*owner, owner_tag(&plugin.db()));
    }
    // A's call is in flight; B left one behind.
    create_with(&shared, golem_labels(a, "exp-in-flight"), "a");
    create_with(&shared, golem_labels(b, "exp-left"), "b");
    let (running, owner, log) = install("mac-b");
    wait_for("B's leftover to go", || {
        experiments_left(&shared) == ["exp-in-flight"] && deleted(&log) == 1
    });
    running.stop();
    assert_eq!(read(&owner).trim(), b, "the id is kept");
    assert_eq!(experiments_left(&shared), ["exp-in-flight"]);
    // A's next start deletes its own.
    let (running, _, log) = install("mac-a");
    wait_for("A's leftover to go", || {
        experiments_left(&shared).is_empty() && deleted(&log) == 1
    });
    running.stop();
}

#[test]
fn experiments_wait_for_the_sweeps_lists() {
    let plugin = Plugin::bare();
    let root = plugin.folder.path().to_path_buf();
    let path = common::fake_bin(&root, &[]);
    // The provider starts only once the gate file exists, so the sweep can't list before then.
    let gate = root.join("gate");
    // Opens the gate however the test ends, so no waiting wrapper outlives it.
    struct Opens(PathBuf);
    impl Drop for Opens {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, "");
        }
    }
    let _opens = Opens(gate.clone());
    let gated = root.join("bin/gated");
    common::write_executable(
        &gated,
        &format!(
            "#!/bin/sh\nwhile [ ! -e {:?} ]; do sleep 0.05; done\nexec {:?} \"$@\"\n",
            gate.display().to_string(),
            env!("CARGO_BIN_EXE_golem-fake-provider")
        ),
    );
    let config = root.join("eevee.toml");
    std::fs::write(
        &config,
        format!(
            "[providers.gated]\ncommand = {:?}\n\n[golem]\ndraft_calls = \"gated\"\n\
             judge_calls = \"gated\"\ncalls_image = \"registry.example/calls:1\"\n",
            gated.display().to_string()
        ),
    )
    .unwrap();
    let (config, state) = (
        config.display().to_string(),
        root.join("fake-provider").display().to_string(),
    );
    let env = [
        ("PATH", path.as_str()),
        ("EEVEE_CONFIG", config.as_str()),
        ("FAKE_PROVIDER_STATE", state.as_str()),
    ];
    // An experiment waiting for a daemon, as `experiment-start` leaves it.
    let created = plugin.run_with(&["experiment-new"], &env).json();
    let id = created["experiment_id"].as_str().unwrap().to_string();
    plugin.sql(&format!(
        "UPDATE experiments SET status = 'pilot' WHERE experiment_id = '{id}'"
    ));
    let claimed = || {
        rusqlite::Connection::open(plugin.db())
            .unwrap()
            .query_row(
                "SELECT status != 'pilot' OR stage_claim IS NOT NULL FROM experiments \
                 WHERE experiment_id = ?",
                [&id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
    };
    let log = root.join("daemon.log");
    let _running = daemon(&plugin, &env, &log);
    wait_for("the daemon to serve", || read(&log).contains("serving"));
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        !claimed(),
        "claimed before the sweep listed: {}",
        read(&log)
    );
    std::fs::write(&gate, "").unwrap();
    wait_for("the experiment to be claimed", claimed);
}

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Item i1 in tune with its answer, a fixed split, and the base and candidate arms' skills, in
/// the experiment's folder.
fn fill(folder: &Path) {
    let item = json!({"id": "i1", "source": "slack", "at": "2026-11-01T12:00:00Z",
                      "situation": "Should we ship?"});
    write(folder.join("data/items/i1.json"), &item.to_string());
    let answer = json!({"id": "i1", "real": "Reply"});
    write(folder.join("data/answers/i1.json"), &answer.to_string());
    let lists = r#"{"dev":[],"test":[],"tune":["i1"]}"#;
    let mut split: Value = serde_json::from_str(lists).unwrap();
    split["sha256"] = json!(hex::encode(Sha256::digest(lists)));
    split["fixed_at"] = json!("2026-12-01T00:00:00Z");
    write(folder.join("data/split.json"), &split.to_string());
    for arm in ["base", "candidate"] {
        write(
            folder.join(format!("skills/{arm}/SKILL.md")),
            &format!("{arm}: write plainly.\n"),
        );
    }
}

/// A Devin draft step, with tools when `tools`, and a Devin judge step.
fn plan(tools: bool) -> String {
    json!({
        "question": "Do labeled examples help?",
        "dataset": "data",
        "split": "tune",
        "arms": [{"id": "base", "skill_dir": "skills/base"},
                 {"id": "candidate", "skill_dir": "skills/candidate"}],
        "steps": [
            {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
            {"name": "explore", "type": "custom", "provider": "devin", "model": "m",
             "tools": tools, "prompt": "Weigh {{draft.reply}}",
             "schema": {"type": "object", "properties": {"why": {}}}},
            {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
             "judges": 1, "metrics": ["reasoning"]},
        ],
        "primary_metric": "reasoning",
        "pilot_items": 1,
    })
    .to_string()
}

#[test]
fn the_estimate_names_where_each_kind_runs() {
    let plugin = Plugin::bare();
    let root = plugin.folder.path().to_path_buf();
    let path = common::fake_bin(&root, &[]);
    let config = root.join("eevee.toml");
    let config_text = config.display().to_string();
    let env = [
        ("PATH", path.as_str()),
        ("EEVEE_CONFIG", config_text.as_str()),
    ];
    // An estimate reads where calls run without starting a provider, so these can't start.
    let place = |golem: &str| {
        std::fs::write(
            &config,
            format!(
                "[providers.coreweave]\ncommand = \"/nonexistent/coreweave-provider\"\n\n\
                 [providers.elsewhere]\ncommand = \"/nonexistent/elsewhere-provider\"\n\n\
                 [golem]\n{golem}calls_image = \"registry.example/calls:1\"\n\
                 tools_image = \"registry.example/tools:1\"\n"
            ),
        )
        .unwrap();
    };
    let created = plugin.run_with(&["experiment-new"], &env).json();
    let id = created["experiment_id"].as_str().unwrap().to_string();
    fill(Path::new(created["folder"].as_str().unwrap()));
    let estimate = |revision: u32, tools: bool| {
        let revision = revision.to_string();
        let planned = plugin
            .run_with(
                &[
                    "experiment-plan",
                    "--item",
                    &id,
                    "--revision",
                    &revision,
                    &plan(tools),
                ],
                &env,
            )
            .json();
        assert_eq!(planned["problems"], json!([]), "{planned}");
        planned["cost_estimate"].clone()
    };

    place("draft_calls = \"coreweave\"\njudge_calls = \"coreweave\"\ntool_calls = \"elsewhere\"\n");
    let placed = estimate(1, true);
    let summary = placed["summary"].as_str().unwrap();
    assert!(
        summary.ends_with(
            " Where calls run: drafts and judges on coreweave, tool-using calls on elsewhere; \
             what the providers charge for their environments' time isn't estimated."
        ),
        "{summary}"
    );
    assert!(!summary.contains("Smol"), "{summary}");
    let explore = &placed["steps"][1];
    assert_eq!(explore["usd"], Value::Null);
    assert!(
        explore["billing"]
            .as_str()
            .unwrap()
            .starts_with("uses tools: an agent in an environment on elsewhere takes"),
        "{explore}"
    );

    // Kinds left local run on this Mac; a sandbox's time is never priced.
    place("judge_calls = \"coreweave\"\n");
    let partly = estimate(2, false);
    let summary = partly["summary"].as_str().unwrap();
    assert!(
        summary.ends_with(
            " Where calls run: drafts on this Mac, judges on coreweave; what coreweave charges \
             for its environments' time isn't estimated."
        ),
        "{summary}"
    );
    assert_eq!(summary.matches('$').count(), 0, "{summary}");

    // With every call on this Mac the estimate says nothing about where calls run.
    place("");
    let local = estimate(3, false);
    assert!(
        !local["summary"]
            .as_str()
            .unwrap()
            .contains("Where calls run"),
        "{local}"
    );
}
