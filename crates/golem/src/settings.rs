//! The plugin's settings (`plugin/settings.py`). Prompting Time draws a form from
//! `schemas/plugin-settings.json`, reads the values with `get-settings`, and saves changed fields
//! with `save-settings '<json>'`; they live in `<state folder>/settings.json`.
//!
//! A settings file from before Golem was only hill climbing may still hold the retired settings
//! (`RETIRED`): reading skips them, and the next save drops them.

use std::path::PathBuf;

use golem_eval::canonical_json::{INDENTED_ASCII, dumps};
use serde_json::{Value, json};

use crate::failure::{Result, configuration};
use crate::state::{expand_user, home, state_dir};
use eevee_os::fs::write_atomic;

const PATH_SETTINGS: [&str; 2] = ["run_db", "sandbox_runtime"];
/// The settings of the retired runs, review, CES, and server, which a saved file may still hold.
const RETIRED: [&str; 5] = ["target_registry", "alert_webhook", "port", "ces", "models"];

fn defaults() -> Value {
    json!({
        "run_db": "",
        "sandbox_runtime": "",
        "otel_export": "off",
        "otel_export_content": "off",
    })
}

/// Python's `str.strip()`.
fn strip(text: &str) -> String {
    crate::text::py_strip(text).to_string()
}

/// The saved settings over the defaults, without the retired ones: blank text and export off
/// where nothing is saved.
pub fn load() -> Result<Value> {
    let path = state_dir().join("settings.json");
    let settings = defaults();
    if !path.exists() {
        return Ok(settings);
    }
    let saved: Value = std::fs::read_to_string(&path)
        .map_err(|error| error.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
        .map_err(|error| {
            configuration(format!("{} is not readable JSON: {error}", path.display()))
        })?;
    let saved = match saved {
        Value::Object(mut map) => {
            map.retain(|key, _| !RETIRED.contains(&key.as_str()));
            Value::Object(map)
        }
        other => other,
    };
    merge(settings, &saved, &path.display().to_string())
}

/// `settings` with `changes` applied, after checking each changed value's type.
fn merge(mut settings: Value, changes: &Value, source: &str) -> Result<Value> {
    let Some(changes) = changes.as_object() else {
        return Err(configuration(format!("{source} must be a JSON object")));
    };
    let merged = settings.as_object_mut().expect("defaults are an object");
    for (key, value) in changes {
        if PATH_SETTINGS.contains(&key.as_str()) {
            let Some(text) = value.as_str() else {
                return Err(configuration(format!("{key} must be text")));
            };
            merged.insert(key.clone(), json!(strip(text)));
        } else if key == "otel_export" || key == "otel_export_content" {
            match value.as_str() {
                Some(choice @ ("off" | "on")) => {
                    merged.insert(key.clone(), json!(choice));
                }
                _ => return Err(configuration(format!("{key} must be off or on"))),
            }
        } else if key == "chat_harness" {
            // Not among the defaults: a missing setting means devin (`chat::harness`).
            let Some(name) = value.as_str().map(str::trim) else {
                return Err(configuration(
                    "chat_harness must be devin, claude, codex, cursor, or custom",
                ));
            };
            merged.insert(key.clone(), json!(name));
        } else if key == "chat_level" {
            // Not among the defaults: a missing setting means full (`chat::harness`).
            let Some(level) = value.as_str().map(str::trim) else {
                return Err(configuration("chat_level must be full or ask"));
            };
            merged.insert(key.clone(), json!(level));
        } else if key == "chat_harness_model" {
            // Blank runs the agent's own default model.
            let Some(model) = value.as_str().map(str::trim) else {
                return Err(configuration("chat_harness_model must be text"));
            };
            merged.insert(key.clone(), json!(model));
        } else if key == "chat_harness_command" {
            let words = value
                .as_array()
                .and_then(|words| {
                    words
                        .iter()
                        .map(|w| w.as_str().map(str::trim))
                        .collect::<Option<Vec<_>>>()
                })
                .ok_or_else(|| configuration("chat_harness_command must be a list of text"))?;
            merged.insert(
                key.clone(),
                json!(
                    words
                        .into_iter()
                        .filter(|w| !w.is_empty())
                        .collect::<Vec<_>>()
                ),
            );
        } else {
            return Err(configuration(format!(
                "{key} is not one of Golem's settings"
            )));
        }
    }
    crate::chat::spec::Harness::from_settings(&settings).map_err(configuration)?;
    crate::chat::spec::chosen_level(&settings).map_err(configuration)?;
    Ok(settings)
}

/// Checks the changed fields, refuses a path that does not exist, and saves the result.
pub fn save(changes_json: &str) -> Result<Value> {
    let changes: Value = serde_json::from_str(changes_json)
        .map_err(|error| configuration(format!("the settings are not JSON: {error}")))?;
    let settings = merge(load()?, &changes, "the settings")?;
    let runtime = settings["sandbox_runtime"].as_str().unwrap_or_default();
    if !runtime.is_empty() && !expand_user(runtime).is_file() {
        return Err(configuration(format!(
            "sandbox_runtime names {runtime}, which is not a file"
        )));
    }
    write_atomic(
        &state_dir().join("settings.json"),
        (dumps(&settings, &INDENTED_ASCII) + "\n").as_bytes(),
    )?;
    Ok(settings)
}

/// The variable that names the run database when the run_db setting is blank, and the name it
/// had before Golem was renamed from weave-agent-signals, still read.
const RUN_DB_VARIABLES: [&str; 2] = ["GOLEM_RUN_DB", "WEAVE_AGENT_SIGNALS_RUN_DB"];

/// The run database: the run_db setting, else GOLEM_RUN_DB (or its old name,
/// WEAVE_AGENT_SIGNALS_RUN_DB), else `~/.weave-agent-signals/runs.db`, the default location from
/// before the rename, kept so existing chats and experiments stay.
pub fn run_db_path(settings: &Value) -> PathBuf {
    let setting = settings["run_db"].as_str().unwrap_or_default();
    if !setting.is_empty() {
        return expand_user(setting);
    }
    RUN_DB_VARIABLES
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .map(|value| expand_user(&value))
        .unwrap_or_else(|| home().join(".weave-agent-signals").join("runs.db"))
}

/// Sets the environment variable of each path setting that is not blank (`apply_settings`), so
/// the daemon, its experiments, and the chat harnesses it starts see them.
pub fn apply(settings: &Value) {
    let paths = [
        ("run_db", "GOLEM_RUN_DB"),
        ("sandbox_runtime", "SMOLMACHINES_RUNTIME"),
    ];
    for (key, variable) in paths {
        if let Some(value) = settings[key].as_str().filter(|v| !v.is_empty()) {
            // SAFETY: called once at startup, before the action starts any thread.
            unsafe { std::env::set_var(variable, expand_user(value)) };
        }
    }
}
