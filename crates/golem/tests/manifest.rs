//! `prompting-time-plugin.json`: it fits Prompting Time's manifest schema, and each action has a
//! time limit.

use serde_json::Value;

const MANIFEST: &str = include_str!("../../../prompting-time-plugin.json");
const SCHEMA: &str = include_str!("../../../schemas/prompting-time-plugin.json");

/// The actions whose work has no bound, which keep Prompting Time's 6-hour backstop: a backfill
/// scores every turn, session, and subagent in a date range of any length. Stopped, it loses
/// nothing; a second backfill writes only the Scores still missing.
const UNBOUNDED: [&str; 1] = ["backfill"];

fn manifest() -> Value {
    serde_json::from_str(MANIFEST).unwrap()
}

fn fits(manifest: &Value) -> bool {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .is_valid(manifest)
}

#[test]
fn the_manifest_fits_prompting_times_schema_and_the_schema_catches_a_bad_time_limit() {
    let manifest = manifest();
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&manifest)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    for bad in [
        serde_json::json!(0),
        serde_json::json!(86401),
        serde_json::json!("120"),
    ] {
        let mut broken = manifest.clone();
        broken["actions"][0]["timeout_seconds"] = bad.clone();
        assert!(!fits(&broken), "timeout_seconds {bad}");
    }
}

#[test]
fn each_action_declares_a_time_limit_unless_its_work_is_unbounded() {
    for action in manifest()["actions"].as_array().unwrap() {
        let name = action["name"].as_str().unwrap();
        assert_eq!(
            action.get("timeout_seconds").is_none(),
            UNBOUNDED.contains(&name),
            "{name} declares timeout_seconds unless it is unbounded"
        );
    }
}

#[test]
fn the_view_actions_write_local_files_without_confirmation() {
    let manifest = manifest();
    for name in ["experiment-view-add", "experiment-view-remove"] {
        let action = manifest["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|action| action["name"] == name)
            .unwrap_or_else(|| panic!("{name} is declared"));
        assert_eq!(
            (&action["confirm"], &action["timeout_seconds"]),
            (&serde_json::json!(false), &serde_json::json!(120)),
            "{name}"
        );
    }
}

#[test]
fn chat_delete_confirms_since_it_deletes_and_writes_only_local_state() {
    let manifest = manifest();
    let action = manifest["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["name"] == "chat-delete")
        .expect("chat-delete is declared");
    assert_eq!(
        (&action["confirm"], &action["timeout_seconds"]),
        (&serde_json::json!(true), &serde_json::json!(120))
    );
}
