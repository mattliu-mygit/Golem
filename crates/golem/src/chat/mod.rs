//! The Hill climbs page's chat with the orchestrator agent, run on eevee-chat, eevee's chat layer.
//! The page's actions (`actions`) are eevee-chat's actions on `ChatStore`; the daemon runs
//! eevee-chat's host over the same store (`eevee_chat::host::run`), whose sessions run what
//! `spec` makes of each chat's harness; and the agent calls Golem's own tools (`tools`), which
//! the agent's CLI starts as `golem mcp`. eevee-chat holds the chat's rules: the queue, steer,
//! stop, recovery after a crash, and approvals answered only with the user's confirmation.
//!
//! Chats live in the run database, beside experiments, in the tables they had before
//! eevee-chat, which `ChatStore` reads and writes as eevee-chat's store:
//!
//! | eevee-chat | the run database |
//! | --- | --- |
//! | a chat's id, 32 hex digits | `chats.chat_id`, `chat-` and 8 hex digits: the id is those 8 after 24 zeros |
//! | settings, the chat's harness setting (`spec::Harness`) | `chats.harness` |
//! | status | `chats.status`; stopping is `cancelling` |
//! | claim, the host run that holds the chat | `chats.claim` |
//! | session id | `chats.acp_session_id` |
//! | queue, queue held | `chat_queue`, `chat_queue_held` |
//! | context, the session's working folder, the approvals the turn waits on with their answers, a steer under way | the chat's `head` row: `chat_items` seq 0 |
//! | items | `chat_items` from seq 1, each in eevee-chat's format with its kind in `kind` |
//!
//! Items Golem wrote before eevee-chat (kinds `agent`, `tool`, `permission`, `question`, `plan`,
//! `error`, and `user` without an id) read as the format's items: `assistant`, `step`, an
//! `approval` that was answered or cancelled (none waits once its turn ended), `note`, and
//! `user`, each named `seq-<seq>`. An item eevee-chat writes is its JSON, which carries its kind,
//! so the two never mix up; earlier Golem shows the new kinds as nothing, and reads `user` items
//! and the `harness` setting as before. `chats.error` is no longer written.
//!
//! `chat_experiments` links the experiments the chat's agent created through its
//! `experiment_new` tool. The link is a table of its own, not a column on `experiments`, because
//! existing run databases already have that table.
//!
//! chat-delete deletes a chat no host holds at once: its rows in every chat table, then its
//! folder. A chat the host holds is marked deleting in its head row, which every action treats
//! as gone; the host sees it as stopping, or as waiting when no turn runs, so its thread stops
//! the turn, gives up the session, and gives up the chat, and that release deletes it. A host
//! that starts deletes the chats an earlier one left deleting. The experiments the chat's agent
//! created stay, without their link to it.
//!
//! These tables share the run database's schema version (`db::SCHEMA_VERSION`): change them only
//! together with a bump there.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use eevee::events::{ApprovalKind, ApprovalOption, StepStatus, ToolKind};
use eevee_chat::format::{Asked, Item, QueueItem, Status};
use eevee_chat::store::{Change, Head, Step, Store, Stored, Waiting};
use eevee_chat::{ChatId, Error, HostId};
use golem_eval::canonical_json::dumps;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::{SORTED, StoreResult, getrandom, now};

pub mod actions;
pub mod spec;
pub mod tools;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chats (
    chat_id TEXT PRIMARY KEY,
    created_at TEXT NOT NULL,
    harness TEXT NOT NULL,
    acp_session_id TEXT,
    status TEXT NOT NULL,
    error TEXT,
    claim TEXT
);
CREATE TABLE IF NOT EXISTS chat_items (
    chat_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    at TEXT NOT NULL,
    kind TEXT NOT NULL,
    json TEXT NOT NULL,
    PRIMARY KEY (chat_id, seq),
    FOREIGN KEY (chat_id) REFERENCES chats(chat_id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS chat_experiments (
    experiment_id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    FOREIGN KEY (chat_id) REFERENCES chats(chat_id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS chat_queue_held (
    chat_id TEXT PRIMARY KEY,
    FOREIGN KEY (chat_id) REFERENCES chats(chat_id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS chat_queue (
    chat_id TEXT NOT NULL,
    queue_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    at TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (chat_id, queue_id),
    FOREIGN KEY (chat_id) REFERENCES chats(chat_id) ON DELETE CASCADE
);
";

/// The statuses of a chat whose turn hasn't ended.
const UNFINISHED: &str = "('waiting', 'running', 'needs_you', 'cancelling')";
/// The zeros before a chat's 8 hex digits in its eevee-chat id.
const PAD: &str = "000000000000000000000000";
/// The kind of a chat's head row, at seq 0.
const HEAD: &str = "head";

/// The eevee-chat id of the chat `chat-<8 hex digits>`; none for any other text.
pub fn chat_id(row: &str) -> Option<ChatId> {
    let digits = row
        .strip_prefix("chat-")
        .filter(|digits| digits.len() == 8)?;
    format!("{PAD}{digits}").parse().ok()
}

/// The `chats.chat_id` of the eevee-chat id `chat`; none for an id no Golem chat has.
pub fn row_id(chat: &ChatId) -> Option<String> {
    let digits = chat.as_str().strip_prefix(PAD)?;
    Some(format!("chat-{digits}"))
}

/// A new chat's `chats.chat_id`.
fn new_id() -> String {
    let mut bytes = [0u8; 4];
    getrandom(&mut bytes);
    format!("chat-{}", hex::encode(bytes))
}

/// The state folder's entry that holds the chats' working folders, which the agent's file tools
/// may write (`spec`'s deny list). They were in `chats`, which eevee-chat's deny list always
/// refuses, since its file store keeps answers there; Golem keeps its chats and answers in the
/// run database, and only eevee's transcripts and Devin's data folder in `chats`.
pub const WORK: &str = "chat-work";

/// The chat's working folder, the agent's workdir: `<state>/chat-work/<id>/`.
pub fn folder(id: &str) -> PathBuf {
    crate::state::state_dir().join(WORK).join(id)
}

/// The chat's working folder before it moved to `chat-work`.
fn old_folder(id: &str) -> PathBuf {
    crate::state::state_dir().join("chats").join(id)
}

/// Creates the chat's working folder and returns it. A chat made before the move has its old
/// folder moved there first, so its agent finds the files it wrote when its session goes on in
/// the new folder; a chat that has both keeps the old one until it is deleted.
pub fn make_folder(id: &str) -> std::io::Result<PathBuf> {
    let workdir = folder(id);
    std::fs::create_dir_all(workdir.parent().expect("a chat's folder has a parent"))?;
    if !workdir.exists() {
        match std::fs::rename(old_folder(id), &workdir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            done => done?,
        }
    }
    std::fs::create_dir_all(&workdir)?;
    Ok(workdir)
}

/// Where eevee keeps the transcripts of the chat's sessions, outside the chat's folder.
pub fn transcripts(id: &str) -> PathBuf {
    crate::state::state_dir()
        .join("chats")
        .join(".transcripts")
        .join(id)
}

/// Deletes the chat's folder, any folder it had before the move to `chat-work`, and its
/// sessions' transcripts; one already gone is no error.
pub fn remove_folder(id: &str) -> std::io::Result<()> {
    for path in [folder(id), old_folder(id), transcripts(id)] {
        match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            done => done?,
        }
    }
    Ok(())
}

/// What chat-delete did with a chat.
#[derive(Debug, PartialEq)]
pub enum Deletion {
    /// No host held it, so its rows are gone; its folder is next.
    Now,
    /// Its host deletes it once its turn and session stop.
    ByDaemon,
}

/// The parts of eevee-chat's head the `chats` table has no column for, kept as the JSON of the
/// chat's head row, and whether chat-delete marked the chat.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Extra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workdir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    waiting: Vec<Waiting>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    steering: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deleting: bool,
}

/// A chat as the tables hold it: eevee-chat's head, whether it is being deleted, its `status`
/// column, and its queued messages' times.
struct Loaded {
    head: Head,
    deleting: bool,
    status: String,
    queued_at: HashMap<String, String>,
}

/// A chat as the page lists it.
pub struct Listed {
    pub id: String,
    pub created_at: String,
    pub harness: Value,
    pub status: Status,
}

fn failed(error: rusqlite::Error) -> Error {
    Error::failed(format!("the run database: {error}"))
}

fn not_found(chat: &ChatId) -> Error {
    let id = row_id(chat).unwrap_or_else(|| chat.to_string());
    Error::not_found(format!("There is no chat {id}."))
}

fn status_of(column: &str) -> Status {
    match column {
        "waiting" => Status::Waiting,
        "running" => Status::Running,
        "needs_you" => Status::NeedsYou,
        "cancelling" => Status::Stopping,
        _ => Status::Idle,
    }
}

fn column_of(status: Status) -> eevee_chat::Result<&'static str> {
    Ok(match status {
        Status::Idle => "idle",
        Status::Waiting => "waiting",
        Status::Running => "running",
        Status::NeedsYou => "needs_you",
        Status::Stopping => "cancelling",
        other => return Err(Error::failed(format!("Golem keeps no status {other:?}"))),
    })
}

/// The host run a `claim` names; a claim an earlier Golem wrote is any text, which names a host
/// run that has stopped.
fn host_of(claim: String) -> HostId {
    serde_json::from_value(Value::String(claim)).expect("a host id is a string")
}

fn claim_of(host: &HostId) -> String {
    match serde_json::to_value(host) {
        Ok(Value::String(claim)) => claim,
        _ => unreachable!("a host id is a string"),
    }
}

/// Milliseconds since the Unix epoch of an item's `at`; 0 when it isn't a time.
fn millis(at: &str) -> u64 {
    at.parse::<jiff::Timestamp>()
        .map_or(0, |time| time.as_millisecond().max(0) as u64)
}

/// The item an earlier Golem stored as `kind` with `fields`, in eevee-chat's format; none for a
/// kind it never wrote.
fn legacy(seq: i64, at: &str, kind: &str, fields: &Value) -> Option<Item> {
    let id = format!("seq-{seq}");
    let text = |key: &str| fields[key].as_str().unwrap_or_default().to_string();
    Some(match kind {
        "user" => Item::User {
            id,
            text: text("text"),
            at: millis(at),
        },
        "agent" => Item::Assistant {
            id,
            text: text("text"),
            streaming: false,
        },
        "tool" => Item::Step {
            id,
            tool: serde_json::from_value(fields["tool_kind"].clone()).unwrap_or(ToolKind::Other),
            title: text("title"),
            detail: None,
            status: match fields["status"].as_str() {
                Some("completed") => StepStatus::Completed,
                Some("pending") => StepStatus::Pending,
                Some("in_progress") => StepStatus::Running,
                _ => StepStatus::Failed,
            },
            started_at: millis(at),
        },
        "permission" | "question" | "plan" => {
            let options = (fields["options"].as_array().into_iter().flatten())
                .map(|option| ApprovalOption {
                    option_id: option["option_id"].as_str().unwrap_or_default().into(),
                    label: option["name"].as_str().unwrap_or_default().into(),
                    kind: serde_json::from_value(option["kind"].clone())
                        .unwrap_or(ApprovalKind::AllowOnce),
                })
                .collect();
            let fallback = match kind {
                "permission" => "Permission",
                "question" => "Question",
                _ => "Plan",
            };
            let title = Some(text("title")).filter(|title| !title.is_empty());
            let answer = fields["answer"].as_str().map(str::to_string);
            Item::Approval {
                id,
                title: title.unwrap_or_else(|| fallback.into()),
                detail: Some(text("text")).filter(|detail| !detail.is_empty()),
                options,
                status: match fields["status"].as_str() {
                    Some("answered") => Asked::Answered,
                    _ => Asked::Cancelled,
                },
                answer,
            }
        }
        "error" => Item::Note {
            id,
            text: text("text"),
        },
        _ => return None,
    })
}

pub struct ChatStore {
    connection: Mutex<Connection>,
    /// A connection of its own for `PRAGMA data_version`, which moves whenever another
    /// connection commits, `connection` included.
    watcher: Mutex<Connection>,
}

impl ChatStore {
    /// Opens the run database's chat tables, creating them when they are new;
    /// `db::prepare` first checks the database's schema version.
    pub fn open(path: &Path) -> StoreResult<ChatStore> {
        crate::db::prepare(path)?;
        let open = || -> StoreResult<Connection> {
            let connection = Connection::open(path)?;
            connection.busy_timeout(Duration::from_millis(5000))?;
            Ok(connection)
        };
        let connection = open()?;
        connection.execute_batch(SCHEMA)?;
        Ok(ChatStore {
            connection: Mutex::new(connection),
            watcher: Mutex::new(open()?),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The chat `id`'s head and what Golem keeps beside it; none when there is no such chat.
    fn load(connection: &Connection, id: &str) -> eevee_chat::Result<Option<Loaded>> {
        let row = connection
            .query_row(
                "SELECT harness, acp_session_id, status, claim FROM chats WHERE chat_id = ?",
                params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(failed)?;
        let Some((settings, session_id, status, claim)) = row else {
            return Ok(None);
        };
        let extra: Option<String> = connection
            .query_row(
                "SELECT json FROM chat_items WHERE chat_id = ? AND seq = 0",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        let extra: Extra = match extra {
            Some(text) => serde_json::from_str(&text)
                .map_err(|e| Error::failed(format!("chat {id}'s head row: {e}")))?,
            None => Extra::default(),
        };
        let mut statement = connection
            .prepare(
                "SELECT queue_id, text, at FROM chat_queue WHERE chat_id = ? ORDER BY position",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map(params![id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(failed)?;
        let (mut queue, mut queued_at) = (Vec::new(), HashMap::new());
        for row in rows {
            let (queue_id, text, at) = row.map_err(failed)?;
            queued_at.insert(queue_id.clone(), at);
            queue.push(QueueItem { id: queue_id, text });
        }
        let queue_held: bool = connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM chat_queue_held WHERE chat_id = ?)",
                params![id],
                |row| row.get(0),
            )
            .map_err(failed)?;
        Ok(Some(Loaded {
            head: Head {
                settings: serde_json::from_str(&settings).unwrap_or(Value::Null),
                context: extra.context,
                status: status_of(&status),
                claim: claim.map(host_of),
                session_id,
                workdir: extra.workdir,
                queue,
                queue_held,
                waiting: extra.waiting,
                steering: extra.steering,
            },
            // An earlier Golem marked a chat it was deleting by its status.
            deleting: extra.deleting || status == "deleting",
            status,
            queued_at,
        }))
    }

    /// Saves what `head` changed of `before`, and whether the chat is being deleted.
    fn save(
        connection: &Connection,
        id: &str,
        before: &Loaded,
        head: &Head,
        deleting: bool,
    ) -> eevee_chat::Result<()> {
        let was = &before.head;
        if (head.status, &head.claim, &head.session_id) != (was.status, &was.claim, &was.session_id)
        {
            connection
                .execute(
                    "UPDATE chats SET status = ?, claim = ?, acp_session_id = ? WHERE chat_id = ?",
                    params![
                        column_of(head.status)?,
                        head.claim.as_ref().map(claim_of),
                        head.session_id,
                        id
                    ],
                )
                .map_err(failed)?;
        }
        if head.queue != was.queue {
            connection
                .execute("DELETE FROM chat_queue WHERE chat_id = ?", params![id])
                .map_err(failed)?;
            for (position, message) in head.queue.iter().enumerate() {
                let at = before.queued_at.get(&message.id).cloned();
                connection
                    .execute(
                        "INSERT INTO chat_queue (chat_id, queue_id, position, at, text) \
                         VALUES (?, ?, ?, ?, ?)",
                        params![
                            id,
                            message.id,
                            position as i64,
                            at.unwrap_or_else(now),
                            message.text
                        ],
                    )
                    .map_err(failed)?;
            }
        }
        if head.queue_held != was.queue_held {
            let statement = match head.queue_held {
                true => "INSERT OR IGNORE INTO chat_queue_held (chat_id) VALUES (?)",
                false => "DELETE FROM chat_queue_held WHERE chat_id = ?",
            };
            connection.execute(statement, params![id]).map_err(failed)?;
        }
        let extra = Extra {
            context: head.context.clone(),
            workdir: head.workdir.clone(),
            waiting: head.waiting.clone(),
            steering: head.steering,
            deleting,
        };
        let had = Extra {
            context: was.context.clone(),
            workdir: was.workdir.clone(),
            waiting: was.waiting.clone(),
            steering: was.steering,
            deleting: before.deleting,
        };
        if extra != had {
            let text = serde_json::to_string(&extra).expect("the head row encodes");
            connection
                .execute(
                    "INSERT OR REPLACE INTO chat_items (chat_id, seq, at, kind, json) \
                     VALUES (?, 0, ?, ?, ?)",
                    params![id, now(), HEAD, text],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    /// Adds `item` to the chat, or replaces the one with its id where it stands.
    fn put(connection: &Connection, id: &str, item: &Item) -> eevee_chat::Result<()> {
        let value = serde_json::to_value(item).expect("an item encodes");
        let kind = value["kind"].as_str().unwrap_or_default().to_string();
        let text = value.to_string();
        let found: Option<i64> = connection
            .query_row(
                "SELECT seq FROM chat_items WHERE chat_id = ? AND seq > 0 \
                 AND json_extract(json, '$.id') = ?",
                params![id, item.id()],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        match found {
            Some(seq) => connection.execute(
                "UPDATE chat_items SET json = ? WHERE chat_id = ? AND seq = ?",
                params![text, id, seq],
            ),
            None => connection.execute(
                "INSERT INTO chat_items (chat_id, seq, at, kind, json) VALUES \
                 (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM chat_items WHERE chat_id = ?1), \
                 ?2, ?3, ?4)",
                params![id, now(), kind, text],
            ),
        }
        .map_err(failed)?;
        Ok(())
    }

    /// The chat's items in order, in eevee-chat's format.
    fn items(connection: &Connection, id: &str) -> eevee_chat::Result<Vec<Item>> {
        let mut statement = connection
            .prepare(
                "SELECT seq, at, kind, json FROM chat_items WHERE chat_id = ? AND seq > 0 \
                 ORDER BY seq",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map(params![id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(failed)?;
        let mut items = Vec::new();
        for row in rows {
            let (seq, at, kind, text) = row.map_err(failed)?;
            let fields: Value = serde_json::from_str(&text).unwrap_or_default();
            let item = if fields.get("kind").is_some() {
                Some(serde_json::from_value(fields).map_err(|e| {
                    Error::failed(format!("chat {id}'s item {seq} isn't an item: {e}"))
                })?)
            } else {
                legacy(seq, &at, &kind, &fields)
            };
            items.extend(item);
        }
        Ok(items)
    }

    /// Clears chat `id` from every chat table. The run database leaves SQLite's foreign keys off,
    /// so ON DELETE CASCADE never fires; each table is cleared here. Its experiments stay, and
    /// only their link to it goes.
    fn delete_rows(connection: &Connection, id: &str) -> eevee_chat::Result<()> {
        for table in [
            "chat_items",
            "chat_queue",
            "chat_queue_held",
            "chat_experiments",
            "chats",
        ] {
            connection
                .execute(
                    &format!("DELETE FROM {table} WHERE chat_id = ?"),
                    params![id],
                )
                .map_err(failed)?;
        }
        Ok(())
    }
}

impl Store for ChatStore {
    fn create(&self, settings: Value, context: Option<String>) -> eevee_chat::Result<ChatId> {
        let head = Head::new(settings, context)?;
        let id = new_id();
        let mut connection = self.lock();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed)?;
        transaction
            .execute(
                "INSERT INTO chats (chat_id, created_at, harness, status) VALUES (?, ?, ?, 'idle')",
                params![id, now(), dumps(&head.settings, &SORTED)],
            )
            .map_err(failed)?;
        let created = Loaded {
            head: Head {
                context: None,
                ..head.clone()
            },
            deleting: false,
            status: "idle".into(),
            queued_at: HashMap::new(),
        };
        Self::save(&transaction, &id, &created, &head, false)?;
        transaction.commit().map_err(failed)?;
        Ok(chat_id(&id).expect("a new chat's id is chat- and 8 hex digits"))
    }

    fn read(&self, chat: &ChatId) -> eevee_chat::Result<Stored> {
        let id = row_id(chat).ok_or_else(|| not_found(chat))?;
        let mut connection = self.lock();
        // One snapshot, so the head and the items agree.
        let transaction = connection.transaction().map_err(failed)?;
        let loaded = Self::load(&transaction, &id)?.filter(|loaded| !loaded.deleting);
        let head = loaded.ok_or_else(|| not_found(chat))?.head;
        let items = Self::items(&transaction, &id)?;
        Ok(Stored { head, items })
    }

    fn update(&self, chat: &ChatId, change: Change) -> eevee_chat::Result<()> {
        let id = row_id(chat).ok_or_else(|| not_found(chat))?;
        let mut connection = self.lock();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed)?;
        let loaded = Self::load(&transaction, &id)?.ok_or_else(|| not_found(chat))?;
        if loaded.deleting {
            // Only the host's release of a chat it holds, or a new host taking back the chats
            // a stopped one held, ends a deletion; to everything else the chat is gone.
            let finishes = match &change {
                Change::Recover => true,
                Change::Host {
                    host,
                    step: Step::Release,
                } => loaded.head.claim.as_ref() == Some(host),
                _ => false,
            };
            if !finishes {
                return Err(not_found(chat));
            }
            Self::delete_rows(&transaction, &id)?;
            transaction.commit().map_err(failed)?;
            if let Err(error) = remove_folder(&id) {
                eprintln!("golem: deleted chat {id}, but not its folder: {error}");
            }
            return Ok(());
        }
        let mut head = loaded.head.clone();
        let items = change.apply(&mut head)?;
        for item in &items {
            Self::put(&transaction, &id, item)?;
        }
        Self::save(&transaction, &id, &loaded, &head, false)?;
        transaction.commit().map_err(failed)
    }

    fn active(&self) -> eevee_chat::Result<Vec<(ChatId, Head)>> {
        let mut connection = self.lock();
        let transaction = connection.transaction().map_err(failed)?;
        let ids: Vec<String> = {
            let mut statement = transaction
                .prepare("SELECT chat_id FROM chats WHERE claim IS NOT NULL OR status != 'idle'")
                .map_err(failed)?;
            let rows = statement.query_map([], |row| row.get(0)).map_err(failed)?;
            rows.collect::<rusqlite::Result<_>>().map_err(failed)?
        };
        let mut active = Vec::new();
        for id in ids {
            let (Some(chat), Some(loaded)) = (chat_id(&id), Self::load(&transaction, &id)?) else {
                continue;
            };
            let mut head = loaded.head;
            if loaded.deleting {
                // The host's thread for it stops a turn it runs, or wakes when none runs, and
                // finds the chat gone; its release then deletes it.
                head.status = match loaded.status.as_str() {
                    "running" | "needs_you" | "cancelling" => Status::Stopping,
                    _ => Status::Waiting,
                };
            }
            active.push((chat, head));
        }
        active.sort_by(|(one, _), (two, _)| one.cmp(two));
        Ok(active)
    }

    fn claim(&self, chat: &ChatId, host: &HostId) -> eevee_chat::Result<bool> {
        let id = row_id(chat).ok_or_else(|| not_found(chat))?;
        let connection = self.lock();
        let changed = connection
            .execute(
                "UPDATE chats SET claim = ? WHERE chat_id = ? AND claim IS NULL",
                params![claim_of(host), id],
            )
            .map_err(failed)?;
        if changed == 0 && Self::load(&connection, &id)?.is_none() {
            return Err(not_found(chat));
        }
        Ok(changed == 1)
    }

    fn changes(&self) -> eevee_chat::Result<u64> {
        let watcher = self.watcher.lock().unwrap_or_else(|e| e.into_inner());
        let version: i64 = watcher
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(failed)?;
        Ok(version as u64)
    }
}

/// What Golem keeps of its chats beside eevee-chat's store: the page's list, the experiments a
/// chat's agent created, deletion, and whether a turn runs.
impl ChatStore {
    /// Every chat, newest first, without those being deleted.
    pub fn list(&self) -> eevee_chat::Result<Vec<Listed>> {
        let connection = self.lock();
        let mut statement = connection
            .prepare(
                "SELECT chat_id, created_at, harness, status FROM chats WHERE status != 'deleting' \
                 AND NOT EXISTS (SELECT 1 FROM chat_items WHERE chat_items.chat_id = chats.chat_id \
                 AND seq = 0 AND json_extract(json, '$.deleting')) \
                 ORDER BY created_at DESC, rowid DESC",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map([], |row| {
                Ok(Listed {
                    id: row.get(0)?,
                    created_at: row.get(1)?,
                    harness: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or(Value::Null),
                    status: status_of(&row.get::<_, String>(3)?),
                })
            })
            .map_err(failed)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failed)
    }

    /// The chat as the page lists it, unless there is none or it is being deleted.
    pub fn listed(&self, chat: &ChatId) -> eevee_chat::Result<Listed> {
        let id = row_id(chat).ok_or_else(|| not_found(chat))?;
        let connection = self.lock();
        let loaded = Self::load(&connection, &id)?.filter(|loaded| !loaded.deleting);
        let loaded = loaded.ok_or_else(|| not_found(chat))?;
        let created_at = connection
            .query_row(
                "SELECT created_at FROM chats WHERE chat_id = ?",
                params![id],
                |row| row.get(0),
            )
            .map_err(failed)?;
        Ok(Listed {
            id,
            created_at,
            harness: loaded.head.settings,
            status: loaded.head.status,
        })
    }

    /// The text of the chat's first user item.
    pub fn first_user_text(&self, id: &str) -> eevee_chat::Result<Option<String>> {
        self.lock()
            .query_row(
                "SELECT json_extract(json, '$.text') FROM chat_items \
                 WHERE chat_id = ? AND kind = 'user' ORDER BY seq LIMIT 1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)
    }

    /// Records that the chat's agent created `experiment_id`; false when there is no such chat.
    pub fn link_experiment(&self, chat: &ChatId, experiment_id: &str) -> eevee_chat::Result<bool> {
        let Some(id) = row_id(chat) else {
            return Ok(false);
        };
        let changed = self
            .lock()
            .execute(
                "INSERT OR IGNORE INTO chat_experiments (experiment_id, chat_id, created_at) \
                 SELECT ?, chat_id, ? FROM chats WHERE chat_id = ?",
                params![experiment_id, now(), id],
            )
            .map_err(failed)?;
        Ok(changed == 1)
    }

    /// The experiments the chat's agent created, newest first.
    pub fn experiments(&self, id: &str) -> eevee_chat::Result<Vec<String>> {
        let connection = self.lock();
        let mut statement = connection
            .prepare(
                "SELECT experiment_id FROM chat_experiments WHERE chat_id = ? \
                 ORDER BY created_at DESC, rowid DESC",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map(params![id], |row| row.get(0))
            .map_err(failed)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failed)
    }

    /// chat-delete: deletes the chat's rows now when no host holds it, so no agent runs in its
    /// folder; otherwise marks it deleting, and its host deletes it once it has stopped the turn
    /// and the session (see the module's docs).
    pub fn delete(&self, chat: &ChatId) -> eevee_chat::Result<Deletion> {
        let id = row_id(chat).ok_or_else(|| not_found(chat))?;
        let mut connection = self.lock();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed)?;
        let loaded = Self::load(&transaction, &id)?.filter(|loaded| !loaded.deleting);
        let loaded = loaded.ok_or_else(|| not_found(chat))?;
        let deletion = if loaded.head.claim.is_none() {
            Self::delete_rows(&transaction, &id)?;
            Deletion::Now
        } else {
            Self::save(&transaction, &id, &loaded, &loaded.head, true)?;
            Deletion::ByDaemon
        };
        transaction.commit().map_err(failed)?;
        Ok(deletion)
    }

    /// Whether a chat's turn waits for a host or is under way.
    pub fn busy(&self) -> eevee_chat::Result<bool> {
        self.lock()
            .query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM chats WHERE status IN {UNFINISHED})"),
                [],
                |row| row.get(0),
            )
            .map_err(failed)
    }
}

/// The item JSON an earlier Golem stored, for tests that write one.
#[cfg(test)]
fn legacy_row(store: &ChatStore, id: &str, kind: &str, fields: &Value) {
    store
        .lock()
        .execute(
            "INSERT INTO chat_items (chat_id, seq, at, kind, json) VALUES \
             (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM chat_items WHERE chat_id = ?1), \
             '2026-12-08T17:28:08.290250+00:00', ?2, ?3)",
            params![id, kind, dumps(fields, &SORTED)],
        )
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use eevee_chat::actions;
    use serde_json::json;

    fn store() -> (tempfile::TempDir, ChatStore) {
        let folder = tempfile::tempdir().unwrap();
        let store = ChatStore::open(&folder.path().join("runs.db")).unwrap();
        (folder, store)
    }

    #[test]
    fn the_chat_store_keeps_eevee_chats_contract() {
        let (_folder, store) = store();
        eevee_chat::store::contract::suite(&store);
    }

    #[test]
    fn a_golem_id_is_an_eevee_chat_id_of_its_8_digits_and_nothing_else_is() {
        let chat = chat_id("chat-d5fdfcbb").unwrap();
        assert_eq!(chat.as_str(), "000000000000000000000000d5fdfcbb");
        assert_eq!(row_id(&chat).as_deref(), Some("chat-d5fdfcbb"));
        for other in ["chat-1", "chat-D5FDFCBB", "d5fdfcbb", "chat-d5fdfcbb0"] {
            assert_eq!(chat_id(other), None, "{other}");
        }
        assert_eq!(row_id(&ChatId::new().unwrap()), None);
    }

    /// A chat an earlier Golem wrote reads in eevee-chat's format, and continues: a new message
    /// runs on the same session.
    #[test]
    fn a_chat_from_before_eevee_chat_reads_as_its_items_and_continues() {
        let (_folder, store) = store();
        let id = "chat-57f08baa";
        store
            .lock()
            .execute(
                "INSERT INTO chats (chat_id, created_at, harness, acp_session_id, status, error) \
                 VALUES (?, '2026-12-08T17:26:36.631134+00:00', '\"devin\"', 'wealthy-flier', \
                 'idle', 'Golem restarted during this turn, so it stopped.')",
                params![id],
            )
            .unwrap();
        legacy_row(&store, id, "user", &json!({"text": "Go."}));
        legacy_row(&store, id, "agent", &json!({"text": "On it."}));
        legacy_row(
            &store,
            id,
            "tool",
            &json!({"status": "in_progress", "title": "Ran ls", "tool_call_id": "exec:1",
                    "tool_kind": "execute"}),
        );
        legacy_row(
            &store,
            id,
            "permission",
            &json!({"request_id": "7", "title": "Run gh", "status": "answered",
                    "answer": "allow_once",
                    "options": [{"option_id": "allow_once", "name": "Allow", "kind": "allow_once"},
                                {"option_id": "reject", "name": "Reject", "kind": "reject_once"}]}),
        );
        legacy_row(
            &store,
            id,
            "question",
            &json!({"request_id": "q", "status": "waiting", "text": "Which?",
                    "options": [{"option_id": "a", "name": "A", "kind": ""}]}),
        );
        legacy_row(
            &store,
            id,
            "error",
            &json!({"text": "Golem restarted during this turn, so it stopped."}),
        );
        let chat = chat_id(id).unwrap();
        let read = actions::read(&store, &chat).unwrap();
        assert_eq!(read.status, Status::Idle);
        let at = millis("2026-12-08T17:28:08.290250+00:00");
        assert_eq!(at, 1_796_750_888_290);
        assert_eq!(
            read.items,
            [
                Item::User {
                    id: "seq-1".into(),
                    text: "Go.".into(),
                    at
                },
                Item::Assistant {
                    id: "seq-2".into(),
                    text: "On it.".into(),
                    streaming: false
                },
                // A call its turn didn't see finish keeps its last status, as eevee-chat reads
                // one.
                Item::Step {
                    id: "seq-3".into(),
                    tool: ToolKind::Execute,
                    title: "Ran ls".into(),
                    detail: None,
                    status: StepStatus::Running,
                    started_at: at
                },
                Item::Approval {
                    id: "seq-4".into(),
                    title: "Run gh".into(),
                    detail: None,
                    options: vec![
                        ApprovalOption {
                            option_id: "allow_once".into(),
                            label: "Allow".into(),
                            kind: ApprovalKind::AllowOnce
                        },
                        ApprovalOption {
                            option_id: "reject".into(),
                            label: "Reject".into(),
                            kind: ApprovalKind::RejectOnce
                        },
                    ],
                    status: Asked::Answered,
                    answer: Some("allow_once".into())
                },
                // A request no turn waits on any more was cancelled.
                Item::Approval {
                    id: "seq-5".into(),
                    title: "Question".into(),
                    detail: Some("Which?".into()),
                    options: vec![ApprovalOption {
                        option_id: "a".into(),
                        label: "A".into(),
                        kind: ApprovalKind::AllowOnce
                    }],
                    status: Asked::Cancelled,
                    answer: None
                },
                Item::Note {
                    id: "seq-6".into(),
                    text: "Golem restarted during this turn, so it stopped.".into()
                },
            ]
        );
        // The next message waits for a host, which resumes the chat's session.
        actions::send(&store, &chat, "And now?").unwrap();
        let stored = store.read(&chat).unwrap();
        assert_eq!(stored.head.status, Status::Waiting);
        assert_eq!(stored.head.session_id.as_deref(), Some("wealthy-flier"));
        assert_eq!(stored.head.settings, json!("devin"));
        assert_eq!(stored.items.len(), 7);
        // Earlier Golem reads the new user item as a user item, by its text.
        assert_eq!(store.first_user_text(id).unwrap().as_deref(), Some("Go."),);
        let (kind, text): (String, String) = store
            .lock()
            .query_row(
                "SELECT kind, json_extract(json, '$.text') FROM chat_items WHERE chat_id = ? \
                 ORDER BY seq DESC LIMIT 1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((kind.as_str(), text.as_str()), ("user", "And now?"));
    }

    #[test]
    fn a_delete_removes_an_unheld_chat_now_and_has_the_host_delete_a_held_one() {
        let (_folder, store) = store();
        let idle = store.create(json!("devin"), None).unwrap();
        store.link_experiment(&idle, "exp-a").unwrap();
        let held = store
            .create(json!("devin"), Some("Golem chat".into()))
            .unwrap();
        store.link_experiment(&held, "exp-b").unwrap();
        actions::send(&store, &held, "Hi").unwrap();
        let host = HostId::new().unwrap();
        assert!(store.claim(&held, &host).unwrap());
        let by = |step| Change::Host {
            host: host.clone(),
            step,
        };
        store.update(&held, by(Step::Start)).unwrap();

        assert_eq!(store.delete(&idle).unwrap(), Deletion::Now);
        assert_eq!(
            store.read(&idle).unwrap_err().kind,
            eevee_chat::Kind::NotFound
        );
        assert!(
            store
                .experiments(&row_id(&idle).unwrap())
                .unwrap()
                .is_empty()
        );

        // A held chat is gone to everyone but its host, which sees its turn stopping, and is
        // deleted once the host gives it up.
        assert_eq!(store.delete(&held).unwrap(), Deletion::ByDaemon);
        assert_eq!(
            store.read(&held).unwrap_err().kind,
            eevee_chat::Kind::NotFound
        );
        assert_eq!(
            store.delete(&held).unwrap_err().kind,
            eevee_chat::Kind::NotFound
        );
        assert!(store.list().unwrap().is_empty());
        let [(chat, head)] = store.active().unwrap().try_into().unwrap();
        assert_eq!((chat, head.status), (held.clone(), Status::Stopping));
        assert!(store.busy().unwrap());
        let end = Step::End {
            reason: eevee::events::EndReason::Interrupted,
            error: None,
        };
        assert_eq!(
            store.update(&held, by(end)).unwrap_err().kind,
            eevee_chat::Kind::NotFound
        );
        let other = Change::Host {
            host: HostId::new().unwrap(),
            step: Step::Release,
        };
        assert!(store.update(&held, other).is_err());
        store.update(&held, by(Step::Release)).unwrap();
        assert!(store.active().unwrap().is_empty());
        assert!(
            store
                .experiments(&row_id(&held).unwrap())
                .unwrap()
                .is_empty()
        );
        let rows: i64 = store
            .lock()
            .query_row("SELECT COUNT(*) FROM chat_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn a_new_host_deletes_a_chat_a_stopped_one_was_deleting() {
        let (_folder, store) = store();
        let chat = store.create(json!("devin"), None).unwrap();
        actions::send(&store, &chat, "Hi").unwrap();
        assert!(store.claim(&chat, &HostId::new().unwrap()).unwrap());
        store.delete(&chat).unwrap();
        let [(found, head)] = store.active().unwrap().try_into().unwrap();
        assert_eq!((&found, head.status), (&chat, Status::Waiting));
        store.update(&chat, Change::Recover).unwrap();
        assert!(store.active().unwrap().is_empty());
        assert!(!store.busy().unwrap());
    }

    #[test]
    fn experiments_link_only_to_a_chat_that_exists_newest_first() {
        let (_folder, store) = store();
        let chat = store.create(json!("devin"), None).unwrap();
        assert!(store.link_experiment(&chat, "exp-a").unwrap());
        assert!(store.link_experiment(&chat, "exp-b").unwrap());
        assert!(
            !store
                .link_experiment(&chat_id("chat-00000009").unwrap(), "exp-c")
                .unwrap()
        );
        assert!(
            !store
                .link_experiment(&ChatId::new().unwrap(), "exp-d")
                .unwrap()
        );
        let id = row_id(&chat).unwrap();
        assert_eq!(store.experiments(&id).unwrap(), ["exp-b", "exp-a"]);
    }
}
