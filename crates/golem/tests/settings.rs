//! `get-settings` and `save-settings` (ported from `tests/plugin/test_settings.py`).

mod common;

use common::*;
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
fn retired_settings_are_skipped_when_read_and_dropped_at_the_next_save() {
    let plugin = Plugin::new();
    let old = json!({
        "run_db": "",
        "target_registry": "/x/targets.json",
        "alert_webhook": "",
        "port": 8787,
        "ces": {"url": "", "scope_ref": "", "dataset_id": ""},
        "models": {"judges": ["devin:claude-sonnet-5-medium"]},
        "chat_harness": "codex",
    });
    plugin.write_state("settings.json", &old);
    let read = plugin.run(&["get-settings"]).json();
    assert_eq!(
        read,
        json!({"run_db": "", "sandbox_runtime": "", "otel_export": "off", "otel_export_content": "off", "chat_harness": "codex"})
    );
    let saved = plugin
        .run(&["save-settings", r#"{"otel_export": "on"}"#])
        .json();
    let file = std::fs::read_to_string(plugin.state().join("settings.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&file).unwrap(),
        saved
    );
    assert!(saved.get("models").is_none() && saved.get("port").is_none());
    assert_eq!(saved["chat_harness"], "codex");
}

#[test]
fn the_first_run_moves_the_state_folder_from_its_old_monopole_name() {
    let plugin = Plugin::new();
    let old = plugin.folder.path().join("state").join("monopole");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(
        old.join("settings.json"),
        json!({"otel_export": "on"}).to_string(),
    )
    .unwrap();

    let first = plugin.run(&["get-settings"]);
    assert_eq!(first.json()["otel_export"], "on");
    assert!(
        first.err.contains("moved the state folder"),
        "{}",
        first.err
    );
    assert!(!old.exists());
    assert!(plugin.state().join("settings.json").is_file());
    let second = plugin.run(&["get-settings"]);
    assert_eq!(second.json()["otel_export"], "on");
    assert_eq!(second.err, "");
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

#[test]
fn the_state_folder_needs_home_and_ignores_a_relative_xdg_state_home() {
    let plugin = Plugin::new();
    // A relative XDG_STATE_HOME is ignored, so the settings go to ~/.local/state/golem.
    let saved = plugin
        .command(&["save-settings", r#"{"otel_export": "on"}"#], &[])
        .env("XDG_STATE_HOME", "relative/state")
        .current_dir(plugin.folder.path())
        .output()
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
        .output()
        .unwrap());
    assert_eq!(refused.code, 2, "{}", refused.err);
    assert!(refused.err.contains("HOME is not set"), "{}", refused.err);
}
