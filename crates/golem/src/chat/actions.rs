//! The plugin actions the page drives its chat with, each a call into eevee-chat's actions on
//! `ChatStore`: create a chat, list chats, read one, send the agent a message or queue it, edit,
//! remove, or steer a queued message, stop its turn, answer its approval or question, and
//! delete the chat. Each writes the run database and exits; the daemon's host does the agent's
//! work, so no action spends anything. `chat-send` and `chat-steer` start a paid agent turn
//! without confirmation, since confirming every message would make the chat unusable; an answer
//! lets the agent run what it asked to, so `chat-approve` is confirmed, as `chat-delete` is.

use std::path::Path;

use eevee_chat::store::{Reply, Steer};
use eevee_chat::{ChatId, Kind, actions};
use serde_json::{Value, json};

use super::spec::Harness;
use super::{ChatStore, Deletion, Listed, chat_id, folder, remove_folder, row_id};
use crate::confirm;
use crate::failure::{Failure, Result, configuration, refused};

/// How much of a chat's first message its title shows, in characters.
const TITLE_CHARS: usize = 120;
/// How much of the title chat-delete's confirmation quotes, in characters.
const QUOTED_TITLE_CHARS: usize = 60;
/// What each chat is for, which the confirmation of each answer to its agent names.
const CONTEXT: &str = "Golem's Hill climbs chat";

fn open(path: &Path) -> Result<ChatStore> {
    ChatStore::open(path).map_err(|e| configuration(e.to_string()))
}

fn refusal(error: eevee_chat::Error) -> Failure {
    match error.kind {
        Kind::NotFound | Kind::Refused => refused(error.message),
        _ => Failure::Other(error.message),
    }
}

/// The chat `id` names, `chat-` and 8 hex digits.
fn parse(id: &str) -> Result<ChatId> {
    chat_id(id).ok_or_else(|| refused(format!("There is no chat {id}.")))
}

/// The harness's name as a chat shows it: a preset's, or "custom".
fn harness_name(setting: &Value) -> String {
    Harness::from_setting(setting)
        .map_or_else(|_| "unknown".into(), |harness| harness.name().into())
}

/// `chat-read`, which every other chat action prints too: the chat's id, when it was made, its
/// harness, the experiments its agent created, newest first, and the chat in eevee-chat's
/// format, which the page's AgentChat draws.
// Prints every item; if long chats near the 8 MiB Prompting Time passes to a page, print only
// the newest items and how many came before.
pub fn view(store: &ChatStore, chat: &ChatId) -> Result<Value> {
    let listed = store.listed(chat).map_err(refusal)?;
    let read = actions::read(store, chat).map_err(refusal)?;
    Ok(json!({
        "chat_id": listed.id,
        "created_at": listed.created_at,
        "harness": harness_name(&listed.harness),
        "experiments": store.experiments(&listed.id).map_err(refusal)?,
        "chat": read,
    }))
}

/// The chat's first message on one line, its spaces collapsed.
fn first_message(store: &ChatStore, id: &str) -> Result<String> {
    let first = store.first_user_text(id).map_err(refusal)?;
    Ok(first
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}

/// `chats`: one line per chat, newest first, titled by its first message, with the experiments its
/// agent made, newest first.
pub fn card(store: &ChatStore, listed: &Listed) -> Result<Value> {
    let title: String = first_message(store, &listed.id)?
        .chars()
        .take(TITLE_CHARS)
        .collect();
    Ok(json!({
        "chat_id": listed.id,
        "created_at": listed.created_at,
        "harness": harness_name(&listed.harness),
        "status": listed.status,
        "title": title,
        "experiments": store.experiments(&listed.id).map_err(refusal)?,
    }))
}

pub fn list(path: &Path) -> Result<Value> {
    let store = open(path)?;
    let chats = (store.list().map_err(refusal)?.iter())
        .map(|listed| card(&store, listed))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"format": 1, "chats": chats}))
}

/// `chat-new`: an idle chat with the harness the settings choose now, and its folder.
pub fn new_chat(path: &Path, settings: &Value) -> Result<Value> {
    let harness = Harness::from_settings(settings).map_err(configuration)?;
    let store = open(path)?;
    let chat = actions::new_chat(&store, harness.setting(), Some(CONTEXT)).map_err(refusal)?;
    std::fs::create_dir_all(folder(&row_id(&chat).expect("a Golem chat")))?;
    let _ = crate::notify_runs_changed();
    view(&store, &chat)
}

pub fn read(path: &Path, id: &str) -> Result<Value> {
    view(&open(path)?, &parse(id)?)
}

/// Makes `change` to chat `id` and prints the chat.
fn change(
    path: &Path,
    id: &str,
    change: impl FnOnce(&ChatStore, &ChatId) -> eevee_chat::Result<()>,
) -> Result<Value> {
    let (store, chat) = (open(path)?, parse(id)?);
    change(&store, &chat).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    view(&store, &chat)
}

/// `chat-send`: an idle chat waits for the daemon to run the message; while the agent's turn
/// runs, the message is queued, and runs once the turns before it end.
pub fn send(path: &Path, id: &str, text: &str) -> Result<Value> {
    change(path, id, |store, chat| actions::send(store, chat, text))
}

/// `chat-queue-edit`: replaces the text of a queued message the daemon hasn't sent.
pub fn queue_edit(path: &Path, id: &str, queue_id: &str, text: &str) -> Result<Value> {
    change(path, id, |store, chat| {
        actions::queue_edit(store, chat, queue_id, text)
    })
}

/// `chat-queue-remove`: drops a queued message the daemon hasn't sent.
pub fn queue_remove(path: &Path, id: &str, queue_id: &str) -> Result<Value> {
    change(path, id, |store, chat| {
        actions::queue_remove(store, chat, queue_id)
    })
}

/// `chat-queue-resume`: lets a queue Stop held go again.
pub fn queue_resume(path: &Path, id: &str) -> Result<Value> {
    change(path, id, |store, chat| actions::queue_resume(store, chat))
}

/// `chat-steer`: has a queued message, or new text, run next: the daemon stops the agent's turn
/// and then runs it, or runs it now on an idle chat.
pub fn steer(path: &Path, id: &str, queue_id: Option<&str>, text: Option<&str>) -> Result<Value> {
    let message = match (queue_id, text) {
        (Some(queue_id), None) => Steer::Queued(queue_id.into()),
        (None, Some(text)) => Steer::Text(text.into()),
        _ => {
            return Err(refused(
                "Name a queued message with --queue, or give the message.",
            ));
        }
    };
    change(path, id, |store, chat| actions::steer(store, chat, message))
}

/// `chat-cancel`: drops a message the daemon hasn't run, or has the daemon stop the agent's
/// turn, which denies what it waits on; the queue is held until resumed. An idle chat stays as
/// it is.
pub fn cancel(path: &Path, id: &str) -> Result<Value> {
    change(path, id, |store, chat| actions::stop(store, chat))
}

/// `chat-approve`, which Prompting Time confirms: answers the approval `request` the agent waits
/// on with one of its options, and with `guidance` rejects the call once and gives the agent
/// the guidance as the user's next message; or answers its question `request` with `answers`, one
/// per question. `--print` saves eevee-chat's text for the answer (the chat, its context, what the
/// agent asks, the answer, and the guidance) and prints its fingerprint; `--expect` records the
/// answer with that fingerprint, which the daemon's host checks against its own text before it
/// answers the agent. A text that changed since answers nothing and exits 13.
pub fn approve(
    path: &Path,
    id: &str,
    request: &str,
    option: Option<&str>,
    guidance: Option<&str>,
    answers: Vec<String>,
    flags: &confirm::Flags,
) -> Result<Option<Value>> {
    let reply = match (option, answers.is_empty()) {
        (Some(option), true) => Reply::Option {
            option: option.into(),
            guidance: guidance.map(str::to_string),
        },
        (None, false) if guidance.is_none() => Reply::Answers(answers),
        _ => {
            return Err(refused(
                "Answer an approval with --option, with --guide or without, or a question with \
                 --answer; nothing was answered.",
            ));
        }
    };
    let (store, chat) = (open(path)?, parse(id)?);
    let text = actions::answer_text(&store, &chat, request, &reply).map_err(refusal)?;
    let what = format!("answer the agent in chat {id}");
    if !confirm::confirmed("chat-approve", &text, flags, &what)? {
        return Ok(None);
    }
    let fingerprint = actions::fingerprint(&text);
    actions::answer_apply(&store, &chat, request, reply, &fingerprint).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    view(&store, &chat).map(Some)
}

/// The chat-delete request the user confirms: what goes and what stays, so its fingerprint
/// changes when either does. Its messages are the user's and the agent's, queued ones included;
/// tool calls and requests go too but aren't counted.
fn delete_request(path: &Path, store: &ChatStore, chat: &ChatId) -> Result<Value> {
    let listed = store.listed(chat).map_err(refusal)?;
    let read = actions::read(store, chat).map_err(refusal)?;
    let id = listed.id.as_str();
    let said = (read.items.iter())
        .filter(|item| {
            matches!(
                item,
                eevee_chat::format::Item::User { .. } | eevee_chat::format::Item::Assistant { .. }
            )
        })
        .count();
    let messages = said + read.queue.len();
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
    use eevee_chat::format::Status;
    // A waiting message the agent hasn't read is one of the messages deleted.
    if matches!(
        read.status,
        Status::Running | Status::NeedsYou | Status::Stopping
    ) {
        summary += " Golem stops its agent's turn first.";
    }
    Ok(json!({
        "action": "chat-delete",
        "chat_id": id,
        "title": first.chars().take(TITLE_CHARS).collect::<String>(),
        "created_at": listed.created_at,
        "summary": summary,
        "folder": folder(id).display().to_string(),
        "experiments_kept": experiments,
        "run_database": path.display().to_string(),
    }))
}

/// `chat-delete`, after Prompting Time's confirmation: deletes the chat's items, queue, and folder,
/// and the link from its experiments, which stay. A chat the daemon's host holds is left for the
/// host, which stops its turn and session first, and every action treats it as gone from now on.
pub fn delete(path: &Path, id: &str, flags: &confirm::Flags) -> Result<()> {
    let (store, chat) = (open(path)?, parse(id)?);
    let text = confirm::request_text(&delete_request(path, &store, &chat)?);
    if !confirm::confirmed("chat-delete", &text, flags, &format!("delete {id}"))? {
        return Ok(());
    }
    let deletion = store.delete(&chat).map_err(refusal)?;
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
