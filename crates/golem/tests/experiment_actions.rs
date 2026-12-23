//! The experiment plugin actions through the binary: create an experiment, fix its plan through
//! the problems `experiment-plan` names, start it through Prompting Time's confirmation, watch,
//! cancel, and resume it; `skill-install`'s backup, write, and undo; and attaching and removing
//! an agent's chart view. No daemon runs here, so no model is called.

mod common;

use std::path::{Path, PathBuf};

use common::Plugin;
use serde_json::{Value, json};

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Items i1 to i3 in tune and i4 in dev, each with its answer, a fixed split, and the base and
/// candidate arms' skills, in the experiment's folder.
fn fill(folder: &Path) {
    for n in 1..=4 {
        let item = json!({"id": format!("i{n}"), "source": "slack",
                          "at": format!("2026-11-0{n}T12:00:00Z"),
                          "situation": format!("Should we ship {n}?")});
        write(
            folder.join(format!("data/items/i{n}.json")),
            &item.to_string(),
        );
        let answer = json!({"id": format!("i{n}"), "real": format!("Reply {n}")});
        write(
            folder.join(format!("data/answers/i{n}.json")),
            &answer.to_string(),
        );
    }
    // The split's digest is the SHA-256 of its lists as sorted, compact JSON.
    let lists = r#"{"dev":["i4"],"test":[],"tune":["i1","i2","i3"]}"#;
    let mut split: Value = serde_json::from_str(lists).unwrap();
    split["sha256"] = json!(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(lists)));
    split["fixed_at"] = json!("2026-12-01T00:00:00Z");
    write(folder.join("data/split.json"), &split.to_string());
    for arm in ["base", "candidate"] {
        write(
            folder.join(format!("skills/{arm}/SKILL.md")),
            &format!("{arm}: write plainly.\n"),
        );
    }
}

fn plan(primary_metric: &str) -> String {
    json!({
        "question": "Do labeled examples help?",
        "dataset": "data",
        "split": "tune",
        "arms": [{"id": "base", "skill_dir": "skills/base"},
                 {"id": "candidate", "skill_dir": "skills/candidate"}],
        "steps": [
            {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
            {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
             "judges": 2, "metrics": ["reasoning"]},
        ],
        "primary_metric": primary_metric,
        "pilot_items": 1,
    })
    .to_string()
}

fn codes(printed: &Value) -> Vec<&str> {
    printed["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["code"].as_str().unwrap())
        .collect()
}

#[test]
fn an_experiment_is_planned_through_its_problems_then_started_cancelled_and_resumed() {
    let plugin = Plugin::bare();
    let created = plugin
        .run(&["experiment-new", "--question", "Do labeled examples help?"])
        .json();
    let id = created["experiment_id"].as_str().unwrap().to_string();
    let folder = PathBuf::from(created["folder"].as_str().unwrap());
    assert_eq!(folder, plugin.state().join("experiments").join(&id));
    assert!(folder.join("data/items").is_dir() && folder.join("skills").is_dir());
    assert_eq!(
        (
            &created["status"],
            &created["plan_revision"],
            &created["valid"]
        ),
        (&json!("draft"), &json!(1), &json!(false))
    );
    assert_eq!(
        created["plan"]["dataset"],
        json!(folder.join("data").display().to_string())
    );
    assert!(codes(&created).contains(&"missing_model"), "{created}");
    fill(&folder);

    // A plan with a problem is saved, relative paths resolved, and the problem is named.
    let first = plugin
        .run(&[
            "experiment-plan",
            "--item",
            &id,
            "--revision",
            "1",
            &plan("wording"),
        ])
        .json();
    assert_eq!(
        (&first["plan_revision"], &first["valid"]),
        (&json!(2), &json!(false))
    );
    assert_eq!(codes(&first), ["unknown_primary_metric"]);
    assert_eq!(
        first["plan"]["arms"][1]["skill_dir"],
        json!(folder.join("skills/candidate").display().to_string())
    );
    // A write at the revision read before it loses the compare-and-swap.
    let stale = plugin.run(&[
        "experiment-plan",
        "--item",
        &id,
        "--revision",
        "1",
        &plan("x"),
    ]);
    assert_eq!(stale.code, 10, "{}", stale.err);
    assert!(
        stale
            .err
            .contains("plan revision conflict: expected 1, current 2")
    );
    let fixed = plugin
        .run(&[
            "experiment-plan",
            "--item",
            &id,
            "--revision",
            "2",
            &plan("reasoning"),
        ])
        .json();
    assert_eq!(
        (&fixed["plan_revision"], &fixed["valid"], &fixed["problems"]),
        (&json!(3), &json!(true), &json!([]))
    );
    // A valid plan has its cost estimate; Devin steps have tokens but no dollars.
    let estimate = &fixed["cost_estimate"];
    assert_eq!(
        (
            &estimate["calls"],
            &estimate["priced_calls"],
            &estimate["usd"]
        ),
        (&json!(12), &json!(0), &Value::Null)
    );
    assert!(
        estimate["summary"]
            .as_str()
            .unwrap()
            .ends_with("; 12 are billed by Devin in ACUs, not estimated."),
        "{estimate}"
    );
    assert_eq!(
        first["cost_estimate"],
        Value::Null,
        "a plan with problems has none"
    );
    let read = plugin.run(&["experiment-plan", "--item", &id]).json();
    assert_eq!(read["plan"], fixed["plan"]);

    // Start confirms first; a dataset change after the confirmation asks again.
    let start = |tail: &[&str]| {
        let mut args = vec!["experiment-start", "--item", id.as_str(), "--revision", "3"];
        args.extend(tail);
        plugin.run(&args)
    };
    let fingerprint = start(&["--print"]).fingerprint();
    let request =
        std::fs::read_to_string(plugin.state().join("experiment-start-request.json")).unwrap();
    assert!(request.contains(&format!("\"experiment_id\": \"{id}\"")));
    assert!(request.contains("12 model calls"), "{request}");
    // The preview shows the estimate, labeled as one, with its breakdown and assumptions.
    let previewed: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(previewed["cost_estimate"], estimate.clone());
    assert!(request.contains("\"summary\": \"Estimate, not a quote: 12 model calls, about "));
    assert!(request.contains("\"assumptions\": ["));
    let status = plugin.run(&["experiment-status", "--item", &id]).json();
    assert_eq!(status["status"], "draft");
    write(
        folder.join("data/answers/i1.json"),
        r#"{"id": "i1", "real": "Changed"}"#,
    );
    assert_eq!(start(&["--expect", &fingerprint]).code, 13);
    let fingerprint = start(&["--print"]).fingerprint();
    // A process a chat's agent started (eevee-chat's host sets EEVEE_CHAT_AGENT in its session)
    // can't confirm, so the user starts the experiment on the page.
    let expect = [
        "experiment-start",
        "--item",
        id.as_str(),
        "--revision",
        "3",
        "--expect",
        &fingerprint,
    ];
    for chat in ["0123456789abcdef0123456789abcdef", ""] {
        let refused = plugin.run_with(&expect, &[("EEVEE_CHAT_AGENT", chat)]);
        assert_eq!(refused.code, 1, "{}", refused.err);
        assert!(
            refused.err.contains("an agent started this"),
            "{}",
            refused.err
        );
    }
    let status = plugin.run(&["experiment-status", "--item", &id]).json();
    assert_eq!(status["status"], "draft");
    let started = plugin.run(&expect).json();
    assert_eq!(
        started,
        json!({"format": 1, "experiment_id": id, "status": "pilot",
               "route": format!("/hillclimbs/{id}")})
    );

    let status = plugin.run(&["experiment-status", "--item", &id]).json();
    assert_eq!(
        (
            &status["status"],
            &status["progress"],
            &status["event_count"]
        ),
        (&json!("pilot"), &Value::Null, &json!(1))
    );
    // The start records the estimate it confirmed, which the experiment's status shows.
    assert_eq!(status["events"][0]["phase"], "cost_estimated");
    assert_eq!(status["cost_estimate"], estimate.clone());
    assert_eq!(status["cost_actual"], Value::Null);
    assert_eq!(status["question"], "Do labeled examples help?");
    // Only a draft's plan changes or starts, and there is no result yet.
    let late = plugin.run(&[
        "experiment-plan",
        "--item",
        &id,
        "--revision",
        "3",
        &plan("x"),
    ]);
    assert_eq!(late.code, 10, "{}", late.err);
    assert!(late.err.contains("only a draft's plan can change"));
    assert_eq!(start(&["--print"]).code, 1);
    let results = plugin.run(&["experiment-results", "--item", &id]);
    assert_eq!(results.code, 1);
    assert!(results.err.contains("it has no result yet"));

    let cancelled = plugin.run(&["experiment-cancel", "--item", &id]).json();
    assert_eq!(cancelled["status"], "cancelled");
    let resume = |tail: &[&str]| {
        let mut args = vec!["experiment-resume", "--item", id.as_str()];
        args.extend(tail);
        plugin.run(&args)
    };
    let fingerprint = resume(&["--print"]).fingerprint();
    let request =
        std::fs::read_to_string(plugin.state().join("experiment-resume-request.json")).unwrap();
    let previewed: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(
        previewed["cost_estimate"]["calls"],
        json!(12),
        "no call succeeded, so a resume may spend the whole estimate"
    );
    assert_eq!(
        resume(&["--expect", &fingerprint]).json()["status"],
        "pilot"
    );
    assert_eq!(resume(&["--print"]).code, 1, "a pilot doesn't resume");
    // The cancel and the resume are in the experiment's log, with their details.
    let status = plugin.run(&["experiment-status", "--item", &id]).json();
    let logged: Vec<(&Value, &Value)> = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| (&event["phase"], &event["details"]["from_status"]))
        .collect();
    assert_eq!(
        logged,
        [
            (&json!("cost_estimated"), &Value::Null),
            (&json!("cancelled"), &json!("pilot")),
            (&json!("resumed"), &json!("cancelled"))
        ]
    );

    let listed = plugin.run(&["experiments"]).json();
    assert_eq!(listed["experiments"][0]["experiment_id"], json!(id));
    let missing = plugin.run(&["experiment-status", "--item", "exp-none"]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.contains("There is no experiment exp-none"));
}

/// A finished experiment whose candidate arm the accept rule took, written straight into the
/// run database.
fn finished(plugin: &Plugin) {
    plugin.run(&["experiments"]).json();
    let pinned = json!({
        "plan": {"question": "q", "split": "dev"},
        "skills": {"base": "OLD\n", "candidate": "NEW\n"},
        "dataset_sha256": "x",
    });
    let result = json!({
        "comparison": {"verdict": "candidate vs base: +0.40",
                       "arms": [{"arm": "candidate", "accepted": true}]},
    });
    rusqlite::Connection::open(plugin.db())
        .unwrap()
        .execute(
            "INSERT INTO experiments (experiment_id, status, created_at, plan, pinned_plan, \
             plan_revision, result) VALUES ('exp-done', 'done', '2026-12-04T00:00:00+00:00', ?, \
             ?, 1, ?)",
            (
                pinned["plan"].to_string(),
                pinned.to_string(),
                result.to_string(),
            ),
        )
        .unwrap();
}

#[test]
fn skill_install_backs_up_the_skill_then_writes_the_tested_skill_and_can_be_undone() {
    let plugin = Plugin::bare();
    finished(&plugin);
    let skills = plugin.folder.path().join("home/.claude/skills");
    write(skills.join("voice/SKILL.md"), "OLD\n");
    write(skills.join("voice/notes.md"), "kept\n");
    let install = |name: &str, label: &str, tail: &[&str]| {
        let mut args = vec![
            "skill-install",
            "--item",
            "exp-done",
            "--arm",
            "candidate",
            "--name",
            name,
            "--label",
            label,
        ];
        args.extend(tail);
        plugin.run(&args)
    };

    let fingerprint = install("voice", "labeled", &["--print"]).fingerprint();
    let request: Value = serde_json::from_str(
        &std::fs::read_to_string(plugin.state().join("skill-install-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (&request["current"], &request["new"], &request["accepted"]),
        (&json!("OLD\n"), &json!("NEW\n"), &json!(true))
    );
    // The skill changed after the confirmation, so it asks again.
    write(skills.join("voice/SKILL.md"), "EDITED\n");
    assert_eq!(
        install("voice", "labeled", &["--expect", &fingerprint]).code,
        13
    );
    let fingerprint = install("voice", "labeled", &["--print"]).fingerprint();
    let installed = install("voice", "labeled", &["--expect", &fingerprint]).json();

    let backup = PathBuf::from(installed["backup"].as_str().unwrap());
    let backups = plugin.folder.path().join("home/.claude/skill-backups");
    assert!(backup.starts_with(&backups), "{}", backup.display());
    assert!(backup.ends_with("voice"));
    let dated = backup
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        dated.ends_with("-before-labeled") && dated.len() == 25,
        "{dated}"
    );
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
    assert_eq!(read(backup.join("SKILL.md")), "EDITED\n");
    assert_eq!(read(backup.join("notes.md")), "kept\n");
    assert_eq!(read(skills.join("voice/SKILL.md")), "NEW\n");
    assert_eq!(read(skills.join("voice/notes.md")), "kept\n");
    assert_eq!(
        installed["skill"],
        json!(skills.join("voice/SKILL.md").display().to_string())
    );

    // A second install under the same label would overwrite the backup, so it is refused.
    let again = install("voice", "labeled", &["--print"]);
    assert_eq!(again.code, 1);
    assert!(again.err.contains("choose another --label"));

    let undo = installed["undo"].as_str().unwrap();
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", undo])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(read(skills.join("voice/SKILL.md")), "EDITED\n");

    // A new skill has nothing to back up; undo removes it.
    let fingerprint = install("fresh", "first", &["--print"]).fingerprint();
    let fresh = install("fresh", "first", &["--expect", &fingerprint]).json();
    assert_eq!(fresh["backup"], Value::Null);
    assert_eq!(read(skills.join("fresh/SKILL.md")), "NEW\n");
    assert_eq!(
        fresh["undo"],
        json!(format!("rm -rf '{}'", skills.join("fresh").display()))
    );

    let base_only = plugin.run(&[
        "skill-install",
        "--item",
        "exp-done",
        "--arm",
        "other",
        "--name",
        "voice",
        "--label",
        "x",
        "--print",
    ]);
    assert_eq!(base_only.code, 1);
    assert!(base_only.err.contains("has no arm other with a skill"));
}

#[test]
fn an_agent_attaches_a_checked_view_to_a_result_and_removes_it() {
    let plugin = Plugin::bare();
    finished(&plugin);
    let view = json!({"ditto_view": 1, "kind": "table", "title": "Chair vs members",
                      "summary": "The chair scores above its best member on 7 of 9 panels.",
                      "data": {"columns": [{"key": "panel", "label": "Panel"}], "rows": []}});
    let added = plugin
        .run(&[
            "experiment-view-add",
            "--item",
            "exp-done",
            &view.to_string(),
        ])
        .json();
    let view_id = added["view_id"].as_str().unwrap().to_string();
    assert!(view_id.starts_with("view-"), "{added}");
    assert_eq!(
        added["views"],
        json!([{"id": view_id, "source": "agent", "view": view}])
    );
    assert!(
        plugin
            .state()
            .join("experiments/exp-done/views.json")
            .exists()
    );

    let bad = json!({"ditto_view": 1, "kind": "pie", "title": "t", "summary": "s", "data": {},
                     "script": "alert(1)"});
    let refused = plugin.run(&[
        "experiment-view-add",
        "--item",
        "exp-done",
        &bad.to_string(),
    ]);
    assert_eq!(refused.code, 1);
    assert!(
        refused.err.contains("unknown_field") && refused.err.contains("unknown_kind"),
        "{}",
        refused.err
    );
    let missing = plugin.run(&[
        "experiment-view-add",
        "--item",
        "exp-none",
        &view.to_string(),
    ]);
    assert_eq!(missing.code, 1);

    // The result lists Golem's view of arms against the base, then the agent's.
    let results = plugin
        .run(&["experiment-results", "--item", "exp-done"])
        .json();
    let listed: Vec<(&Value, &Value)> = results["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (&entry["id"], &entry["source"]))
        .collect();
    assert_eq!(listed.last().unwrap(), &(&json!(view_id), &json!("agent")));
    assert_eq!(results["install_relevant"], json!(true));

    let built = plugin.run(&[
        "experiment-view-remove",
        "--item",
        "exp-done",
        "--view",
        "golem-intervals",
    ]);
    assert_eq!(built.code, 1);
    assert!(built.err.contains("built from the result"), "{}", built.err);
    let removed = plugin
        .run(&[
            "experiment-view-remove",
            "--item",
            "exp-done",
            "--view",
            &view_id,
        ])
        .json();
    assert_eq!(removed["views"], json!([]));
    let again = plugin.run(&[
        "experiment-view-remove",
        "--item",
        "exp-done",
        "--view",
        &view_id,
    ]);
    assert_eq!(again.code, 1);
    assert!(again.err.contains("no attached view"), "{}", again.err);
}

#[test]
fn experiment_compare_checks_the_metrics_the_goal_picks() {
    let plugin = Plugin::bare();
    plugin.run(&["experiments"]).json();
    let plan = json!({
        "question": "Which judge orders the ladder?", "dataset": "/data", "split": "tune",
        "pilot_items": 1, "arms": [{"id": "bad"}, {"id": "good"}],
        "steps": [
            {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
            {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
             "judges": 1, "metrics": ["score"]},
        ],
        "primary_metric": "score",
    });
    let result = json!({"base": "bad", "primary_metric": "score", "comparison": null,
                        "rows": [], "calls": {"total": 0, "succeeded": 0, "failed": 0},
                        "ran_without": [], "skill_snapshots": {}});
    rusqlite::Connection::open(plugin.db())
        .unwrap()
        .execute(
            "INSERT INTO experiments (experiment_id, status, created_at, plan, pinned_plan, \
             plan_revision, result) VALUES ('exp-study', 'done', '2026-12-04T00:00:00+00:00', ?, \
             '{}', 1, ?)",
            (plan.to_string(), result.to_string()),
        )
        .unwrap();
    let compare = |metrics: Value| {
        json!({"subject": "steps", "metrics": metrics,
               "against": {"kind": "known_order", "order": [["good"], ["bad"]]}})
        .to_string()
    };
    let refused = plugin.run(&[
        "experiment-compare",
        "--item",
        "exp-study",
        &compare(json!(["separation", "correlation"])),
    ]);
    assert_eq!(refused.code, 1);
    assert!(refused.err.contains("compare_mismatch"), "{}", refused.err);
    assert!(
        !plugin
            .state()
            .join("experiments/exp-study/compare.json")
            .exists()
    );
    let compared = plugin
        .run(&[
            "experiment-compare",
            "--item",
            "exp-study",
            &compare(json!(["separation", "pairwise_order"])),
        ])
        .json();
    assert_eq!(
        compared["compare"]["metrics"],
        json!(["separation", "pairwise_order"])
    );
    assert_eq!(compared["leaderboard"]["metric_default"], "separation");

    // An experiment with no result yet is refused before anything is saved, so no compare block
    // lies over the plan the agent writes later.
    let conn = rusqlite::Connection::open(plugin.db()).unwrap();
    conn.execute(
        "INSERT INTO experiments (experiment_id, status, created_at, plan, plan_revision) \
         VALUES ('exp-draft', 'draft', '2026-12-04T00:00:00+00:00', ?, 1)",
        [plan.to_string()],
    )
    .unwrap();
    let early = plugin.run(&[
        "experiment-compare",
        "--item",
        "exp-draft",
        &compare(json!(["separation", "pairwise_order"])),
    ]);
    assert_eq!(early.code, 1);
    assert!(early.err.contains("no result yet"), "{}", early.err);
    assert!(
        !plugin
            .state()
            .join("experiments/exp-draft/compare.json")
            .exists()
    );
}

#[test]
fn an_unreadable_eevee_config_is_a_problem_for_a_plan_with_no_tool_using_steps() {
    // The start reads the config for every experiment, so the check does too: a config eevee
    // can't read, such as one that isn't TOML, is named before the user confirms.
    let plugin = Plugin::bare();
    let created = plugin
        .run(&["experiment-new", "--question", "Do labeled examples help?"])
        .json();
    let id = created["experiment_id"].as_str().unwrap().to_string();
    fill(&PathBuf::from(created["folder"].as_str().unwrap()));
    let config = plugin.folder.path().join("home/.config/eevee/config.toml");
    write(config.clone(), "default = [\n");
    let planned = plugin
        .run(&[
            "experiment-plan",
            "--item",
            &id,
            "--revision",
            "1",
            &plan("reasoning"),
        ])
        .json();
    assert_eq!(codes(&planned), ["invalid_eevee_config"], "{planned}");

    // With no config file at all, every call runs locally and the plan is valid.
    std::fs::remove_file(&config).unwrap();
    let planned = plugin
        .run(&[
            "experiment-plan",
            "--item",
            &id,
            "--revision",
            "2",
            &plan("reasoning"),
        ])
        .json();
    assert_eq!(
        (&planned["valid"], &planned["problems"]),
        (&json!(true), &json!([]))
    );
}

#[test]
fn a_provider_placement_with_no_image_is_a_problem_before_the_start() {
    // The start refuses a kind of call placed on a provider with no image for its environments,
    // so the check names it first, without starting the provider.
    let plugin = Plugin::bare();
    let created = plugin
        .run(&["experiment-new", "--question", "Do labeled examples help?"])
        .json();
    let id = created["experiment_id"].as_str().unwrap().to_string();
    fill(&PathBuf::from(created["folder"].as_str().unwrap()));
    let config = plugin.folder.path().join("eevee.toml");
    write(
        config.clone(),
        "[providers.fake]\ncommand = \"/nonexistent/provider\"\n\n[golem]\ndraft_calls = \"fake\"\n",
    );
    let planned = plugin
        .run_with(
            &[
                "experiment-plan",
                "--item",
                &id,
                "--revision",
                "1",
                &plan("reasoning"),
            ],
            &[("EEVEE_CONFIG", config.to_str().unwrap())],
        )
        .json();
    assert_eq!(codes(&planned), ["invalid_eevee_config"], "{planned}");
    let message = planned["problems"][0]["message"].as_str().unwrap();
    assert!(message.contains("[golem] calls_image"), "{message}");
}

#[test]
fn a_confirmed_action_runs_only_with_the_flag_prompting_time_adds_last() {
    // Prompting Time adds --print or --expect last and never elsewhere, so arguments that end
    // otherwise, or hold either flag before the end, run nothing, whatever the action's options.
    let plugin = Plugin::new();
    let start = ["experiment-start", "--item", "exp-none", "--revision", "1"];
    for tail in [
        &[][..],
        &["--print", "--print"],
        &["--expect=0", "--print"],
        &["--expect", "not-a-fingerprint"],
    ] {
        let ran = plugin.run(&[&start[..], tail].concat());
        assert_eq!(ran.code, 1, "{tail:?}: {}", ran.err);
        assert!(ran.err.ends_with("nothing ran\n"), "{tail:?}: {}", ran.err);
    }
    // --help still explains the action.
    let help = plugin.run(&["experiment-start", "--help"]);
    assert_eq!(help.code, 0, "{}", help.err);
    assert!(help.out.contains("--revision"), "{}", help.out);
}
