//! The program a chat's agent runs in, which the `chat_harness` setting chooses: a preset's name,
//! or any command that speaks ACP over stdio and the variables it adds to the environment.
//!
//! ```json
//! {"chat_harness": "devin"}
//! {"chat_harness": "custom", "chat_harness_command": ["my-agent", "--acp"]}
//! ```
//!
//! A chat row keeps the harness as a preset's name or `{"command", "env"}` (`setting`).
//!
//! Only `devin acp` was checked live (2026-12-08). The claude and codex adapters answered ACP's
//! `initialize` with a signed-out home (2026-12-09) but have not run a chat.
//!
//! The claude and codex presets run their npm packages at a fixed version, so a chat never starts
//! a release nobody chose. To bump one, pick a release that is not a preview and was published at
//! least 7 days ago (`npm view <package> time`), change its version below and in the tests and
//! `schemas/plugin-settings.json`, and start a chat with it. Pinning the package does not pin its
//! dependencies, which npm resolves when it installs. Both packages replace Zed's
//! `@zed-industries/claude-code-acp` and `codex-acp`, which npm marks deprecated.
//!
//! A chat keeps the harness it was created with, since an ACP session loads only in the agent
//! that created it.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// The harness when the setting is missing.
pub const DEFAULT: &str = "devin";

const PRESETS: [(&str, &[&str]); 3] = [
    ("devin", &["devin", "acp"]),
    (
        "claude",
        &["npx", "-y", "@agentclientprotocol/claude-agent-acp@0.114.0"],
    ),
    (
        "codex",
        &["npx", "-y", "@agentclientprotocol/codex-acp@2.12.1"],
    ),
];

const SHAPE: &str = "devin, claude, codex, or custom";

#[derive(Debug, Clone, PartialEq)]
pub struct Harness {
    /// The preset's name, or "custom".
    pub name: String,
    /// The program, then its arguments.
    pub command: Vec<String>,
    /// Variables added to the daemon's environment.
    pub env: BTreeMap<String, String>,
}

impl Harness {
    /// The harness a `chat_harness` value names; the error starts with the setting's name.
    pub fn from_setting(value: &Value) -> Result<Harness, String> {
        match value {
            Value::String(name) => {
                let name = name.trim();
                let (preset, command) = PRESETS
                    .iter()
                    .find(|(preset, _)| *preset == name)
                    .ok_or_else(|| format!("chat_harness must be {SHAPE}; {name} is none"))?;
                Ok(Harness {
                    name: preset.to_string(),
                    command: command.iter().map(|word| word.to_string()).collect(),
                    env: BTreeMap::new(),
                })
            }
            Value::Object(fields) => {
                if let Some(key) = fields.keys().find(|key| *key != "command" && *key != "env") {
                    return Err(format!("chat_harness.{key} is not one of command and env"));
                }
                let command = fields
                    .get("command")
                    .and_then(Value::as_array)
                    .and_then(|words| {
                        words
                            .iter()
                            .map(|word| word.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                    })
                    .filter(|words| words.first().is_some_and(|program| !program.trim().is_empty()))
                    .ok_or("chat_harness.command must be a program and its arguments, as a list of text")?;
                let env = match fields.get("env") {
                    None => BTreeMap::new(),
                    Some(Value::Object(vars)) => vars
                        .iter()
                        .map(|(name, value)| {
                            value.as_str().map(|text| (name.clone(), text.to_string()))
                        })
                        .collect::<Option<_>>()
                        .ok_or("chat_harness.env must map each variable's name to text")?,
                    Some(_) => {
                        return Err("chat_harness.env must map each variable's name to text".into());
                    }
                };
                Ok(Harness {
                    name: "custom".into(),
                    command,
                    env,
                })
            }
            _ => Err(format!("chat_harness must be {SHAPE}")),
        }
    }

    /// The harness the settings choose: the `chat_harness` preset, else devin; `custom` runs
    /// `chat_harness_command`.
    pub fn from_settings(settings: &Value) -> Result<Harness, String> {
        match settings
            .get("chat_harness")
            .and_then(Value::as_str)
            .map(str::trim)
        {
            None | Some("") => Harness::from_setting(&json!(DEFAULT)),
            Some("custom") => {
                let command = settings
                    .get("chat_harness_command")
                    .cloned()
                    .unwrap_or(json!([]));
                Harness::from_setting(&json!({"command": command}))
                    .map_err(|_| "chat_harness_command must be the custom agent's program and its arguments, one per line".to_string())
            }
            Some(name) => Harness::from_setting(&json!(name)),
        }
    }

    /// The setting as settings.json and a chat keep it: the preset's name, or the command and
    /// its environment.
    pub fn setting(&self) -> Value {
        if self.name == "custom" {
            json!({"command": self.command, "env": self.env})
        } else {
            json!(self.name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_names_its_command_and_a_missing_setting_is_devin() {
        let devin = Harness::from_settings(&json!({})).unwrap();
        assert_eq!(
            (devin.name.as_str(), devin.command.join(" ")),
            ("devin", "devin acp".into())
        );
        let claude = Harness::from_setting(&json!(" claude ")).unwrap();
        assert_eq!(
            claude.command.join(" "),
            "npx -y @agentclientprotocol/claude-agent-acp@0.114.0"
        );
        assert_eq!(claude.setting(), json!("claude"));
        let codex = Harness::from_settings(&json!({"chat_harness": "codex"})).unwrap();
        assert_eq!(
            codex.command.join(" "),
            "npx -y @agentclientprotocol/codex-acp@2.12.1"
        );
    }

    #[test]
    fn a_custom_command_keeps_its_arguments_and_environment() {
        let value = json!({"command": ["python3", "agent.py"], "env": {"MODE": "test"}});
        let custom = Harness::from_setting(&value).unwrap();
        assert_eq!(custom.name, "custom");
        assert_eq!(custom.command, ["python3", "agent.py"]);
        assert_eq!(custom.env.get("MODE").map(String::as_str), Some("test"));
        assert_eq!(custom.setting(), value);
        let bare = Harness::from_setting(&json!({"command": ["agent"]})).unwrap();
        assert_eq!(bare.setting(), json!({"command": ["agent"], "env": {}}));
    }

    #[test]
    fn what_does_not_fit_is_refused_naming_the_setting() {
        for (value, message) in [
            (json!("gpt"), "chat_harness must be devin, claude, codex"),
            (json!(3), "chat_harness must be devin"),
            (json!({"command": []}), "chat_harness.command must be"),
            (json!({"command": [" "]}), "chat_harness.command must be"),
            (
                json!({"command": "devin acp"}),
                "chat_harness.command must be",
            ),
            (
                json!({"command": ["a"], "env": {"X": 1}}),
                "chat_harness.env must",
            ),
            (
                json!({"command": ["a"], "args": []}),
                "chat_harness.args is not one of",
            ),
        ] {
            let error = Harness::from_setting(&value).unwrap_err();
            assert!(error.starts_with(message), "{value}: {error}");
        }
    }
}
