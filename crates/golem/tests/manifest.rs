//! `prompting-time-plugin.json`: it fits Prompting Time's manifest schema, and each action has a
//! time limit.

use serde_json::Value;

const MANIFEST: &str = include_str!("../../../prompting-time-plugin.json");
const SCHEMA: &str = include_str!("../../../schemas/prompting-time-plugin.json");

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
fn each_action_declares_a_time_limit() {
    for action in manifest()["actions"].as_array().unwrap() {
        let name = action["name"].as_str().unwrap();
        assert!(
            action.get("timeout_seconds").is_some(),
            "{name} declares timeout_seconds"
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

/// Prompting Time's Settings screen lists the jobs and image settings Golem reads from eevee's
/// config (`experiments/placement.rs`), under Golem's table, from this block.
#[test]
fn the_manifest_declares_the_jobs_and_images_golem_reads_from_eevees_config() {
    assert_eq!(
        manifest()["execution"],
        serde_json::json!({
            "section": "golem",
            "jobs": [
                { "key": "draft_calls", "label": "Draft calls" },
                { "key": "judge_calls", "label": "Judge calls" },
                { "key": "tool_calls", "label": "Tool-using calls" }
            ],
            "settings": [
                { "key": "calls_image", "label": "Image for draft and judge calls" },
                { "key": "tools_image", "label": "Image for tool-using calls" }
            ]
        })
    );
    let mut broken = manifest();
    broken["execution"]["jobs"][0]["key"] = "draft-calls".into();
    assert!(
        !fits(&broken),
        "a job key that isn't a snake_case config key"
    );
    // eevee's own keys at its config's top level: its providers table and its default provider.
    for section in ["providers", "default"] {
        let mut broken = manifest();
        broken["execution"]["section"] = section.into();
        assert!(!fits(&broken), "execution section {section}");
    }
}
