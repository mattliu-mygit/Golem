//! The plugin's settings. Prompting Time draws a form from `schemas/plugin-settings.json`, reads
//! the values with `get-settings`, and saves changed fields with `save-settings '<json>'`; they live
//! in `<state folder>/settings.toml`, read and saved through `prompting_time_plugin::settings`,
//! which checks them against the schema and fills in its defaults.

use std::path::PathBuf;
use std::sync::LazyLock;

use prompting_time_plugin::settings::Schema;
use serde_json::{Map, Value, json};

use crate::failure::{Result, configuration};
use crate::state::{expand_user, state_dir};

/// The first line of a settings file `save-settings` makes.
const HEADER: &str = "# Golem's settings. Prompting Time's Settings tab saves changes here and keeps your comments.\n";
static SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    Schema::new(
        include_str!("../../../schemas/plugin-settings.json"),
        HEADER,
    )
    .with_check(tidy)
});

/// Golem's checks beyond the schema, on every read and save: the paths and the model trimmed
/// (Python's `str.strip()` for the paths), the custom agent's command without blank words, and
/// the chat's agent and level ones a chat can start with.
fn tidy(values: &mut Map<String, Value>) -> std::result::Result<(), String> {
    let text = |values: &Map<String, Value>, key: &str| {
        values[key]
            .as_str()
            .unwrap_or_else(|| panic!("the schema makes {key} text"))
            .to_owned()
    };
    for key in ["run_db", "sandbox_runtime"] {
        let path = crate::text::py_strip(&text(values, key)).to_owned();
        values.insert(key.into(), json!(path));
    }
    let model = text(values, "chat_harness_model").trim().to_owned();
    values.insert("chat_harness_model".into(), json!(model));
    let words: Vec<String> = (values["chat_harness_command"].as_array())
        .expect("the schema makes chat_harness_command a list")
        .iter()
        .map(|word| {
            word.as_str()
                .expect("the schema makes each word text")
                .trim()
        })
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect();
    values.insert("chat_harness_command".into(), json!(words));
    let settings = Value::Object(values.clone());
    crate::chat::spec::Harness::from_settings(&settings)?;
    crate::chat::spec::chosen_level(&settings)?;
    Ok(())
}

/// The saved settings over the schema's defaults. A file Golem can't read, or settings it
/// refuses, stop the action rather than run on the defaults, a different run database among them.
pub fn load() -> Result<Value> {
    SCHEMA.read(&state_dir()).map_err(configuration)
}

/// Saves the changed fields once the settings they give pass `load`'s checks and a
/// `sandbox_runtime` they set names a file.
pub fn save(changes_json: &str) -> Result<Value> {
    let changes: Value = serde_json::from_str(changes_json).unwrap_or_default();
    if let Some(runtime) = changes.get("sandbox_runtime").and_then(Value::as_str) {
        let runtime = crate::text::py_strip(runtime);
        if !runtime.is_empty() && !expand_user(runtime).is_file() {
            return Err(configuration(format!(
                "sandbox_runtime names {runtime}, which is not a file"
            )));
        }
    }
    SCHEMA
        .save(&state_dir(), changes_json)
        .map_err(configuration)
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
