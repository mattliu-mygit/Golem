//! Provider environments a call never deleted, because a provider or the daemon died mid-call:
//! a daemon's start deletes the ones its run database owns on every provider the eevee config
//! (`EEVEE_CONFIG`) names for a Golem kind of call, and leaves another owner's and another
//! product's alone. And the estimate an experiment's start shows says where each kind of call
//! runs. The providers are `golem-fake-provider`, each with its state in a temporary folder.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::Plugin;
use eevee_sandbox::client::Provider;
use eevee_sandbox::types::{CreateRequest, EnvironmentDefinition, Network, Resources};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The owner tag Golem gives the run database `db`: eight hex digits of the SHA-256 of its
/// canonical path (`smol::machine::owner_tag`).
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
    let owner = owner_tag(&plugin.db());
    let fake = env!("CARGO_BIN_EXE_golem-fake-provider");
    // Draft calls on `first`, judge calls on `second`, each a fake with state of its own, and
    // tool-using calls on `broken`, which can't start; `unused` is named for another product.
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
             [providers.broken]\ncommand = \"/nonexistent/broken-provider\"\n\n\
             [golem]\ndraft_calls = \"first\"\njudge_calls = \"second\"\n\
             tool_calls = \"broken\"\n\n\
             [whooper]\nreviews = \"unused\"\n",
            second_command.display().to_string(),
            unused_command.display().to_string(),
        ),
    )
    .unwrap();
    let ours = |experiment: &str, kind: &str| {
        vec![
            ("owner", owner.clone()),
            ("product", "golem".to_string()),
            ("experiment", experiment.to_string()),
            ("kind", kind.to_string()),
            ("job", format!("{kind}_calls")),
        ]
    };
    let create_with = |state: &Path, labels: Vec<(&str, String)>, key: &str| {
        let labels: Vec<(&str, &str)> = labels.iter().map(|(k, v)| (*k, v.as_str())).collect();
        create(state, &labels, key);
    };
    create_with(&first, ours("exp-old", "draft"), "a");
    create_with(&first, ours("exp-old-2", "draft"), "b");
    let mut theirs = ours("exp-theirs", "draft");
    theirs[0].1 = "0badbeef".into();
    create_with(&first, theirs, "c");
    let mut whooper = ours("exp-whooper", "draft");
    whooper[1].1 = "whooper".into();
    create_with(&first, whooper, "d");
    create_with(&second, ours("exp-judged", "judge"), "e");
    create_with(&unused, ours("exp-unused", "draft"), "f");

    let log = root.join("daemon.log");
    let config = config.display().to_string();
    let first_state = first.display().to_string();
    let daemon = plugin
        .command(
            &["daemon"],
            &[
                ("PATH", path.as_str()),
                ("EEVEE_CONFIG", config.as_str()),
                ("FAKE_PROVIDER_STATE", first_state.as_str()),
            ],
        )
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut daemon = Daemon(daemon);
    let logged = || std::fs::read_to_string(&log).unwrap_or_default();
    wait_for("the sweep on both providers", || {
        experiments_left(&first) == ["exp-theirs", "exp-whooper"]
            && experiments_left(&second).is_empty()
    });
    wait_for("the daemon to serve", || logged().contains("serving"));
    // SAFETY: stops the daemon this test started.
    unsafe { libc::kill(daemon.0.id() as i32, libc::SIGTERM) };
    let _ = daemon.0.wait();
    let logged = logged();
    assert_eq!(
        logged
            .lines()
            .filter(|line| line.contains("deleted leftover environment"))
            .count(),
        3,
        "{logged}"
    );
    assert!(
        logged.contains("golem daemon: provider broken: can't sweep leftover environments:"),
        "{logged}"
    );
    // Another product's provider isn't Golem's to sweep.
    assert_eq!(experiments_left(&unused), ["exp-unused"]);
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
