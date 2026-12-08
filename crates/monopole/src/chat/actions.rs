//! The plugin actions the page drives its chat with: create a chat, list chats, read one, send
//! the agent a message, answer the agent's permission request, and cancel its turn. Each writes
//! the run database and exits; the daemon's chat host does the agent's work, so no action spends
//! anything, and none asks for a confirmation: the user's own message is the request, and what
//! the agent wants to do that needs permission comes back as a permission request.

use std::path::Path;

use serde_json::{Value, json};

use super::harness::Harness;
use super::{Chat, ChatStore, folder, new_id};
use crate::failure::{Failure, Result, configuration, refused};
use crate::runs::store::StoreError;

/// How much of a chat's first message its title shows, in characters.
const TITLE_CHARS: usize = 120;

fn open(path: &Path) -> Result<ChatStore> {
    ChatStore::open(path).map_err(|e| configuration(e.to_string()))
}

fn refusal(error: StoreError) -> Failure {
    match error {
        StoreError::Database(text) => Failure::Other(text),
        StoreError::Conflict(text) | StoreError::Invalid(text) => refused(text),
    }
}

fn chat(store: &ChatStore, id: &str) -> Result<Chat> {
    store
        .get(id)
        .map_err(refusal)?
        .ok_or_else(|| refused(format!("There is no chat {id}.")))
}

/// The harness's name as a chat shows it: a preset's, or "custom".
fn harness_name(setting: &Value) -> String {
    Harness::from_setting(setting).map_or_else(|_| "unknown".into(), |harness| harness.name)
}

/// `chat-read`, which every other chat action prints too: the chat, every item in order, and the
/// experiments its agent created, newest first.
// Prints every item; if long chats near the 8 MiB Prompting Time passes to a page, print only
// the newest items and how many came before.
pub fn view(store: &ChatStore, found: &Chat) -> Result<Value> {
    let id = found.chat_id.as_str();
    Ok(json!({
        "format": 1,
        "chat_id": id,
        "created_at": found.created_at,
        "harness": harness_name(&found.harness),
        "status": found.status,
        "error": found.error,
        "items": store.items(id).map_err(refusal)?,
        "experiments": store.experiments(id).map_err(refusal)?,
    }))
}

fn read_again(store: &ChatStore, id: &str) -> Result<Value> {
    view(store, &chat(store, id)?)
}

/// `chats`: one line per chat, newest first, titled by its first message, with the experiments its
/// agent made, newest first.
pub fn card(store: &ChatStore, found: &Chat) -> Result<Value> {
    let first = store
        .first_user_text(&found.chat_id)
        .map_err(refusal)?
        .unwrap_or_default();
    let title: String = first
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(TITLE_CHARS)
        .collect();
    Ok(json!({
        "chat_id": found.chat_id,
        "created_at": found.created_at,
        "harness": harness_name(&found.harness),
        "status": found.status,
        "title": title,
        "experiments": store.experiments(&found.chat_id).map_err(refusal)?,
    }))
}

pub fn list(path: &Path) -> Result<Value> {
    let store = open(path)?;
    let chats = store
        .list()
        .map_err(refusal)?
        .iter()
        .map(|found| card(&store, found))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"format": 1, "chats": chats}))
}

/// `chat-new`: an idle chat with the harness the settings choose now, and its folder.
pub fn new_chat(path: &Path, settings: &Value) -> Result<Value> {
    let harness = Harness::from_settings(settings).map_err(configuration)?;
    let store = open(path)?;
    let id = new_id();
    std::fs::create_dir_all(folder(&id))?;
    let created = store.create(&id, &harness.setting()).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    view(&store, &created)
}

pub fn read(path: &Path, id: &str) -> Result<Value> {
    let store = open(path)?;
    read_again(&store, id)
}

/// `chat-send`: saves the message to an idle chat; the daemon sends it to the agent.
pub fn send(path: &Path, id: &str, text: &str) -> Result<Value> {
    if text.trim().is_empty() {
        return Err(refused("The message is empty; nothing was sent."));
    }
    let store = open(path)?;
    store.send(id, text).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}

/// `chat-approve`: saves the answer to the agent's waiting permission request; the daemon passes
/// it on.
pub fn approve(path: &Path, id: &str, request: &str, option: &str) -> Result<Value> {
    let store = open(path)?;
    store.approve(id, request, option).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}

/// `chat-cancel`: drops a message the daemon hasn't sent, or has the daemon stop the agent's
/// turn; an idle chat stays as it is.
pub fn cancel(path: &Path, id: &str) -> Result<Value> {
    let store = open(path)?;
    store.cancel(id).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}
