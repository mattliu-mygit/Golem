//! The Hill climbs page's chat with the orchestrator agent, run on eevee-chat, eevee's chat layer.
//! The page's actions (`actions`) are eevee-chat's actions on `ChatStore`; the daemon runs
//! eevee-chat's host over the same store (`eevee_chat::host::run`), whose sessions run what
//! `spec` makes of each chat's harness; and the agent calls Golem's own tools (`tools`), which
//! the agent's CLI starts as `golem mcp`. eevee-chat holds the chat's rules: the queue, steer,
//! stop, recovery after a crash, and approvals answered only with the user's confirmation.
//!
//! Chats live in the run database, beside experiments, in tables `ChatStore` reads and writes as
//! eevee-chat's store:
//!
//! | eevee-chat | the run database |
//! | --- | --- |
//! | a chat's id, 32 hex digits | `chats.chat_id`, `chat-` and 8 hex digits: the id is those 8 after 24 zeros |
//! | settings: the chat's harness setting (`spec::Harness`), its choice, and its level | `chats.harness` |
//! | status | `chats.status`; stopping is `cancelling` |
//! | claim, the host run that holds the chat | `chats.claim` |
//! | session id | `chats.acp_session_id` |
//! | queue, queue held | `chat_queue`, `chat_queue_held` |
//! | context, the session's working folder, the approvals the turn waits on with their answers, a steer under way, how full the session's context is | the chat's `head` row: `chat_items` seq 0 |
//! | items | `chat_items` from seq 1, each in eevee-chat's format with its kind in `kind`, and `at` when it was last written |
//! | summary, what a list of chats shows | none of its own: made from `chats.created_at` and the items each time the head is read (`summary`), so it can't disagree with them |
//!
//! `chat_experiments` links the experiments the chat's agent created through its
//! `experiment_new` tool.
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

use eevee_chat::format::{ContextTokens, Item, QueueItem, Status};
use eevee_chat::store::{
    Change, Head, Step, Store, Stored, StoredWindow, Summary, Waiting, Window,
};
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
/// may write (`spec`'s deny list). eevee-chat's deny list always refuses `chats`, where Golem
/// keeps only eevee's transcripts and Devin's data folder.
pub const WORK: &str = "chat-work";

/// The chat's working folder, the agent's workdir: `<state>/chat-work/<id>/`.
pub fn folder(id: &str) -> PathBuf {
    crate::state::state_dir().join(WORK).join(id)
}

/// Creates the chat's working folder and returns it.
pub fn make_folder(id: &str) -> std::io::Result<PathBuf> {
    let workdir = folder(id);
    std::fs::create_dir_all(&workdir)?;
    Ok(workdir)
}

/// The folder of the model lists the chat's picker offers (`eevee_chat::choices`), read from
/// each CLI and kept where it can be read again: `<cache>/chat-choices/`.
pub fn lists() -> PathBuf {
    crate::state::cache_dir().join(CHOICES)
}

const CHOICES: &str = "chat-choices";

/// Where eevee keeps the transcripts of the chat's sessions, outside the chat's folder.
pub fn transcripts(id: &str) -> PathBuf {
    crate::state::state_dir()
        .join("chats")
        .join(".transcripts")
        .join(id)
}

/// Deletes the chat's folder and its sessions' transcripts; one already gone is no error.
pub fn remove_folder(id: &str) -> std::io::Result<()> {
    for path in [folder(id), transcripts(id)] {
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_tokens: Option<ContextTokens>,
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

/// The status a `chats.status` column holds, as `column_of` writes it.
fn status_of(column: &str) -> eevee_chat::Result<Status> {
    Ok(match column {
        "idle" => Status::Idle,
        "waiting" => Status::Waiting,
        "running" => Status::Running,
        "needs_you" => Status::NeedsYou,
        "cancelling" => Status::Stopping,
        other => {
            return Err(Error::failed(format!(
                "a chat's status is {other:?}, which Golem doesn't write"
            )));
        }
    })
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

/// The host run a `claim` names.
fn host_of(claim: String) -> HostId {
    serde_json::from_value(Value::String(claim)).expect("a host id is a string")
}

fn claim_of(host: &HostId) -> String {
    match serde_json::to_value(host) {
        Ok(Value::String(claim)) => claim,
        _ => unreachable!("a host id is a string"),
    }
}

pub struct ChatStore {
    connection: Mutex<Connection>,
    /// A connection of its own for `PRAGMA data_version`, which moves whenever another
    /// connection commits, `connection` included.
    watcher: Mutex<Connection>,
    /// `<db>.chat-host`, which the process hosting the chats locks (`Store::host_lock`).
    host_lock: PathBuf,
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
            // Not `<db>.daemon-lock`: the daemon holds that one, and it hosts the chats, so a
            // second lock on it from the same process would never be granted.
            host_lock: PathBuf::from(format!("{}.chat-host", path.display())),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The chat `id`'s head and what Golem keeps beside it; none when there is no such chat.
    fn load(connection: &Connection, id: &str) -> eevee_chat::Result<Option<Loaded>> {
        let row = connection
            .query_row(
                "SELECT harness, acp_session_id, status, claim, created_at FROM chats \
                 WHERE chat_id = ?",
                params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(failed)?;
        let Some((settings, session_id, status, claim, created_at)) = row else {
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
                status: status_of(&status)?,
                claim: claim.map(host_of),
                session_id,
                workdir: extra.workdir,
                queue,
                queue_held,
                waiting: extra.waiting,
                steering: extra.steering,
                summary: Self::summary(connection, id, &created_at)?,
                context_tokens: extra.context_tokens,
            },
            deleting: extra.deleting,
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
        if head.settings != was.settings {
            // A choice or a level the user changed (`Change::Choose`, `Change::Set`).
            connection
                .execute(
                    "UPDATE chats SET harness = ? WHERE chat_id = ?",
                    params![dumps(&head.settings, &SORTED), id],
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
            context_tokens: head.context_tokens,
            deleting,
        };
        let had = Extra {
            context: was.context.clone(),
            workdir: was.workdir.clone(),
            waiting: was.waiting.clone(),
            steering: was.steering,
            context_tokens: was.context_tokens,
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
                "UPDATE chat_items SET json = ?, at = ? WHERE chat_id = ? AND seq = ?",
                params![text, now(), id, seq],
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

    /// What a list of chats shows of chat `id`, made by `created_at`: its title from the first of
    /// the user's messages that has one, how many the user sent, and its last activity, when an
    /// item was last written, else when it was made. eevee-chat's head keeps the same as items
    /// are added (`Change::apply`); Golem makes it from the rows instead, so the head row needs
    /// no copy, and chats from before summaries have one too.
    fn summary(connection: &Connection, id: &str, created_at: &str) -> eevee_chat::Result<Summary> {
        let ms = |at: &str| {
            at.parse::<jiff::Timestamp>()
                .map(|at| at.as_millisecond().max(0) as u64)
                .map_err(|e| Error::failed(format!("chat {id}'s time {at}: {e}")))
        };
        let started_at = ms(created_at)?;
        let last: Option<String> = connection
            .query_row(
                "SELECT MAX(at) FROM chat_items WHERE chat_id = ? AND seq > 0",
                params![id],
                |row| row.get(0),
            )
            .map_err(failed)?;
        let mut statement = connection
            .prepare(
                "SELECT json_extract(json, '$.text') FROM chat_items \
                 WHERE chat_id = ? AND seq > 0 AND kind = 'user' ORDER BY seq",
            )
            .map_err(failed)?;
        let texts = statement
            .query_map(params![id], |row| row.get::<_, Option<String>>(0))
            .map_err(failed)?;
        let (mut title, mut messages) = (None, 0);
        for text in texts {
            let text = text.map_err(failed)?.unwrap_or_default();
            messages += 1;
            if title.is_none() {
                title = eevee_chat::store::title(&text);
            }
        }
        Ok(Summary {
            started_at,
            last_at: match last {
                Some(at) => ms(&at)?.max(started_at),
                None => started_at,
            },
            title,
            messages,
        })
    }

    /// The chat's items in order, in eevee-chat's format: those whose eevee-chat seq is in
    /// `seqs`. Item seq `n` is row seq `n + 1`, since row 0 is the head and `put` numbers each
    /// new row one past the last, and no row is deleted but with its whole chat.
    fn items(
        connection: &Connection,
        id: &str,
        seqs: std::ops::Range<u64>,
    ) -> eevee_chat::Result<Vec<Item>> {
        let row = |seq: u64| i64::try_from(seq.saturating_add(1)).unwrap_or(i64::MAX);
        let mut statement = connection
            .prepare(
                "SELECT seq, json FROM chat_items WHERE chat_id = ? AND seq >= ? AND seq < ? \
                 ORDER BY seq",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map(params![id, row(seqs.start), row(seqs.end)], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(failed)?;
        let mut items = Vec::new();
        for row in rows {
            let (seq, text) = row.map_err(failed)?;
            let item = serde_json::from_str(&text)
                .map_err(|e| Error::failed(format!("chat {id}'s item {seq} isn't an item: {e}")))?;
            items.push(item);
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
        let items = Self::items(&transaction, &id, 0..u64::MAX)?;
        Ok(Stored { head, items })
    }

    /// Reads only the window's rows, by their seqs, rather than the whole chat.
    fn read_window(&self, chat: &ChatId, window: &Window) -> eevee_chat::Result<StoredWindow> {
        let id = row_id(chat).ok_or_else(|| not_found(chat))?;
        let mut connection = self.lock();
        // One snapshot, so the head, the count, and the items agree.
        let transaction = connection.transaction().map_err(failed)?;
        let loaded = Self::load(&transaction, &id)?.filter(|loaded| !loaded.deleting);
        let head = loaded.ok_or_else(|| not_found(chat))?.head;
        // The last row's seq is the count of items (`items`).
        let total: i64 = transaction
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM chat_items WHERE chat_id = ?",
                params![id],
                |row| row.get(0),
            )
            .map_err(failed)?;
        let total = u64::try_from(total).unwrap_or(0);
        let seqs = window.range(total);
        let items = Self::items(&transaction, &id, seqs.clone())?;
        Ok(StoredWindow {
            head,
            items,
            first_seq: seqs.start,
            total,
        })
    }

    fn head(&self, chat: &ChatId) -> eevee_chat::Result<Head> {
        let id = row_id(chat).ok_or_else(|| not_found(chat))?;
        let mut connection = self.lock();
        // One snapshot, so the chat's row, its head row, and its queue agree.
        let transaction = connection.transaction().map_err(failed)?;
        let loaded = Self::load(&transaction, &id)?.filter(|loaded| !loaded.deleting);
        Ok(loaded.ok_or_else(|| not_found(chat))?.head)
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

    /// Every chat but those being deleted, each with its head, made from one snapshot. A chat
    /// whose rows can't be read is left out, as eevee-chat's contract asks.
    fn list(&self) -> eevee_chat::Result<Vec<(ChatId, Head)>> {
        let mut connection = self.lock();
        let transaction = connection.transaction().map_err(failed)?;
        let ids: Vec<String> = {
            let mut statement = transaction
                .prepare("SELECT chat_id FROM chats")
                .map_err(failed)?;
            let rows = statement.query_map([], |row| row.get(0)).map_err(failed)?;
            rows.collect::<rusqlite::Result<_>>().map_err(failed)?
        };
        Ok(ids
            .iter()
            .filter_map(|id| {
                let loaded = Self::load(&transaction, id).ok()??;
                (!loaded.deleting).then_some((chat_id(id)?, loaded.head))
            })
            .collect())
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

    fn host_lock(&self) -> PathBuf {
        self.host_lock.clone()
    }
}

/// What Golem keeps of its chats beside eevee-chat's store: the page's list, the experiments a
/// chat's agent created, deletion, and whether a turn runs.
impl ChatStore {
    /// Every chat, newest first, without those being deleted, for the `chats` action.
    pub fn newest_first(&self) -> eevee_chat::Result<Vec<Listed>> {
        let connection = self.lock();
        let mut statement = connection
            .prepare(
                "SELECT chat_id, created_at, harness, status FROM chats WHERE NOT EXISTS (SELECT 1 FROM chat_items WHERE chat_items.chat_id = chats.chat_id \
                 AND seq = 0 AND json_extract(json, '$.deleting')) \
                 ORDER BY created_at DESC, rowid DESC",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(failed)?;
        rows.map(|row| {
            let (id, created_at, harness, status) = row.map_err(failed)?;
            Ok(Listed {
                id,
                created_at,
                harness: serde_json::from_str(&harness).unwrap_or(Value::Null),
                status: status_of(&status)?,
            })
        })
        .collect()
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
    fn a_choice_and_a_set_setting_are_kept_in_the_chats_settings() {
        let (folder, store) = store();
        let chat = store.create(json!({"ai": "devin"}), None).unwrap();
        let choice = eevee_chat::choice::Choice {
            ai: eevee_chat::choices::Ai::Devin,
            model: Some("swe-2-high".into()),
            effort: None,
            context_budget: Some(300_000),
        };
        actions::choose(&store, &chat, choice, folder.path()).unwrap();
        actions::set_setting(&store, &chat, "level", json!("ask")).unwrap();
        let settings = json!({"ai": "devin", "model": "swe-2-high", "context_budget": 300_000,
                              "level": "ask"});
        assert_eq!(store.head(&chat).unwrap().settings, settings);
        // Another connection, as an action's, reads the same.
        let again = ChatStore::open(&folder.path().join("runs.db")).unwrap();
        assert_eq!(again.read(&chat).unwrap().head.settings, settings);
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

    #[test]
    fn a_delete_removes_an_unheld_chat_now_and_has_the_host_delete_a_held_one() {
        let (_folder, store) = store();
        let idle = store
            .create(json!({"ai": "devin", "level": "full"}), None)
            .unwrap();
        store.link_experiment(&idle, "exp-a").unwrap();
        let held = store
            .create(
                json!({"ai": "devin", "level": "full"}),
                Some("Golem chat".into()),
            )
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
        assert!(store.newest_first().unwrap().is_empty());
        assert!(Store::list(&store).unwrap().is_empty());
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

    /// A status Golem doesn't write, such as `deleting`, which an older Golem marked chats with
    /// and the cut-over finished, fails the read rather than reading as idle.
    #[test]
    fn a_status_golem_doesnt_write_fails_the_read() {
        let (_folder, store) = store();
        let chat = store
            .create(json!({"ai": "devin", "level": "full"}), None)
            .unwrap();
        store
            .lock()
            .execute("UPDATE chats SET status = 'deleting'", [])
            .unwrap();
        let error = store.read(&chat).unwrap_err();
        assert!(error.message.contains("\"deleting\""), "{}", error.message);
        assert!(store.newest_first().is_err());
    }

    #[test]
    fn a_new_host_deletes_a_chat_a_stopped_one_was_deleting() {
        let (_folder, store) = store();
        let chat = store
            .create(json!({"ai": "devin", "level": "full"}), None)
            .unwrap();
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
        let chat = store
            .create(json!({"ai": "devin", "level": "full"}), None)
            .unwrap();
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
