//! Golem's actions as the chat agent's tools, which `golem mcp` serves over MCP to the agent's
//! CLI (eevee-chat's `tools::serve`, with its built-in `propose`), and which every CLI runs
//! without asking. They are the actions the hill-climb skill has the agent run that only read or
//! change a draft: creating an experiment, which links it to the chat, its plan, its status and
//! results, and its chart views. Starting, resuming, and installing are confirmed actions, never
//! tools: the agent asks the user to press Start, Resume, or Install on the page, where Prompting
//! Time asks them to confirm.
//!
//! Each tool returns what the action prints, and a refusal as the call's error, which the agent
//! reads.

use std::path::PathBuf;

use eevee_chat::tools::{self, Tool};
use serde_json::{Value, json};

use super::ChatStore;
use crate::experiments::{actions, views};
use crate::failure::{Failure, Result};

/// The tool server's name, which names its tools to the agent, such as Claude's
/// `mcp__golem__experiment_new`.
pub const SERVER: &str = "golem";

/// `golem mcp`: serves the tools to the CLI on stdin and stdout, for the chat its environment
/// names (`EEVEE_CHAT_ID`), until stdin ends.
pub fn serve(run_db: &std::path::Path) -> Result<()> {
    let store = ChatStore::open(run_db).map_err(|e| Failure::Other(e.to_string()))?;
    let chat = tools::chat_from_env().map_err(|e| Failure::Other(e.to_string()))?;
    let (input, output) = (std::io::stdin().lock(), std::io::stdout().lock());
    tools::serve(&served(), &store, &chat, input, output).map_err(|e| Failure::Other(e.to_string()))
}

/// The run database the settings name.
fn run_db() -> std::result::Result<PathBuf, String> {
    let settings = crate::settings::load().map_err(|e| e.to_string())?;
    Ok(crate::settings::run_db_path(&settings))
}

/// The experiment the input names.
fn experiment_id(input: &Value) -> &str {
    input["experiment_id"].as_str().unwrap_or_default()
}

fn ran(result: Result<Value>) -> std::result::Result<Value, String> {
    result.map_err(|failure| failure.to_string())
}

fn experiment_new(input: &Value) -> std::result::Result<Value, String> {
    let db = run_db()?;
    let made = ran(actions::new_experiment(&db, input["question"].as_str()))?;
    let chat = tools::chat_from_env().map_err(|e| e.to_string())?;
    let experiment = made["experiment_id"].as_str().unwrap_or_default();
    ChatStore::open(&db)
        .map_err(|e| e.to_string())?
        .link_experiment(&chat, experiment)
        .map_err(|e| e.to_string())?;
    let _ = crate::notify_runs_changed();
    Ok(made)
}

fn experiment_plan(input: &Value) -> std::result::Result<Value, String> {
    let plan = input.get("plan").map(Value::to_string);
    let revision = input["revision"].as_i64();
    ran(actions::plan(
        &run_db()?,
        experiment_id(input),
        plan.as_deref().zip(revision),
    ))
}

fn experiment_status(input: &Value) -> std::result::Result<Value, String> {
    ran(actions::status(&run_db()?, experiment_id(input)))
}

fn experiment_results(input: &Value) -> std::result::Result<Value, String> {
    ran(actions::results(&run_db()?, experiment_id(input)))
}

fn experiment_view_add(input: &Value) -> std::result::Result<Value, String> {
    let view = input["view"].to_string();
    ran(views::add(&run_db()?, experiment_id(input), &view))
}

fn experiment_view_remove(input: &Value) -> std::result::Result<Value, String> {
    let view = input["view_id"].as_str().unwrap_or_default();
    ran(views::remove(&run_db()?, experiment_id(input), view))
}

/// The input of a tool about one experiment, with `more` properties, `required` among them.
fn about_experiment(more: Value, required: &[&str]) -> Value {
    let mut properties = json!({"experiment_id": {"type": "string"}});
    properties
        .as_object_mut()
        .expect("an object")
        .extend(more.as_object().cloned().unwrap_or_default());
    let mut names = vec!["experiment_id"];
    names.extend(required);
    json!({"type": "object", "properties": properties, "required": names,
           "additionalProperties": false})
}

/// The tools `golem mcp` serves.
pub fn served() -> Vec<Tool> {
    vec![
        Tool {
            name: "experiment_new",
            description: "Creates an experiment linked to this chat: its folder (data/items, \
                data/answers, skills) and a draft plan answering the question. Returns \
                experiment_id, folder, and the plan.",
            input_schema: json!({"type": "object",
                "properties": {"question": {"type": "string"}},
                "additionalProperties": false}),
            run: experiment_new,
        },
        Tool {
            name: "experiment_plan",
            description: "Reads an experiment's plan, its plan_revision, its problems, and its \
                cost estimate; given the plan_revision read and a new plan, replaces the plan, \
                relative paths resolving under the experiment's folder. Refused when the plan \
                changed since that revision: read it again.",
            input_schema: json!({"type": "object",
                "properties": {"experiment_id": {"type": "string"},
                               "revision": {"type": "integer"},
                               "plan": {"type": "object"}},
                "required": ["experiment_id"],
                "dependentRequired": {"plan": ["revision"], "revision": ["plan"]},
                "additionalProperties": false}),
            run: experiment_plan,
        },
        Tool {
            name: "experiment_status",
            description: "An experiment's status, plan, progress counts, newest events, and \
                comparison.",
            input_schema: about_experiment(json!({}), &[]),
            run: experiment_status,
        },
        Tool {
            name: "experiment_results",
            description: "A finished experiment's comparison, verdict, accepted arms, \
                most-disagreed items, leaderboard, and chart views.",
            input_schema: about_experiment(json!({}), &[]),
            run: experiment_results,
        },
        Tool {
            name: "experiment_view_add",
            description: "Attaches a chart view (Ditto's view format) to an experiment's \
                result; refused with the problems to fix when the view doesn't fit.",
            input_schema: about_experiment(json!({"view": {"type": "object"}}), &["view"]),
            run: experiment_view_add,
        },
        Tool {
            name: "experiment_view_remove",
            description: "Removes a view an agent attached to an experiment's result.",
            input_schema: about_experiment(json!({"view_id": {"type": "string"}}), &["view_id"]),
            run: experiment_view_remove,
        },
    ]
}
