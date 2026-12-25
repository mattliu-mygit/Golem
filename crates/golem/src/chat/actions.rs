//! The plugin actions the page drives its chat with, each a call into eevee-chat's actions on
//! `ChatStore`: create a chat, list chats, read one, send the agent a message or queue it, edit,
//! remove, or steer a queued message, stop its turn, answer its approval or question, choose its
//! model, change its level, and delete the chat. Each writes the run database and exits; the
//! daemon's host does the agent's work, so no action spends anything. `chat-send` and
//! `chat-steer` start a paid agent turn without confirmation, since confirming every message
//! would make the chat unusable; an answer lets the agent run what it asked to, so
//! `chat-approve` is confirmed, as `chat-delete` is, and as `chat-level` is, since going to
//! full lets the agent run without asking.

use std::path::Path;

use eevee::spec::Level;
use eevee_chat::choice::Choice;
use eevee_chat::choices::Ai;
use eevee_chat::store::{Reply, Steer, Window};
use eevee_chat::{ChatId, Kind, actions};
use prompting_time_plugin::confirm::Mode;
use serde_json::{Value, json};

use super::spec::{Harness, LEVEL, chosen_level, default_model, level_word, own_level};
use super::{ChatStore, Deletion, Listed, chat_id, folder, lists, remove_folder, row_id};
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

/// The level a chat's agent runs at, `full` or `ask`, as its chip shows and changes it: the
/// chat's own. None on a harness the level doesn't change (codex, cursor, a custom command).
fn level_of(setting: &Value) -> Option<&'static str> {
    let harness = Harness::from_setting(setting).ok()?;
    let level = own_level(setting).ok().flatten()?;
    harness.takes_level().then(|| level_word(level))
}

/// `chat-read`, which every other chat action prints too: the chat's id, its title (its first
/// message on one line, which a window of a long chat may not hold), when it was made, its
/// harness, its choice of AI, model, effort, and context budget (none for a chat that keeps no
/// choice: cursor or a custom command), the model a choice without one runs when that is the
/// settings' rather than the AI's own ([`default_model`]), the level its agent
/// runs at, the experiments its agent created, newest first, and the chat in eevee-chat's
/// format, which the page's AgentChat draws: every item, or with `window` only the window's,
/// with eevee-chat's `first_seq`, `has_older`, `has_newer`, and `total` (`ChatWindow`).
pub fn view(store: &ChatStore, chat: &ChatId, window: Option<Window>) -> Result<Value> {
    let listed = store.listed(chat).map_err(refusal)?;
    let read = match window {
        None => serde_json::to_value(actions::read(store, chat).map_err(refusal)?),
        Some(window) => {
            serde_json::to_value(actions::read_window(store, chat, window).map_err(refusal)?)
        }
    }
    .expect("a chat encodes");
    let choice = Choice::of(&listed.harness).ok().flatten();
    // Settings that don't load leave the Default row the AI's own; the chat still reads.
    let default_model = (choice.as_ref())
        .zip(crate::settings::load().ok())
        .and_then(|(choice, settings)| default_model(&settings, choice.ai.name()));
    Ok(json!({
        "chat_id": listed.id,
        "title": first_message(store, &listed.id)?,
        "created_at": listed.created_at,
        "harness": harness_name(&listed.harness),
        "choice": choice,
        "default_model": default_model,
        "level": level_of(&listed.harness),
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
    let chats = (store.newest_first().map_err(refusal)?.iter())
        .map(|listed| card(&store, listed))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"format": 1, "chats": chats}))
}

/// `chat-list`: a page of the chats, newest activity first, as eevee-chat lists them
/// (`eevee_chat::format::ChatList`), for the chat's history: at most `limit`, those after the
/// cursor `before`, and with `query` only those whose title holds it. Each chat's `id` is
/// Golem's, `chat-` and 8 hex digits, which the other chat actions take.
pub fn history(
    path: &Path,
    limit: usize,
    before: Option<&str>,
    query: Option<&str>,
) -> Result<Value> {
    let store = open(path)?;
    let page = actions::list(&store, limit, before, query).map_err(refusal)?;
    let mut page = serde_json::to_value(page).expect("a chat list encodes");
    for chat in page["chats"].as_array_mut().into_iter().flatten() {
        let id = chat["id"].as_str().and_then(|id| id.parse().ok());
        chat["id"] = json!(id.as_ref().and_then(row_id));
    }
    Ok(page)
}

/// `chat-new`: an idle chat with the harness the settings choose now, or with `ai`, as the picker
/// starts one, on the settings' model when it is their AI ([`default_model`]), else its CLI's
/// default model; on devin and claude it keeps `chat_level` as its own level. Makes its folder.
pub fn new_chat(path: &Path, settings: &Value, ai: Option<&str>) -> Result<Value> {
    let harness = match ai {
        Some(ai) => {
            let name = parse_ai(ai)?.name();
            Harness::preset(name, default_model(settings, name).as_deref())
        }
        None => Harness::from_settings(settings),
    }
    .map_err(configuration)?;
    let mut setting = harness.setting();
    if harness.takes_level() {
        let level = chosen_level(settings).map_err(configuration)?;
        setting[LEVEL] = json!(level_word(level));
    }
    let store = open(path)?;
    let chat = actions::new_chat(&store, setting, Some(CONTEXT)).map_err(refusal)?;
    std::fs::create_dir_all(folder(&row_id(&chat).expect("a Golem chat")))?;
    let _ = crate::notify_runs_changed();
    view(&store, &chat, None)
}

/// `chat-read`: the whole chat, or with `window` only its items there (`view`).
pub fn read(path: &Path, id: &str, window: Option<Window>) -> Result<Value> {
    view(&open(path)?, &parse(id)?, window)
}

fn parse_ai(name: &str) -> Result<Ai> {
    name.parse().map_err(refusal)
}

/// `chat-choices <ai> [--refresh]`: the models and efforts the chat's picker offers for `ai`
/// (`eevee_chat::choices`), kept in `<cache>/chat-choices/`; with `--refresh`, read from the CLI
/// now, as the page asks once a list it got is stale. Runs the CLI's model list, never an agent.
pub fn choices(ai: &str, refresh: bool) -> Result<Value> {
    let list = actions::choices(&lists(), parse_ai(ai)?, refresh).map_err(refusal)?;
    Ok(serde_json::to_value(list).expect("a model list encodes"))
}

/// `chat-choose`: chooses the chat's model, effort, and context budget, given as eevee-chat's
/// choice in JSON, such as `{"ai": "devin", "model": "swe-2-high", "context_budget": 500000}`,
/// which its next message runs with. Refused for another AI than the chat's, for a chat that
/// keeps no choice, and for what the AI doesn't take (`eevee_chat::actions::choose`).
pub fn choose(path: &Path, id: &str, choice: &str) -> Result<Value> {
    let choice: Choice = serde_json::from_str(choice).map_err(|error| {
        refused(format!(
            "The choice isn't an AI, model, and effort: {error}"
        ))
    })?;
    change(path, id, |store, chat| {
        actions::choose(store, chat, choice, &lists())
    })
}

/// The chat-level request the user confirms: the chat, the level, and what it lets its agent do.
fn level_request(store: &ChatStore, chat: &ChatId, level: Level) -> Result<String> {
    let listed = store.listed(chat).map_err(refusal)?;
    let harness = Harness::from_setting(&listed.harness).map_err(Failure::Other)?;
    if !harness.takes_level() {
        return Err(refused(format!(
            "Chat {} runs {}, whose level Golem doesn't change: codex runs in its sandbox, and \
             cursor and a custom command ask.",
            listed.id,
            harness.name()
        )));
    }
    let does = match level {
        Level::Full => {
            "nothing asks: the agent runs every command and edit itself, refused only what \
             Golem's deny list names (Devin in bypass mode, Claude in bypassPermissions mode)"
        }
        _ => {
            "the agent runs Golem's tools and read-only commands itself and asks in the chat \
             before anything else"
        }
    };
    let word = level_word(level);
    let (which, whose) = match level {
        Level::Full => (format!("chat {}", listed.id), "the chat's"),
        _ => ("every chat".to_string(), "each chat's"),
    };
    Ok(format!(
        "Run {which} at {word}, and new chats too (chat_level = \"{word}\")\n  {does}\n  it \
         applies from {whose} next message\n"
    ))
}

fn parse_level(level: &str) -> Result<Level> {
    match level {
        "full" => Ok(Level::Full),
        "ask" => Ok(Level::Ask),
        other => Err(refused(format!("{other} isn't a level: full or ask"))),
    }
}

/// `chat-level <full|ask>`, which Prompting Time confirms, as the chat's chip goes to full: sets
/// `chat_level`, which new chats start at, and the chat's own level, or with ask every chat's
/// ([`tighten_all`]), which its session opens again with, resuming, at its next message
/// (`eevee_chat::actions::set_setting`). Going to full
/// lets the agent run without asking, so `--expect` is refused in a process the chat's agent
/// started (`confirm::confirmed`). Refused on a harness whose level Golem doesn't change.
pub fn set_level(path: &Path, id: &str, level: &str, mode: &Mode) -> Result<Option<Value>> {
    let level = parse_level(level)?;
    let (store, chat) = (open(path)?, parse(id)?);
    let text = level_request(&store, &chat, level)?;
    if !confirm::confirmed("chat-level", &text, mode)? {
        return Ok(None);
    }
    crate::settings::save(&json!({"chat_level": level_word(level)}).to_string())?;
    match level {
        Level::Full => level_of_chat(&store, &chat, level)?,
        _ => tighten_all(path)?,
    }
    let _ = crate::notify_runs_changed();
    view(&store, &chat, None).map(Some)
}

/// `save-settings` with `chat_level = "ask"`, from Settings or the chat's chip: every chat at
/// full asks too, from its next message, so one switch makes every agent ask. Going to full that
/// way changes only new chats; a chat goes to full through `chat-level`, which Prompting Time
/// confirms. A chat deleted meanwhile is skipped.
pub fn tighten_all(path: &Path) -> Result<()> {
    use eevee_chat::store::Store;
    let store = open(path)?;
    for (chat, head) in Store::list(&store).map_err(refusal)? {
        if level_of(&head.settings) == Some("full") {
            match level_of_chat(&store, &chat, Level::Ask) {
                Err(Failure::Refused(_)) => {}
                done => done?,
            }
        }
    }
    Ok(())
}

/// Makes `level` the chat's own, from its next message.
pub fn level_of_chat(store: &ChatStore, chat: &ChatId, level: Level) -> Result<()> {
    actions::set_setting(store, chat, LEVEL, json!(level_word(level))).map_err(refusal)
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
    view(&store, &chat, None)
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
    mode: &Mode,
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
    if !confirm::confirmed("chat-approve", &text, mode)? {
        return Ok(None);
    }
    let fingerprint = actions::fingerprint(&text);
    actions::answer_apply(&store, &chat, request, reply, &fingerprint).map_err(refusal)?;
    let _ = crate::notify_runs_changed();
    view(&store, &chat, None).map(Some)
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
pub fn delete(path: &Path, id: &str, mode: &Mode) -> Result<()> {
    let (store, chat) = (open(path)?, parse(id)?);
    let text = confirm::request_text(&delete_request(path, &store, &chat)?);
    if !confirm::confirmed("chat-delete", &text, mode)? {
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
