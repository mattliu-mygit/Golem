//! The plugin actions the page drives its chat with: create a chat, list chats, read one, send
//! the agent a message or queue it, edit, remove, or steer a queued message, answer the agent's
//! permission request, cancel its turn, and delete the chat. Each writes
//! the run database and exits; the daemon's chat host does the agent's work, so no action spends
//! anything, and only chat-delete asks for a confirmation: the user's own message is the request,
//! and what the agent wants to do that needs permission comes back as a permission request.

use std::path::Path;

use serde_json::{Value, json};

use super::harness::Harness;
use super::{Chat, ChatStore, Deletion, Steer, folder, new_id, remove_folder};
use crate::confirm;
use crate::failure::{Failure, Result, configuration, refused};
use crate::runs::store::StoreError;

/// How much of a chat's first message its title shows, in characters.
const TITLE_CHARS: usize = 120;
/// How much of the title chat-delete's confirmation quotes, in characters.
const QUOTED_TITLE_CHARS: usize = 60;

fn open(path: &Path) -> Result<ChatStore> {
    ChatStore::open(path).map_err(|e| configuration(e.to_string()))
}

fn refusal(error: StoreError) -> Failure {
    match error {
        StoreError::Database(text) => Failure::Other(text),
        StoreError::Conflict(text) | StoreError::Invalid(text) => refused(text),
    }
}

/// The chat, unless there is none or it is being deleted.
fn chat(store: &ChatStore, id: &str) -> Result<Chat> {
    store
        .get(id)
        .map_err(refusal)?
        .filter(|found| found.status != "deleting")
        .ok_or_else(|| refused(format!("There is no chat {id}.")))
}

/// The harness's name as a chat shows it: a preset's, or "custom".
fn harness_name(setting: &Value) -> String {
    Harness::from_setting(setting).map_or_else(|_| "unknown".into(), |harness| harness.name)
}

/// `chat-read`, which every other chat action prints too: the chat, every item in order, then
/// each queued message front first, how many are queued, and the experiments its agent created,
/// newest first. A queued item's `seq` follows the last item's, so it changes as items arrive;
/// its `queue_id` names it.
// Prints every item; if long chats near the 8 MiB Prompting Time passes to a page, print only
// the newest items and how many came before.
pub fn view(store: &ChatStore, found: &Chat) -> Result<Value> {
    let id = found.chat_id.as_str();
    let mut items = store.items(id).map_err(refusal)?;
    let queued = store.queued(id).map_err(refusal)?;
    let queue = queued.len();
    let mut seq = items
        .last()
        .and_then(|item| item["seq"].as_i64())
        .unwrap_or(0);
    for mut item in queued {
        seq += 1;
        item["seq"] = json!(seq);
        items.push(item);
    }
    Ok(json!({
        "format": 1,
        "chat_id": id,
        "created_at": found.created_at,
        "harness": harness_name(&found.harness),
        "status": found.status,
        "error": found.error,
        "items": items,
        "queue": queue,
        "queue_held": store.queue_held(id).map_err(refusal)?,
        "experiments": store.experiments(id).map_err(refusal)?,
    }))
}

fn read_again(store: &ChatStore, id: &str) -> Result<Value> {
    view(store, &chat(store, id)?)
}

/// The chat's first message on one line, its spaces collapsed.
fn first_message(store: &ChatStore, id: &str) -> Result<String> {
    let first = store
        .first_user_text(id)
        .map_err(refusal)?
        .unwrap_or_default();
    Ok(first.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// `chats`: one line per chat, newest first, titled by its first message, with the experiments its
/// agent made, newest first.
pub fn card(store: &ChatStore, found: &Chat) -> Result<Value> {
    let title: String = first_message(store, &found.chat_id)?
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

fn nonempty(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(refused("The message is empty; nothing was sent."));
    }
    Ok(())
}

/// `chat-send`: saves the message to an idle chat, and the daemon sends it to the agent; while
/// the agent's turn runs, queues it, and the daemon sends it once the turns before it end.
pub fn send(path: &Path, id: &str, text: &str) -> Result<Value> {
    nonempty(text)?;
    let store = open(path)?;
    store.send(id, text).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}

/// `chat-queue-edit`: replaces the text of a queued message the daemon hasn't sent.
pub fn queue_edit(path: &Path, id: &str, queue_id: &str, text: &str) -> Result<Value> {
    nonempty(text)?;
    let store = open(path)?;
    store.queue_edit(id, queue_id, text).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}

/// `chat-queue-remove`: drops a queued message the daemon hasn't sent.
pub fn queue_remove(path: &Path, id: &str, queue_id: &str) -> Result<Value> {
    let store = open(path)?;
    store.queue_remove(id, queue_id).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}

/// `chat-queue-resume`: lets a queue Stop held go again.
pub fn queue_resume(path: &Path, id: &str) -> Result<Value> {
    let store = open(path)?;
    store.resume_queue(id).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}

/// `chat-steer`: has a queued message, or new text, run next: the daemon cancels the agent's
/// turn and then sends it, or sends it now to an idle chat.
pub fn steer(path: &Path, id: &str, queue_id: Option<&str>, text: Option<&str>) -> Result<Value> {
    let message = match (queue_id, text) {
        (Some(queue_id), None) => Steer::Queued(queue_id),
        (None, Some(text)) => {
            nonempty(text)?;
            Steer::Text(text)
        }
        _ => {
            return Err(refused(
                "Name a queued message with --queue, or give the message.",
            ));
        }
    };
    let store = open(path)?;
    store.steer(id, message).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    read_again(&store, id)
}

/// `chat-approve`: saves the answer to the agent's waiting permission request, question, or plan;
/// the daemon passes it on.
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

/// The chat-delete request the user confirms: what goes and what stays, so its fingerprint
/// changes when either does. Its messages are the user's and the agent's, queued ones included;
/// tool calls and requests go too but aren't counted.
fn delete_request(path: &Path, store: &ChatStore, found: &Chat) -> Result<Value> {
    let id = found.chat_id.as_str();
    let items = store.items(id).map_err(refusal)?;
    let messages = items
        .iter()
        .filter(|item| item["kind"] == "user" || item["kind"] == "agent")
        .count()
        + store.queued(id).map_err(refusal)?.len();
    let experiments = store.experiments(id).map_err(refusal)?;
    let first = first_message(store, id)?;
    let named = if first.is_empty() {
        id.to_string()
    } else if first.chars().count() > QUOTED_TITLE_CHARS {
        let cut: String = first.chars().take(QUOTED_TITLE_CHARS).collect();
        format!("'{}…'", cut.trim_end())
    } else {
        format!("'{first}'")
    };
    let mut summary = format!("Delete chat {named}? ");
    summary += &match messages {
        0 => "It has no messages.".to_string(),
        1 => "Its 1 message is deleted.".to_string(),
        n => format!("Its {n} messages are deleted."),
    };
    match experiments.len() {
        0 => {}
        1 => summary += " Its 1 experiment is kept.",
        n => summary += &format!(" Its {n} experiments are kept."),
    }
    // A waiting message the agent hasn't read is one of the messages deleted.
    if matches!(
        found.status.as_str(),
        "running" | "needs_you" | "cancelling"
    ) {
        summary += " Golem stops its agent's turn first.";
    }
    Ok(json!({
        "action": "chat-delete",
        "chat_id": id,
        "title": first.chars().take(TITLE_CHARS).collect::<String>(),
        "created_at": found.created_at,
        "summary": summary,
        "folder": folder(id).display().to_string(),
        "experiments_kept": experiments,
        "run_database": path.display().to_string(),
    }))
}

/// `chat-delete`, after Prompting Time's confirmation: deletes the chat's items, queue, and folder,
/// and the link from its experiments, which stay. A chat the daemon hosts is left for the daemon,
/// which stops its turn and harness first, and every action treats it as gone from now on.
pub fn delete(path: &Path, id: &str, flags: &confirm::Flags) -> Result<()> {
    let store = open(path)?;
    let found = chat(&store, id)?;
    let text = confirm::request_text("chat-delete", vec![delete_request(path, &store, &found)?]);
    if !confirm::confirmed("chat-delete", &text, flags, &format!("delete {id}"))? {
        return Ok(());
    }
    let deletion = store.delete(id).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    match deletion {
        Deletion::Now => {
            remove_folder(id).map_err(|error| {
                Failure::Other(format!(
                    "Deleted {id}, but not its folder {}: {error}",
                    folder(id).display()
                ))
            })?;
            println!("Deleted {id}.");
        }
        Deletion::ByDaemon => {
            println!(
                "Deleting {id}: Golem's daemon stops its agent, then deletes the chat and its folder."
            )
        }
    }
    Ok(())
}
