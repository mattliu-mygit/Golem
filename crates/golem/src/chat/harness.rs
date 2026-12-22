//! The program a chat's agent runs in, which the `chat_harness` setting chooses: a preset's name,
//! or any command that speaks ACP over stdio and the variables it adds to the environment.
//!
//! ```json
//! {"chat_harness": "devin"}
//! {"chat_harness": "cursor", "chat_harness_model": "gemini-4-neon-high"}
//! {"chat_harness": "custom", "chat_harness_command": ["my-agent", "--acp"]}
//! ```
//!
//! `chat_harness_model` picks the devin or cursor preset's model, as `--model <model>` after
//! `devin acp`, since Devin ignores it before `acp` and runs its default model, and before
//! Cursor's `acp`; the other presets ignore it. A chat row keeps the harness as a preset's name,
//! `{"preset", "model"}` for a preset with a model, or `{"command", "env"}` (`setting`).
//!
//! Only `devin acp` was checked live (2026-12-08). The claude and codex adapters answered ACP's
//! `initialize` with a signed-out home (2026-12-09) but have not run a chat. The cursor preset,
//! Cursor's CLI `agent acp`, is written from Cursor's ACP docs and has not run a chat either.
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
//!
//! The `chat_level` setting, `full` (the default) or `ask`, chooses whether the agent asks the user
//! before what its mode needs permission for (`Harness::level`): at `full` the devin preset runs
//! in Devin's bypass mode and the claude preset in Claude's bypassPermissions mode, each with
//! Golem's deny list (`super::deny`); the codex preset runs in its adapter's default mode, Codex's
//! auto review in its workspace sandbox, since Codex has no rules that deny a command by name;
//! cursor, which has no such mode, and a custom command, whose modes Golem can't know, ask.
//!
//! eevee runs the harness (`agent`): the devin and cursor presets as its Devin and Cursor
//! presets, which build the same `devin acp [--model=M]` and `agent [--model=M] acp`; the claude
//! and codex presets and a custom command as its custom ACP command (`Agent::Acp`), word for
//! word.

use std::collections::BTreeMap;

use eevee::spec::{Agent, CursorOptions, DevinOptions, Level};
use serde_json::{Value, json};

/// The harness when the setting is missing.
pub const DEFAULT: &str = "devin";

const PRESETS: [(&str, &[&str]); 4] = [
    ("devin", &["devin", "acp"]),
    (
        "claude",
        &["npx", "-y", "@agentclientprotocol/claude-agent-acp@0.114.0"],
    ),
    (
        "codex",
        &["npx", "-y", "@agentclientprotocol/codex-acp@2.12.1"],
    ),
    ("cursor", &["agent", "acp"]),
];

/// The presets whose program takes `--model <model>`: Devin's after `acp`, Cursor's before it.
const MODEL_PRESETS: [&str; 2] = ["devin", "cursor"];

const SHAPE: &str = "devin, claude, codex, cursor, or custom";

/// The level the `chat_level` setting chooses: full when it is missing.
pub fn chosen_level(settings: &Value) -> Result<Level, String> {
    match settings
        .get("chat_level")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        None | Some("" | "full") => Ok(Level::Full),
        Some("ask") => Ok(Level::Ask),
        Some(_) => Err("chat_level must be full or ask".into()),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Harness {
    /// The preset's name, or "custom".
    pub name: String,
    /// The program, then its arguments.
    pub command: Vec<String>,
    /// Variables added to the daemon's environment.
    pub env: BTreeMap<String, String>,
    /// The model a devin or cursor preset runs, when the settings chose one.
    pub model: Option<String>,
}

impl Harness {
    /// The preset `name`, running `model` when it is a preset that takes one.
    fn preset(name: &str, model: Option<&str>) -> Result<Harness, String> {
        let name = name.trim();
        let (preset, words) = PRESETS
            .iter()
            .find(|(preset, _)| *preset == name)
            .ok_or_else(|| format!("chat_harness must be {SHAPE}; {name} is none"))?;
        let model = model
            .map(str::trim)
            .filter(|model| !model.is_empty() && MODEL_PRESETS.contains(preset));
        let mut command: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        if let Some(model) = model {
            let at = if *preset == "devin" { command.len() } else { 1 };
            command.splice(at..at, ["--model".to_string(), model.to_string()]);
        }
        Ok(Harness {
            name: preset.to_string(),
            command,
            env: BTreeMap::new(),
            model: model.map(str::to_string),
        })
    }

    /// The harness a `chat_harness` value names; the error starts with the setting's name.
    pub fn from_setting(value: &Value) -> Result<Harness, String> {
        match value {
            Value::String(name) => Harness::preset(name, None),
            Value::Object(fields) if fields.contains_key("preset") => {
                if let Some(key) = fields
                    .keys()
                    .find(|key| *key != "preset" && *key != "model")
                {
                    return Err(format!("chat_harness.{key} is not one of preset and model"));
                }
                let name = fields["preset"]
                    .as_str()
                    .ok_or("chat_harness.preset must be a preset's name")?;
                let model = match fields.get("model") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(model)) => Some(model.as_str()),
                    Some(_) => return Err("chat_harness.model must be text".into()),
                };
                Harness::preset(name, model)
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
                    model: None,
                })
            }
            _ => Err(format!("chat_harness must be {SHAPE}")),
        }
    }

    /// The harness the settings choose: the `chat_harness` preset, else devin, with the
    /// `chat_harness_model` model when the preset takes one; `custom` runs
    /// `chat_harness_command`.
    pub fn from_settings(settings: &Value) -> Result<Harness, String> {
        let model = settings.get("chat_harness_model").and_then(Value::as_str);
        match settings
            .get("chat_harness")
            .and_then(Value::as_str)
            .map(str::trim)
        {
            None | Some("") => Harness::preset(DEFAULT, model),
            Some("custom") => {
                let command = settings
                    .get("chat_harness_command")
                    .cloned()
                    .unwrap_or(json!([]));
                Harness::from_setting(&json!({"command": command}))
                    .map_err(|_| "chat_harness_command must be the custom agent's program and its arguments, one per line".to_string())
            }
            Some(name) => Harness::preset(name, model),
        }
    }

    /// The agent eevee runs: Devin's or Cursor's preset, whose command line eevee builds as
    /// `command` says, or `command` as a custom ACP command with `env`.
    pub fn agent(&self) -> Agent {
        let model = self.model.clone();
        match self.name.as_str() {
            "devin" => Agent::Devin {
                model,
                options: DevinOptions::default(),
            },
            "cursor" => Agent::Cursor {
                model,
                options: CursorOptions::default(),
            },
            _ => Agent::Acp {
                command: self.command.clone(),
                env: self.env.clone(),
            },
        }
    }

    /// The level the agent runs at when the user chose `chosen`: chosen on the devin and claude
    /// presets, which take Golem's deny list; auto on codex, its adapter's own default; ask on
    /// cursor, which has no mode for full, and a custom command, which runs in its own default
    /// mode whatever the level.
    pub fn level(&self, chosen: Level) -> Level {
        match self.name.as_str() {
            "devin" | "claude" => chosen,
            "codex" => Level::Auto,
            _ => Level::Ask,
        }
    }

    /// Whether the agent asks the user before each command it runs at `level`, so a command it
    /// runs after the user approved it counts as the user's confirmation: only devin and cursor at
    /// ask, whose mode eevee sets on every session, a loaded one included. The claude adapter
    /// loads a session in the mode it last ran in, whatever the settings say, and starts a new one
    /// in Claude's auto mode unless they say otherwise; codex runs its auto review; and a custom
    /// command's mode is unknown.
    pub fn asks_first(&self, level: Level) -> bool {
        matches!(self.name.as_str(), "devin" | "cursor") && level == Level::Ask
    }

    /// The setting as settings.json and a chat keep it: the preset's name, the preset and its
    /// model, or the command and its environment.
    pub fn setting(&self) -> Value {
        match &self.model {
            _ if self.name == "custom" => json!({"command": self.command, "env": self.env}),
            Some(model) => json!({"preset": self.name, "model": model}),
            None => json!(self.name),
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
    fn the_model_setting_goes_after_devins_acp_and_before_cursors_and_a_chat_keeps_it() {
        let cursor = Harness::from_settings(
            &json!({"chat_harness": "cursor", "chat_harness_model": " gemini-4-neon "}),
        )
        .unwrap();
        assert_eq!(cursor.command, ["agent", "--model", "gemini-4-neon", "acp"]);
        assert_eq!(
            cursor.setting(),
            json!({"preset": "cursor", "model": "gemini-4-neon"})
        );
        assert_eq!(Harness::from_setting(&cursor.setting()).unwrap(), cursor);
        let devin =
            Harness::from_settings(&json!({"chat_harness_model": "claude-opus-5-5-medium"}))
                .unwrap();
        assert_eq!(
            devin.command.join(" "),
            "devin acp --model claude-opus-5-5-medium"
        );
        // Without a model, or for a preset that takes none, the command and setting stay plain.
        let plain =
            Harness::from_settings(&json!({"chat_harness": "cursor", "chat_harness_model": " "}))
                .unwrap();
        assert_eq!(
            (plain.command.join(" "), plain.setting()),
            ("agent acp".into(), json!("cursor"))
        );
        let codex =
            Harness::from_settings(&json!({"chat_harness": "codex", "chat_harness_model": "m"}))
                .unwrap();
        assert_eq!(codex.setting(), json!("codex"));
        for (value, message) in [
            (
                json!({"preset": "cursor", "model": 3}),
                "chat_harness.model must be text",
            ),
            (
                json!({"preset": "cursor", "env": {}}),
                "chat_harness.env is not one of preset",
            ),
            (json!({"preset": "gpt"}), "chat_harness must be"),
        ] {
            let error = Harness::from_setting(&value).unwrap_err();
            assert!(error.starts_with(message), "{value}: {error}");
        }
    }

    #[test]
    fn devin_and_cursor_run_as_eevees_presets_and_the_rest_as_their_acp_command() {
        let devin = Harness::from_settings(&json!({"chat_harness_model": "m"})).unwrap();
        assert_eq!(
            devin.agent(),
            Agent::Devin {
                model: Some("m".into()),
                options: DevinOptions::default(),
            }
        );
        let cursor = Harness::from_setting(&json!("cursor")).unwrap();
        assert_eq!(
            cursor.agent(),
            Agent::Cursor {
                model: None,
                options: CursorOptions::default(),
            }
        );
        for preset in ["claude", "codex"] {
            let harness = Harness::from_setting(&json!(preset)).unwrap();
            assert_eq!(
                harness.agent(),
                Agent::Acp {
                    command: harness.command.clone(),
                    env: BTreeMap::new(),
                }
            );
        }
        let custom =
            Harness::from_setting(&json!({"command": ["a", "--acp"], "env": {"X": "1"}})).unwrap();
        assert_eq!(
            custom.agent(),
            Agent::Acp {
                command: vec!["a".into(), "--acp".into()],
                env: BTreeMap::from([("X".into(), "1".into())]),
            }
        );
    }

    #[test]
    fn chat_level_is_full_unless_ask_and_only_devin_and_claude_run_at_full() {
        assert_eq!(chosen_level(&json!({})), Ok(Level::Full));
        assert_eq!(
            chosen_level(&json!({"chat_level": " ask "})),
            Ok(Level::Ask)
        );
        assert_eq!(
            chosen_level(&json!({"chat_level": "auto"})),
            Err("chat_level must be full or ask".into())
        );
        let level = |setting: Value, chosen| Harness::from_setting(&setting).unwrap().level(chosen);
        for chosen in [Level::Full, Level::Ask] {
            assert_eq!(level(json!("devin"), chosen), chosen);
            assert_eq!(level(json!("claude"), chosen), chosen);
            // Codex has no rules by name, so it stays in its sandbox, as Whooper's fix agent does.
            assert_eq!(level(json!("codex"), chosen), Level::Auto);
            assert_eq!(level(json!("cursor"), chosen), Level::Ask);
            assert_eq!(level(json!({"command": ["a"]}), chosen), Level::Ask);
        }
        // Only devin and cursor at ask are known to ask before each command.
        let asks =
            |setting: Value, level| Harness::from_setting(&setting).unwrap().asks_first(level);
        assert!(asks(json!("devin"), Level::Ask));
        assert!(asks(json!("cursor"), Level::Ask));
        assert!(!asks(json!("devin"), Level::Full));
        assert!(!asks(json!("claude"), Level::Ask));
        assert!(!asks(json!("codex"), Level::Auto));
        assert!(!asks(json!({"command": ["a"]}), Level::Ask));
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
