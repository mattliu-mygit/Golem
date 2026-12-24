//! `get-settings` and `save-settings`.

mod common;

use common::*;
use eevee_os::spawn::Spawn;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

#[test]
fn get_settings_prints_the_schemas_defaults() {
    let plugin = Plugin::new();
    assert_eq!(
        plugin.run(&["get-settings"]).out,
        "{\"run_db\": \"\", \"sandbox_runtime\": \"\", \"otel_export\": \"off\", \"otel_export_content\": \"off\", \"chat_harness\": \"devin\", \"chat_level\": \"full\", \"chat_harness_model\": \"\", \"chat_harness_command\": []}\n"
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
    assert_eq!(saved["chat_harness"], "devin");
    let path = plugin.state().join("settings.toml");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!(
            "# Golem's settings. Prompting Time's Settings tab saves changes here and keeps your comments.\n\
             sandbox_runtime = \"{}\"\notel_export = \"on\"\notel_export_content = \"on\"\nrun_db = \"{}\"\n",
            runtime.display(),
            other_db.display()
        )
    );
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(plugin.run(&["get-settings"]).json(), saved);
    // The run_db setting names a database that doesn't exist yet: experiments makes it, empty.
    assert_eq!(
        plugin.run(&["experiments"]).json()["experiments"],
        json!([])
    );
    assert!(other_db.exists());
}

#[test]
fn save_settings_keeps_comments() {
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    let path = plugin.state().join("settings.toml");
    std::fs::write(&path, "# Mine\notel_export = \"on\" # for the demo\n").unwrap();
    plugin
        .run(&["save-settings", r#"{"otel_export": "off"}"#])
        .json();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "# Mine\notel_export = \"off\" # for the demo\n"
    );
}

#[test]
fn save_settings_refuses_what_does_not_fit_and_keeps_the_saved_file() {
    let plugin = Plugin::new();
    for (changes, message) in [
        (
            json!({"sandbox_runtime": "/no/such/file.json"}),
            "sandbox_runtime names /no/such/file.json, which is not a file",
        ),
        (json!({"surprise": 1}), "'surprise' was unexpected"),
        (json!({"port": 8787}), "'port' was unexpected"),
        (
            json!({"otel_export": true}),
            "otel_export: true is not one of",
        ),
        (
            json!({"otel_export": "yes"}),
            "otel_export: \"yes\" is not one of",
        ),
        (
            json!({"otel_export_content": "yes"}),
            "otel_export_content: \"yes\" is not one of",
        ),
        (json!([1]), "the settings must be one JSON object"),
        (
            json!({"chat_harness": "gpt"}),
            "chat_harness: \"gpt\" is not one of",
        ),
        // A choice is one of the schema's words exactly, as Prompting Time's form sends it.
        (
            json!({"chat_harness": " codex "}),
            "chat_harness: \" codex \" is not one of",
        ),
        (
            json!({"chat_level": "auto"}),
            "chat_level: \"auto\" is not one of",
        ),
        (json!({"chat_level": 1}), "chat_level: 1 is not one of"),
        (
            json!({"chat_harness_model": 4}),
            "chat_harness_model: 4 is not of type \"string\"",
        ),
        (
            json!({"chat_harness_command": "my-agent"}),
            "chat_harness_command: \"my-agent\" is not of type \"array\"",
        ),
        (
            json!({"run_db": null}),
            "run_db: null is not of type \"string\"",
        ),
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
        assert!(!plugin.state().join("settings.toml").exists());
    }
}

#[test]
fn save_settings_keeps_a_chat_harness_preset_or_custom_command_and_trims_text() {
    let plugin = Plugin::new();
    let preset = plugin.run(&["save-settings", r#"{"chat_harness": "codex"}"#]);
    assert_eq!(preset.json()["chat_harness"], "codex");
    let custom =
        json!({"chat_harness": "custom", "chat_harness_command": [" my-agent", "", "--acp "]})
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
    let db = plugin.folder.path().join("other.db");
    let saved = plugin
        .run(&[
            "save-settings",
            &json!({"run_db": format!(" {} \n", db.display())}).to_string(),
        ])
        .json();
    assert_eq!(saved["run_db"], json!(db));
    let ask = plugin.run(&["save-settings", r#"{"chat_level": "ask"}"#]);
    assert_eq!(ask.json()["chat_level"], "ask");
    // What was saved is the trimmed text.
    let file = std::fs::read_to_string(plugin.state().join("settings.toml")).unwrap();
    assert!(
        file.contains("chat_harness_command = [\"my-agent\", \"--acp\"]\n"),
        "{file}"
    );
    assert!(
        file.contains("chat_harness_model = \"gemini-4-neon\"\n"),
        "{file}"
    );
}

/// The settings file is read through the schema and Golem's own checks too: a value either
/// refuses stops every action, naming the file.
#[test]
fn saved_settings_outside_the_schema_stop_every_action() {
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    let path = plugin.state().join("settings.toml");
    for (text, message) in [
        (
            "otel_export = \"yes\"\n",
            "otel_export: \"yes\" is not one of",
        ),
        (
            "chat_harness = \"custom\"\n",
            "chat_harness_command must be",
        ),
        ("port = 8787\n", "'port' was unexpected"),
    ] {
        std::fs::write(&path, text).unwrap();
        for action in ["get-settings", "status"] {
            let refused = plugin.run(&[action]);
            assert_eq!(refused.code, 2, "{action}: {}", refused.out);
            assert!(refused.err.contains("settings.toml: "), "{}", refused.err);
            assert!(refused.err.contains(message), "{text}: {}", refused.err);
        }
    }
}

#[test]
fn unreadable_saved_settings_stop_every_action() {
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    std::fs::write(plugin.state().join("settings.toml"), "otel_export = ").unwrap();
    let refused = plugin.run(&["status"]);
    assert_eq!(refused.code, 2);
    assert!(refused.err.contains("can't parse"), "{}", refused.err);
}

/// Only a missing file gives the defaults: a settings file that is there but can't be read, here
/// a link to itself, stops the action instead of running on a default run database.
#[test]
fn a_settings_file_that_cannot_be_read_stops_every_action() {
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    std::os::unix::fs::symlink("settings.toml", plugin.state().join("settings.toml")).unwrap();
    for action in ["get-settings", "status"] {
        let refused = plugin.run(&[action]);
        assert_eq!(refused.code, 2, "{action}: {}", refused.out);
        assert!(
            refused.err.contains("can't read") && refused.err.contains("settings.toml"),
            "{action}: {}",
            refused.err
        );
    }
}

/// Golem reads only `settings.toml`: a `settings.json` an older Golem left is neither read nor
/// changed (the cut-over converts it, `scripts/settings-json-to-toml`).
#[test]
fn a_settings_json_is_ignored() {
    let plugin = Plugin::new();
    let old = json!({"otel_export": "on", "chat_harness": "claude"});
    plugin.write_state("settings.json", &old);
    let read = plugin.run(&["get-settings"]).json();
    assert_eq!(read["otel_export"], "off");
    assert_eq!(read["chat_harness"], "devin");
    plugin
        .run(&["save-settings", r#"{"chat_level": "ask"}"#])
        .json();
    let kept = std::fs::read_to_string(plugin.state().join("settings.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&kept).unwrap(),
        old
    );
    assert!(plugin.state().join("settings.toml").is_file());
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
    assert!(home_state.join("settings.toml").is_file());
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

/// examples/settings.example.toml fits the schema and reads back as written, and its
/// commented-out lines are the schema's defaults.
#[test]
fn the_example_settings_fit_the_schema_and_read_back_unchanged() {
    let example = include_str!("../../../examples/settings.example.toml");
    let plugin = Plugin::new();
    std::fs::create_dir_all(plugin.state()).unwrap();
    std::fs::write(plugin.state().join("settings.toml"), example).unwrap();
    let read = plugin.run(&["get-settings"]);
    assert_eq!(read.code, 0, "{}", read.err);
    let read = read.json();
    let set = eevee_os::settings::Settings::read(&plugin.state().join("settings.toml"))
        .unwrap()
        .json();
    for (key, value) in set.as_object().unwrap() {
        assert_eq!(&read[key], value, "{key}");
    }

    let commented: Vec<&str> = (example.lines())
        .filter_map(|line| line.strip_prefix("# "))
        .filter(|line| {
            line.split_once(" = ")
                .is_some_and(|(key, _)| !key.contains(' '))
        })
        .collect();
    let defaults = Plugin::new().run(&["get-settings"]).json();
    std::fs::write(plugin.state().join("settings.toml"), commented.join("\n")).unwrap();
    let commented_keys = eevee_os::settings::Settings::read(&plugin.state().join("settings.toml"))
        .unwrap()
        .json();
    for (key, value) in commented_keys.as_object().unwrap() {
        assert_eq!(&defaults[key], value, "{key}");
    }
    for key in defaults.as_object().unwrap().keys() {
        assert!(
            set.get(key).is_some() || commented_keys.get(key).is_some(),
            "examples/settings.example.toml doesn't show {key}"
        );
    }
}
