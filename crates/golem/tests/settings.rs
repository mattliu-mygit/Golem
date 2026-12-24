//! `get-settings` and `save-settings` (ported from `tests/plugin/test_settings.py`).

mod common;

use common::*;
use eevee_os::spawn::Spawn;
use serde_json::json;

#[test]
fn get_settings_prints_blank_fields_and_export_off() {
    let plugin = Plugin::new();
    assert_eq!(
        plugin.run(&["get-settings"]).out,
        "{\"run_db\": \"\", \"sandbox_runtime\": \"\", \"otel_export\": \"off\", \"otel_export_content\": \"off\"}\n"
    );
}

#[test]
fn save_settings_merges_the_changed_fields_and_the_run_db_setting_wins() {
    let plugin = Plugin::new();
    let runtime = plugin.folder.path().join("runtime.json");
    std::fs::write(&runtime, "{}").unwrap();
    let first = json!({"sandbox_runtime": runtime, "otel_export": "on"}).to_string();
    assert_eq!(plugin.run(&["save-settings", &first]).code, 0);
    let other_db = plugin.folder.path().join("v11.db");
    let second = json!({"otel_export_content": "on", "run_db": other_db}).to_string();
    let saved = plugin.run(&["save-settings", &second]).json();
    assert_eq!(saved["sandbox_runtime"], json!(runtime));
    assert_eq!(saved["otel_export"], "on");
    assert_eq!(saved["otel_export_content"], "on");
    let file = std::fs::read_to_string(plugin.state().join("settings.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&file).unwrap(),
        saved
    );
    assert!(file.starts_with("{\n  \"run_db\": "));
    assert_eq!(plugin.run(&["get-settings"]).json(), saved);
    // The run_db setting names a database that doesn't exist yet: experiments makes it, empty.
    assert_eq!(
        plugin.run(&["experiments"]).json()["experiments"],
        json!([])
    );
    assert!(other_db.exists());
}

#[test]
fn save_settings_refuses_what_does_not_fit_and_keeps_the_saved_file() {
    let plugin = Plugin::new();
    for (changes, message) in [
        (
            json!({"sandbox_runtime": "/no/such/file.json"}),
            "not a file",
        ),
        (json!({"surprise": 1}), "not one of Golem's settings"),
        (json!({"port": 8787}), "not one of Golem's settings"),
        (
            json!({"otel_export": true}),
            "otel_export must be off or on",
        ),
        (
            json!({"otel_export": "yes"}),
            "otel_export must be off or on",
        ),
        (
            json!({"otel_export_content": "yes"}),
            "otel_export_content must be off or on",
        ),
        (json!([1]), "the settings must be a JSON object"),
        (json!({"chat_harness": "gpt"}), "chat_harness must be"),
        (
            json!({"chat_level": "auto"}),
            "chat_level must be full or ask",
        ),
        (json!({"chat_level": 1}), "chat_level must be full or ask"),
        (
            json!({"chat_harness": "custom"}),
            "chat_harness_command must be",
        ),
    ] {
        let refused = plugin.run(&["save-settings", &changes.to_string()]);
        assert_eq!(refused.code, 2, "{changes}");
        assert!(
            refused.err.starts_with("Configuration error: "),
            "{}",
            refused.err
        );
        assert!(refused.err.contains(message), "{changes}: {}", refused.err);
        assert!(!plugin.state().join("settings.json").exists());
    }
}

#[test]
fn save_settings_keeps_a_chat_harness_preset_or_custom_command() {
    let plugin = Plugin::new();
    let preset = plugin.run(&["save-settings", r#"{"chat_harness": " codex "}"#]);
    assert_eq!(preset.json()["chat_harness"], "codex");
    let custom = json!({"chat_harness": "custom", "chat_harness_command": ["my-agent", "--acp"]})
        .to_string();
    let saved = plugin.run(&["save-settings", &custom]).json();
    assert_eq!(saved["chat_harness"], "custom");
    assert_eq!(saved["chat_harness_command"], json!(["my-agent", "--acp"]));
    let cursor =
        json!({"chat_harness": "cursor", "chat_harness_model": " gemini-4-neon "}).to_string();
    let saved = plugin.run(&["save-settings", &cursor]).json();
    assert_eq!(
        (&saved["chat_harness"], &saved["chat_harness_model"]),
        (&json!("cursor"), &json!("gemini-4-neon"))
    );
    let ask = plugin.run(&["save-settings", r#"{"chat_level": " ask "}"#]);
    assert_eq!(ask.json()["chat_level"], "ask");
    let refused = plugin.run(&["save-settings", r#"{"chat_harness_model": 4}"#]);
    assert_eq!(refused.code, 2);
    assert!(
        refused.err.contains("chat_harness_model must be text"),
        "{}",
        refused.err
    );
}

#[test]
fn unreadable_saved_settings_stop_every_action() {
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    std::fs::write(plugin.state().join("settings.json"), "{").unwrap();
    let refused = plugin.run(&["status"]);
    assert_eq!(refused.code, 2);
    assert!(refused.err.contains("is not readable JSON"));
}

/// Only a missing file gives the defaults: a settings file that is there but can't be read, here
/// a link to itself, stops the action instead of running on a default run database.
#[test]
fn a_settings_file_that_cannot_be_read_stops_every_action() {
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    std::os::unix::fs::symlink("settings.json", plugin.state().join("settings.json")).unwrap();
    for action in ["get-settings", "status"] {
        let refused = plugin.run(&[action]);
        assert_eq!(refused.code, 2, "{action}: {}", refused.out);
        assert!(
            refused.err.contains("settings.json is not readable:"),
            "{action}: {}",
            refused.err
        );
    }
}

#[test]
fn the_state_folder_needs_home_and_ignores_a_relative_xdg_state_home() {
    let plugin = Plugin::new();
    // A relative XDG_STATE_HOME is ignored, so the settings go to ~/.local/state/golem.
    let saved = plugin
        .command(&["save-settings", r#"{"otel_export": "on"}"#], &[])
        .env("XDG_STATE_HOME", "relative/state")
        .current_dir(plugin.folder.path())
        .output_locked()
        .unwrap();
    assert_eq!(saved.status.code(), Some(0), "{saved:?}");
    let home_state = plugin.folder.path().join("home/.local/state/golem");
    assert!(home_state.join("settings.json").is_file());
    assert!(!plugin.folder.path().join("relative").exists());
    // Without HOME, the state folder can't be found: a configuration error, not `/`.
    let refused = ran(plugin
        .command(&["get-settings"], &[])
        .env_remove("HOME")
        .env_remove("XDG_STATE_HOME")
        .output_locked()
        .unwrap());
    assert_eq!(refused.code, 2, "{}", refused.err);
    assert!(refused.err.contains("HOME is not set"), "{}", refused.err);
}

#[test]
fn without_a_run_db_setting_or_variable_the_run_database_is_in_the_state_folder() {
    let plugin = Plugin::bare();
    let made = ran(plugin
        .command(&["experiment-new", "--question", "Where?"], &[])
        .env_remove("GOLEM_RUN_DB")
        .output_locked()
        .unwrap());
    assert_eq!(made.code, 0, "{}", made.err);
    assert!(plugin.state().join("runs.db").is_file());
    assert!(!plugin.db().exists());
}

#[test]
fn the_example_settings_fit_the_schema_and_read_back_unchanged() {
    let example = include_str!("../../../examples/settings.example.json");
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../schemas/plugin-settings.json")).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(example).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&parsed)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    std::fs::write(plugin.state().join("settings.json"), example).unwrap();
    let read = plugin.run(&["get-settings"]);
    assert_eq!(read.code, 0, "{}", read.err);
    assert_eq!(read.json(), parsed);
}
