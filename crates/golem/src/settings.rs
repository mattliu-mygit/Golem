//! The plugin's settings (`plugin/settings.py`). Prompting Time draws a form from
//! `schemas/plugin-settings.json`, reads the values with `get-settings`, and saves changed fields
//! with `save-settings '<json>'`; they live in `<state folder>/settings.json`.

use std::path::PathBuf;

use golem_eval::canonical_json::{INDENTED_ASCII, dumps};
use serde_json::{Value, json};

use crate::failure::{Result, configuration};
use crate::state::{expand_user, state_dir};
use eevee_os::fs::write_atomic;

const PATH_SETTINGS: [&str; 2] = ["run_db", "sandbox_runtime"];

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

/// The saved settings over the defaults: blank text and export off where nothing is saved.
pub fn load() -> Result<Value> {
    let path = state_dir().join("settings.json");
    let settings = defaults();
    // Only a missing file means nothing is saved; one Golem can't read stops the action rather
    // than running on the defaults, a different run database among them.
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(settings),
        Err(error) => {
            return Err(configuration(format!(
                "{} is not readable: {error}",
                path.display()
            )));
        }
    };
    let saved: Value = serde_json::from_str(&text).map_err(|error| {
        configuration(format!("{} is not readable JSON: {error}", path.display()))
    })?;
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
        0o600,
    )?;
    Ok(settings)
}

/// The run database: the run_db setting, else GOLEM_RUN_DB, else `<state folder>/runs.db`.
pub fn run_db_path(settings: &Value) -> PathBuf {
    let setting = settings["run_db"].as_str().unwrap_or_default();
    if !setting.is_empty() {
        return expand_user(setting);
    }
    match std::env::var("GOLEM_RUN_DB") {
        Ok(value) if !value.is_empty() => expand_user(&value),
        _ => state_dir().join("runs.db"),
    }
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
