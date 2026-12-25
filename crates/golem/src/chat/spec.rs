//! What each chat's session runs: the agent the `chat_harness` setting chose when the chat was
//! made, at the level `chat_level` gives it, with Golem's deny list, in the chat's folder; and
//! the plan each chat's session opens with in eevee-chat's host in the daemon (`Golem`).
//!
//! ```json
//! {"chat_harness": "devin"}
//! {"chat_harness": "cursor", "chat_harness_model": "gemini-4-neon-high"}
//! {"chat_harness": "custom", "chat_harness_command": ["my-agent", "--acp"]}
//! ```
//!
//! A chat on devin, claude, or codex keeps eevee-chat's choice as its settings, with its own
//! level on devin and claude: `{"ai": "devin", "model": "swe-2-high", "level": "full"}`. The
//! chat's picker changes its model, effort, and context budget (`chat-choose`, eevee-chat's
//! `choose`), which `Golem::open` applies with `eevee_chat::choice::apply`; without a budget, a
//! model whose window is 1M tokens or more compacts at 500k (the host's
//! `choice::default_budget`, from the lists `Plan::choices` names). A chat on cursor, which
//! eevee-chat's choice doesn't cover, keeps `"cursor"`, or `{"preset": "cursor", "model": …}`,
//! with no choice to change.
//!
//! The presets are eevee's own sessions of each CLI: Devin's and Cursor's over ACP (`devin acp`,
//! Cursor's `agent acp`), Claude Code's print mode, and Codex's app-server. `chat_harness_model`
//! picks the devin or cursor preset's model, whose name carries its effort (such as
//! `swe-2-high`); Claude and Codex run their default model at high effort. A new chat on the
//! preset starts on that model by name, and a devin chat whose choice names no model, the
//! picker's Default, runs it as its session opens (`default_model`). A custom command is
//! any program that speaks ACP over stdio, with the variables it adds. A chat keeps the harness
//! it was made with, as the chat's settings (`Harness::setting`), since a session resumes only
//! in the agent that started it.
//!
//! `chat_level`, `full` (the default) or `ask`, chooses whether the agent asks the user before
//! what its mode needs permission for (`Harness::level`). A new chat on devin or claude keeps it
//! as its own `level`, which the chat's chip changes (`chat-level`, confirmed, going to full);
//! saving `chat_level` ask, from Settings or the chip, makes every chat ask
//! (`actions::tighten_all`). The session opens again with the new level, resuming, at the chat's
//! next message (`eevee_chat::actions::set_setting`). At `full` Devin runs in its bypass
//! mode and Claude in bypassPermissions, each with Golem's deny list. Codex runs at `auto` (its
//! workspace-write sandbox, `on-request` approval policy) at both: it has no rules that deny a
//! command by name, so with the network on, which the agent reads GitHub and downloads with, it
//! runs `git push` (with the user's git login) and `ssh` without asking, as Matt decided on
//! 2026-12-23; `gh` writes fail when the stored GitHub token is read-only. Cursor, which has no
//! such mode, and a custom command, whose modes Golem can't know, ask. An approval waits in the
//! chat for the user's answer, which Prompting Time confirms (`chat-approve`).
//!
//! The deny list is eevee-chat's (`eevee_chat::deny`) with Golem's state folder, of which only
//! `experiments` and `chat-work`, the chats' working folders, stay writable, plus the run
//! database, where the chats and their answers are when it lies outside the state folder.
//! eevee-chat refuses its list to an agent that takes no rules (Cursor, a custom command), so
//! Golem renders the rules for Devin and Claude itself rather than through the session's plan;
//! Cursor and a custom command run at `ask` without it, as they always have. eevee-chat always
//! refuses `<state>/chats/`, where its file store would keep answers, so the chat's folder is in
//! `<state>/chat-work/` (`super::folder`); `chats` keeps only what the agent never writes, eevee's
//! transcripts and Devin's data folder. The agent writes datasets and skills in its experiments'
//! folders.
//!
//! The agent works with its own tools, login, and the daemon's environment (without Devin
//! Desktop's ACP_BACKEND and WINDSURF_EXT_HOST_PID, as Wooper runs Devin), passed as the spec's
//! `additions.env` over eevee's minimal environment: it is the user's agent, which builds
//! datasets with `gh` and its own tools. A read-only GitHub token stored with `set-github-token`
//! goes in as `GH_TOKEN`, so its `gh` reads with that token rather than the user's login; without
//! one, the daemon warns once per start, and one it can't read stops the chat's turn. Golem's
//! actions reach the agent as tools (`super::tools`), which every preset runs without asking
//! (Codex because eevee-chat approves their server, `approved_mcp_servers`), and the read-only
//! commands of eevee-chat's preset (`du`, `ls`, `git status`, `gh pr view`, …) run without asking
//! at `ask` too on Devin and Claude; Codex takes no such list, and its sandbox decides. eevee keeps each session's transcript in
//! `<state>/chats/.transcripts/<id>/`, deleted with the chat.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eevee::spec::{
    Additions, Agent, ClaudeOptions, CodexOptions, CursorOptions, DevinOptions, Effort, Level,
    Login, Placement, Profile, RunSpec, Settings,
};
use eevee_chat::choice::{CHOICE_KEYS, Choice};
use eevee_chat::tools::ToolServer;
use eevee_chat::{ChatId, Opening, Plan, Product, deny};
use serde_json::{Value, json};

use super::{WORK, make_folder, row_id, transcripts};

/// The harness when the setting is missing.
pub const DEFAULT: &str = "devin";
const PRESETS: [&str; 4] = ["devin", "claude", "codex", "cursor"];
/// The presets whose model the settings choose; the others run their CLI's default.
const MODEL_PRESETS: [&str; 2] = ["devin", "cursor"];
const SHAPE: &str = "devin, claude, codex, cursor, or custom";

/// How many chats hold a session at once. A chat with a message waiting while all of them run a
/// turn waits for one to end; an idle one gives its session up for it.
pub const CONCURRENCY: usize = 4;
/// What a new session's first prompt carries before the user's text.
const SKILL: &str = include_str!("../../../../skills/hill-climb/SKILL.md");
/// How to write a chart in a reply, after the skill. A copy of solid-ditto's `AGENT_GUIDE`
/// (`solid-ditto/viz`), which the page's chat draws with; copy it again when the page moves to
/// a solid-ditto whose view format changed.
const VIEW_GUIDE: &str = include_str!("view_guide.md");
/// The daemon's variables the agent doesn't get.
const WITHHELD: [&str; 3] = ["ACP_BACKEND", "WINDSURF_EXT_HOST_PID", "HOME"];
/// What SQLite and the daemon keep beside the run database.
const DB_SUFFIXES: [&str; 6] = ["", "-wal", "-shm", "-journal", ".daemon-lock", ".chat-host"];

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

/// The model a chat on preset `name` runs when its choice names none, as the picker's Default
/// row says: `chat_harness_model`, when `chat_harness` is that preset and takes a model; else
/// None, the CLI's own default. A new chat on that preset starts on it by name
/// (`Harness::from_settings`).
pub fn default_model(settings: &Value, name: &str) -> Option<String> {
    match Harness::from_settings(settings) {
        Ok(Harness::Preset {
            name: chosen,
            model,
        }) if chosen == name => model,
        _ => None,
    }
}

/// The key of a chat's settings that holds its own level, `full` or `ask`.
pub const LEVEL: &str = "level";

/// The level a chat's settings `setting` hold ([`LEVEL`]): a chat on devin or claude keeps one
/// (`Harness::from_setting` refuses it without), the others none.
pub fn own_level(setting: &Value) -> Result<Option<Level>, String> {
    match setting.get(LEVEL) {
        None => Ok(None),
        Some(level) => match level.as_str() {
            Some("full") => Ok(Some(Level::Full)),
            Some("ask") => Ok(Some(Level::Ask)),
            _ => Err(format!("a chat's level must be full or ask, not {level}")),
        },
    }
}

/// The word for `level` in settings, `full` or `ask`, for the levels a chat chooses between.
pub fn level_word(level: Level) -> &'static str {
    match level {
        Level::Full => "full",
        _ => "ask",
    }
}

/// The agent a chat runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Harness {
    /// One of `PRESETS`, with the model the settings chose for a preset that takes one.
    Preset {
        name: &'static str,
        model: Option<String>,
    },
    /// A program that speaks ACP, its arguments, and the variables added to its environment.
    Custom {
        command: Vec<String>,
        env: BTreeMap<String, String>,
    },
}

impl Harness {
    /// The preset `name`, running `model` when it is a preset that takes one.
    pub fn preset(name: &str, model: Option<&str>) -> Result<Harness, String> {
        let name = name.trim();
        let name = *PRESETS
            .iter()
            .find(|preset| **preset == name)
            .ok_or_else(|| format!("chat_harness must be {SHAPE}; {name} is none"))?;
        let model = model
            .map(str::trim)
            .filter(|model| !model.is_empty() && MODEL_PRESETS.contains(&name));
        Ok(Harness::Preset {
            name,
            model: model.map(str::to_string),
        })
    }

    /// The harness a chat's settings hold; the error starts with the setting's name.
    pub fn from_setting(value: &Value) -> Result<Harness, String> {
        match value {
            Value::String(name) => Harness::cursor(name, None),
            Value::Object(fields) if fields.contains_key("ai") => {
                if let Some(key) = (fields.keys())
                    .find(|key| !CHOICE_KEYS.contains(&key.as_str()) && *key != LEVEL)
                {
                    return Err(format!(
                        "chat_harness.{key} is not one of ai, model, effort, context_budget, \
                         and level"
                    ));
                }
                let choice = Choice::of(value)?.expect("settings with an ai");
                let harness = Harness::Preset {
                    name: choice.ai.name(),
                    model: choice.model,
                };
                if own_level(value)?.is_none() && harness.takes_level() {
                    return Err(format!(
                        "chat_harness.level is missing: a chat on {} keeps its level, full or ask",
                        harness.name()
                    ));
                }
                Ok(harness)
            }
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
                Harness::cursor(name, model)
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
                Ok(Harness::Custom { command, env })
            }
            _ => Err(format!("chat_harness must be {SHAPE}")),
        }
    }

    /// Cursor, the one preset a chat keeps by its name (`setting`), since eevee-chat's choice
    /// doesn't cover it; the others keep the choice, `{"ai": …}`.
    fn cursor(name: &str, model: Option<&str>) -> Result<Harness, String> {
        let harness = Harness::preset(name, model)?;
        if harness.name() != "cursor" {
            return Err(format!(
                "chat_harness must be {{\"ai\": \"{0}\"}} for a chat on {0}, not its name",
                harness.name()
            ));
        }
        Ok(harness)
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

    /// The preset's name, or "custom".
    pub fn name(&self) -> &str {
        match self {
            Harness::Preset { name, .. } => name,
            Harness::Custom { .. } => "custom",
        }
    }

    /// The setting a chat keeps: eevee-chat's choice of AI and model for devin, claude, and codex;
    /// cursor's name, or its name and model; or the command and its environment.
    pub fn setting(&self) -> Value {
        match self {
            Harness::Preset { name, model } if *name != "cursor" => {
                let mut setting = json!({"ai": name});
                if let Some(model) = model {
                    setting["model"] = json!(model);
                }
                setting
            }
            Harness::Preset { name, model: None } => json!(name),
            Harness::Preset {
                name,
                model: Some(model),
            } => json!({"preset": name, "model": model}),
            Harness::Custom { command, env } => json!({"command": command, "env": env}),
        }
    }

    /// The level the agent runs at when the user chose `chosen`: chosen on devin and claude,
    /// which take Golem's deny list; auto, its workspace sandbox, on codex, which takes no rules
    /// by name, so with the network on it runs `git push` and `ssh` without asking (Matt's
    /// decision of 2026-12-23); ask on cursor, which has no mode for full, and a custom
    /// command, which runs in its own default mode.
    pub fn level(&self, chosen: Level) -> Level {
        match self.name() {
            "devin" | "claude" => chosen,
            "codex" => Level::Auto,
            _ => Level::Ask,
        }
    }

    /// Whether the user's level decides how this harness runs: on devin and claude.
    pub fn takes_level(&self) -> bool {
        matches!(self.name(), "devin" | "claude")
    }

    /// The agent eevee runs, with the deny rules `rules` renders for Devin and Claude.
    fn agent(&self, rules: &Rules) -> Result<Agent, String> {
        Ok(match self {
            Harness::Preset {
                name: "devin",
                model,
            } => Agent::Devin {
                model: model.clone(),
                options: DevinOptions {
                    reject: rules.devin()?,
                    ..DevinOptions::default()
                },
            },
            Harness::Preset { name: "claude", .. } => Agent::Claude {
                model: None,
                options: ClaudeOptions {
                    disallowed_tools: rules.claude()?,
                    partial_messages: true,
                    ..ClaudeOptions::default()
                },
            },
            Harness::Preset { name: "codex", .. } => Agent::Codex {
                model: None,
                options: CodexOptions::default(),
            },
            Harness::Preset { model, .. } => Agent::Cursor {
                model: model.clone(),
                options: CursorOptions::default(),
            },
            Harness::Custom { command, env } => Agent::Acp {
                command: command.clone(),
                env: env.clone(),
            },
        })
    }
}

/// Golem's deny list for one chat: eevee-chat's, with Golem's state, and the run database.
struct Rules<'a> {
    places: deny::Places,
    run_db: &'a Path,
    workdir: &'a Path,
}

impl Rules<'_> {
    /// The run database and what SQLite and the daemon keep beside it, unless the state folder,
    /// whose every entry eevee-chat's list names, holds it.
    fn database(&self) -> Vec<String> {
        if self.run_db.starts_with(&self.places.plugin_state) {
            return Vec::new();
        }
        let db = self.run_db.display().to_string();
        DB_SUFFIXES
            .iter()
            .map(|suffix| format!("{db}{suffix}"))
            .collect()
    }

    fn devin(&self) -> Result<Vec<String>, String> {
        let mut rules = deny::devin(&self.places, self.workdir)?;
        rules.extend(self.database().iter().map(|path| format!("Write({path})")));
        Ok(rules)
    }

    /// An absolute path starts with `//` in Claude Code's rules.
    fn claude(&self) -> Result<Vec<String>, String> {
        let mut rules = deny::claude(&self.places, self.workdir)?;
        rules.extend(self.database().iter().map(|path| format!("Edit(/{path})")));
        Ok(rules)
    }
}

/// The entries of Golem's state folder the agent's file tools may write: its experiments'
/// folders and the chats' working folders.
const WRITABLE: [&str; 2] = ["experiments", WORK];

/// Golem's state folder, of which the agent may write only `WRITABLE`.
fn places() -> deny::Places {
    deny::Places {
        plugin_state: crate::state::state_dir(),
        writable: WRITABLE.map(String::from).to_vec(),
    }
}

/// Golem's chats in eevee-chat's host in the daemon (at most `CONCURRENCY` at once): each chat's
/// session runs `spec`'s spec, with Golem's tools (`golem mcp`, as `golem`) and the read-only
/// commands allowed, and stays open while the host runs. Its session needs nothing undone once
/// it closes: a deleted chat's host deletes its rows and folder as it gives the chat up
/// (`super::ChatStore`), after the session has closed as gone.
pub struct Golem;

impl Product for Golem {
    fn open(&self, opening: &Opening) -> Result<Plan, String> {
        let golem = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("golem"));
        let mut spec = spec(opening.chat, opening.settings)?;
        eevee_chat::choice::apply(opening.settings, &mut spec)?;
        Ok(Plan {
            tools: vec![ToolServer {
                name: super::tools::SERVER.into(),
                command: vec![golem.display().to_string(), "mcp".into()],
            }],
            reads: true,
            choices: Some(super::lists()),
            ..Plan::new(spec)
        })
    }
}

/// The spec chat `chat`'s session runs, from the harness setting it keeps: at the chat's own
/// level, with the user's settings and Golem's deny list, in the chat's folder, with no turn
/// timeout. `Golem::open` applies the chat's choice to it.
pub fn spec(chat: &ChatId, setting: &Value) -> Result<RunSpec, String> {
    let id = row_id(chat).ok_or_else(|| format!("{chat} isn't a Golem chat"))?;
    let mut harness = Harness::from_setting(setting)?;
    let workdir = make_folder(&id)
        .map_err(|error| format!("Couldn't create {}: {error}", super::folder(&id).display()))?;
    let settings = crate::settings::load().map_err(|error| error.to_string())?;
    // A chat whose choice names no model runs the settings' model for its AI, its Default.
    if let Harness::Preset { name, model } = &mut harness
        && model.is_none()
        && *name != "cursor"
    {
        *model = default_model(&settings, name);
    }
    // Devin and Claude keep their own level (`Harness::from_setting`); the others' level doesn't
    // depend on one.
    let level = harness.level(own_level(setting)?.unwrap_or(Level::Ask));
    let run_db = crate::settings::run_db_path(&settings);
    let rules = Rules {
        places: places(),
        run_db: &run_db,
        workdir: &workdir,
    };
    let agent = harness.agent(&rules)?;
    let effort =
        matches!(agent, Agent::Claude { .. } | Agent::Codex { .. }).then_some(Effort::High);
    if level == Level::Full {
        warn_full();
    }
    Ok(RunSpec {
        agent,
        profile: Profile {
            level,
            settings: Settings::User,
            folders: Vec::new(),
            network: true,
            web: true,
            effort,
            keep_session: true,
        },
        workdir: workdir.clone(),
        placement: Placement::Local,
        login: Login::Stored,
        additions: Additions {
            env: harness_env(&harness)?,
            ..Additions::default()
        },
        system_prompt: Some(preamble(&rules.places)),
        answer_schema: None,
        resume: None,
        // A turn too long to have a deadline: a chat's turn runs until it ends or is stopped.
        timeout: Duration::MAX,
        transcript_dir: transcripts(&id),
        // The user's own setting, chat_level, chose full on this Mac.
        allow_full_locally: level == Level::Full,
        parent_env: None,
        before: Vec::new(),
        services: Vec::new(),
        after: Vec::new(),
    })
}

/// What a new session's first prompt opens with: the skill, the chart guide, and what the deny
/// list refuses.
fn preamble(places: &deny::Places) -> String {
    format!(
        "You are the agent in the chat on Golem's Hill climbs page, and the user writes to you \
         there. Follow the skill below; Golem's actions are your `golem` tools, and the \
         experiments you create with them show beside the chat.\n\n{SKILL}\n\n# Showing \
         charts\n\nThe chat draws the charts you write in your replies compact, and Maximize \
         opens one drawn full.\n\n{VIEW_GUIDE}\n{}",
        deny::note(places)
    )
}

/// The data folder the chats' Devin runs with: `<state>/chats/.devin-data`, holding a link to the
/// user's Devin login so the agent signs in as the user.
fn devin_data() -> Result<PathBuf, String> {
    let data = crate::state::state_dir().join("chats").join(".devin-data");
    let login = data.join("devin").join("credentials.toml");
    let user_data = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or("HOME isn't set, so Golem can't find Devin's login")?;
    let source = user_data.join("devin").join("credentials.toml");
    std::fs::create_dir_all(login.parent().expect("the login has a folder"))
        .map_err(|error| format!("Couldn't create {}: {error}", data.display()))?;
    if std::fs::read_link(&login).ok().as_deref() != Some(source.as_path()) {
        let _ = std::fs::remove_file(&login);
        std::os::unix::fs::symlink(&source, &login).map_err(|error| {
            format!(
                "Couldn't link Devin's login into {}: {error}",
                data.display()
            )
        })?;
    }
    Ok(data)
}

/// The variables the agent runs with on top of eevee's minimal environment: the daemon's,
/// without Devin Desktop's and HOME (eevee's own), then a custom command's own, Devin's data
/// folder for the devin preset, and the stored read-only GitHub token as `GH_TOKEN`
/// (`crate::github_token`).
fn harness_env(harness: &Harness) -> Result<BTreeMap<String, String>, String> {
    let mut env: BTreeMap<String, String> = eevee::env::process_env()
        .into_iter()
        .filter(|(key, _)| !WITHHELD.contains(&key.as_str()))
        .collect();
    if let Harness::Custom { env: own, .. } = harness {
        env.extend(own.clone());
    }
    if harness.name() == "devin" {
        // Devin keeps its sessions in its data folder, which Devin Desktop lists as recents; a
        // data folder of the chats' own keeps them out of that list, with only the login linked.
        env.insert("XDG_DATA_HOME".into(), devin_data()?.display().to_string());
    }
    match crate::github_token::stored() {
        Ok(Some(token)) => {
            env.insert("GH_TOKEN".into(), token);
        }
        Ok(None) => warn_github_login(),
        // A token stored but unreadable, such as in a locked Keychain, stops the chat rather
        // than giving its agent the user's login, which can write.
        Err(error) => return Err(format!("Couldn't read the chat's GitHub token: {error}")),
    }
    Ok(env)
}

/// Says on the daemon's error output, once per daemon start, that a chat runs at full, as its
/// first session at full opens.
fn warn_full() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        eprintln!(
            "golem daemon: warning: the chat's agent runs at full, where nothing asks, with \
             Golem's deny list (Devin in bypass mode, Claude in bypassPermissions mode); set \
             chat_level = \"ask\" to be asked instead"
        )
    });
}

/// Says on the daemon's error output, once per daemon start, that no read-only GitHub token is
/// stored, so the chat's agent's `gh` can write as the user, or, without a Keychain, uses
/// whatever login it finds. The chat still runs, since its agent builds datasets with `gh`.
fn warn_github_login() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        if crate::github_token::KEYCHAIN {
            eprintln!(
                "golem daemon: warning: no read-only GitHub token is stored, so the chat's agent \
                 uses your full GitHub login, which can write; store one with `golem \
                 set-github-token`"
            )
        } else {
            eprintln!(
                "golem daemon: this system has no Keychain for a read-only GitHub token, so the \
                 chat's agent's gh uses whatever login it finds"
            )
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harness(setting: Value) -> Harness {
        Harness::from_setting(&setting).unwrap()
    }

    #[test]
    fn a_preset_is_its_name_and_a_missing_setting_is_devin() {
        let devin = Harness::from_settings(&json!({})).unwrap();
        assert_eq!(devin.setting(), json!({"ai": "devin"}));
        assert_eq!(
            Harness::from_settings(&json!({"chat_harness": " claude "}))
                .unwrap()
                .setting(),
            json!({"ai": "claude"})
        );
        let codex = Harness::from_settings(&json!({"chat_harness": "codex"})).unwrap();
        assert_eq!(codex.name(), "codex");
        // A chat keeps eevee-chat's choice and its own level, which the harness reads back.
        let kept = json!({"ai": "devin", "model": "swe-2-high", "context_budget": 500_000,
                          "level": "ask"});
        assert_eq!(
            harness(kept.clone()),
            Harness::Preset {
                name: "devin",
                model: Some("swe-2-high".into())
            }
        );
        assert_eq!(own_level(&kept), Ok(Some(Level::Ask)));
        assert_eq!(own_level(&json!({"ai": "codex"})), Ok(None));
        assert_eq!(harness(json!({"ai": "codex"})).name(), "codex");
        for (value, message) in [
            (
                json!({"ai": "devin", "level": "auto"}),
                "a chat's level must be",
            ),
            // Devin and Claude keep their level; eevee-chat's choice names every AI but cursor.
            (json!({"ai": "claude"}), "chat_harness.level is missing"),
            (json!("devin"), "chat_harness must be {\"ai\": \"devin\"}"),
            (
                json!({"preset": "claude", "model": "m"}),
                "chat_harness must be {\"ai\": \"claude\"}",
            ),
            (
                json!({"ai": "devin", "env": {}}),
                "chat_harness.env is not one of ai",
            ),
            (json!({"ai": "cursor"}), "the chat's settings choose no AI"),
        ] {
            let error = Harness::from_setting(&value).unwrap_err();
            assert!(error.starts_with(message), "{value}: {error}");
        }
    }

    #[test]
    fn the_model_setting_goes_to_devin_and_cursor_and_a_chat_keeps_it() {
        let cursor = Harness::from_settings(
            &json!({"chat_harness": "cursor", "chat_harness_model": " gemini-4-neon "}),
        )
        .unwrap();
        assert_eq!(
            cursor.setting(),
            json!({"preset": "cursor", "model": "gemini-4-neon"})
        );
        assert_eq!(Harness::from_setting(&cursor.setting()).unwrap(), cursor);
        let plain =
            Harness::from_settings(&json!({"chat_harness": "cursor", "chat_harness_model": " "}))
                .unwrap();
        assert_eq!(plain.setting(), json!("cursor"));
        let codex =
            Harness::from_settings(&json!({"chat_harness": "codex", "chat_harness_model": "m"}))
                .unwrap();
        assert_eq!(codex.setting(), json!({"ai": "codex"}));
        let devin =
            Harness::from_settings(&json!({"chat_harness": "devin", "chat_harness_model": "m"}))
                .unwrap();
        assert_eq!(devin.setting(), json!({"ai": "devin", "model": "m"}));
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

    /// Rules over a state folder that holds `experiments`, a chat's working folder, and
    /// `settings.toml`, and a run database outside it.
    fn rules(root: &Path) -> (deny::Places, PathBuf, PathBuf) {
        let state = root.join("state");
        let workdir = state.join(WORK).join("chat-1");
        std::fs::create_dir_all(state.join("experiments")).unwrap();
        std::fs::create_dir_all(&workdir).unwrap();
        std::fs::write(state.join("settings.toml"), "").unwrap();
        let places = deny::Places {
            plugin_state: state.clone(),
            writable: WRITABLE.map(String::from).to_vec(),
        };
        (places, root.join("runs.db"), workdir)
    }

    #[test]
    fn each_preset_runs_eevees_own_session_and_devin_and_claude_get_the_deny_list() {
        let root = tempfile::tempdir().unwrap();
        let (places, run_db, workdir) = rules(root.path());
        let rules = Rules {
            places,
            run_db: &run_db,
            workdir: &workdir,
        };
        let (s, db) = (rules.places.plugin_state.display(), run_db.display());
        let Agent::Devin { model, options } =
            harness(json!({"ai": "devin", "model": "m", "level": "full"}))
                .agent(&rules)
                .unwrap()
        else {
            panic!("not Devin");
        };
        assert_eq!(model.as_deref(), Some("m"));
        for rule in [
            "Exec(sudo)".to_string(),
            format!("Write({s}/settings.toml)"),
            format!("Write({s}/chats/**)"),
            format!("Write({db})"),
            format!("Write({db}-wal)"),
        ] {
            assert!(options.reject.contains(&rule), "no {rule}");
        }
        for writable in WRITABLE {
            let rule = format!("Write({s}/{writable}/**)");
            assert!(!options.reject.contains(&rule), "{rule}");
        }
        // The workdir's own agent config is refused, though the folder is writable.
        assert!(
            options
                .reject
                .contains(&format!("Write({s}/{WORK}/chat-1/.devin/**)"))
        );
        let Agent::Claude { options, .. } = harness(json!({"ai": "claude", "level": "full"}))
            .agent(&rules)
            .unwrap()
        else {
            panic!("not Claude");
        };
        for rule in [
            "Bash(sudo *)".to_string(),
            format!("Edit(/{s}/chats/**)"),
            format!("Edit(/{db})"),
        ] {
            assert!(options.disallowed_tools.contains(&rule), "no {rule}");
        }
        let work = format!("Edit(/{s}/{WORK}/**)");
        assert!(!options.disallowed_tools.contains(&work), "{work}");
        assert!(options.partial_messages);
        assert!(matches!(
            harness(json!({"ai": "codex"})).agent(&rules).unwrap(),
            Agent::Codex { .. }
        ));
        assert!(matches!(
            harness(json!("cursor")).agent(&rules).unwrap(),
            Agent::Cursor { .. }
        ));
        let custom = json!({"command": ["a", "--acp"], "env": {"X": "1"}});
        assert_eq!(
            harness(custom).agent(&rules).unwrap(),
            Agent::Acp {
                command: vec!["a".into(), "--acp".into()],
                env: BTreeMap::from([("X".into(), "1".into())]),
            }
        );
        // A run database in the state folder is named there already.
        let inside = rules.places.plugin_state.join("runs.db");
        let rules = Rules {
            run_db: &inside,
            ..rules
        };
        assert!(rules.database().is_empty());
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
        for chosen in [Level::Full, Level::Ask] {
            let devin = Harness::from_settings(&json!({"chat_harness": "devin"})).unwrap();
            let claude = Harness::from_settings(&json!({"chat_harness": "claude"})).unwrap();
            let codex = Harness::from_settings(&json!({"chat_harness": "codex"})).unwrap();
            assert_eq!(devin.level(chosen), chosen);
            assert_eq!(claude.level(chosen), chosen);
            // Codex has no rules by name; it stays in its sandbox, where it may push.
            assert_eq!(codex.level(chosen), Level::Auto);
            assert_eq!(harness(json!("cursor")).level(chosen), Level::Ask);
            assert_eq!(harness(json!({"command": ["a"]})).level(chosen), Level::Ask);
        }
    }

    #[test]
    fn a_custom_command_keeps_its_arguments_and_environment() {
        let value = json!({"command": ["python3", "agent.py"], "env": {"MODE": "test"}});
        let custom = harness(value.clone());
        assert_eq!(custom.name(), "custom");
        assert_eq!(custom.setting(), value);
        assert_eq!(
            harness(json!({"command": ["agent"]})).setting(),
            json!({"command": ["agent"], "env": {}})
        );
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
