//! The Hill climbs page's chat with the orchestrator agent. Each chat is a live ACP session, run
//! through eevee's `Session`, with an agent in the harness the settings choose (`harness`), which
//! Golem's daemon hosts (`host`); the page drives it through plugin actions (`actions`).
//!
//! Chats live in the run database, beside experiments: `chats` holds each chat's
//! harness, ACP session, and status, `chat_items` what the chat shows, in order, and
//! `chat_experiments` the experiments the chat's agent created (`experiment-new` reads
//! `GOLEM_CHAT_ID`, which the host passes to the harness). The link is a table of its own,
//! not a column on `experiments`, because existing run databases already have that table and
//! `CREATE TABLE IF NOT EXISTS` would not add the column.
//!
//! A chat's status: idle → waiting (chat-send saved the user's text) → running (the daemon sent
//! it to the agent) ⇄ needs_you (the agent asks a permission, a question, or approval of a plan)
//! → idle when the turn ends.
//! chat-cancel moves a waiting chat back to idle, and a running one to cancelling until the agent
//! stops. As for experiments, the daemon claims a waiting chat through `claim` (NULL = no host).
//!
//! chat-delete deletes a chat no daemon hosts at once: its rows in every chat table, then its
//! folder. A hosted chat becomes deleting instead, which every action treats as gone; the host
//! cancels its turn as for cancelling, stops its harness, and then deletes it the same way, and
//! a daemon that starts deletes the chats an earlier one left deleting. The experiments the chat's
//! agent created stay, without their link to it.
//!
//! A message sent while a turn runs (running, needs_you, or cancelling) waits in `chat_queue`,
//! front first by `position`. When a turn ends without an error, the oldest queued message
//! becomes the next turn's user item and the chat waits again, one message per turn. chat-steer
//! moves a queued message to the front and cancels the running turn, so it runs next; on an idle
//! chat it sends that message at once. A turn that ends with an error leaves the queue as it is.
//!
//! An item's `kind` and fields: `user` or `agent` (`text`; an agent's consecutive text chunks
//! merge into one item), `tool` (`tool_call_id`, `title`, `tool_kind`, `status`), `permission`
//! (`request_id`, `title`, `options`, `status` waiting, answered, or cancelled, and `answer`, the
//! option chosen), `question` and `plan` (a Cursor question or plan: a permission's fields, and a
//! plan's Markdown, or a question's later questions, as `text`), or `error` (`text`). chat-read
//! shows each queued message after them as a `queued` item (`queue_id`, `text`, `status` queued).
//!
//! These tables share the run database's schema version (`db::SCHEMA_VERSION`): change
//! them only together with a bump there. A new table needs none, since `CREATE TABLE IF NOT
//! EXISTS` adds it to an existing database.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use golem_eval::canonical_json::dumps;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Map, Value, json};

use crate::db::{SORTED, StoreError, StoreResult, getrandom, now};

pub mod actions;
pub mod deny;
pub mod harness;
pub mod host;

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

/// The statuses of a chat whose turn the daemon has yet to end.
const UNFINISHED: &str = "('waiting', 'running', 'needs_you', 'cancelling')";
/// The kinds of item the user answers with one of its options.
const ASKED: &str = "('permission', 'question', 'plan')";

/// One `chats` row.
#[derive(Debug, Clone)]
pub struct Chat {
    pub chat_id: String,
    pub created_at: String,
    /// The `chat_harness` setting the chat was created with.
    pub harness: Value,
    pub acp_session_id: Option<String>,
    pub status: String,
    /// Why the last turn ended early, until the next message.
    pub error: Option<String>,
    pub claim: Option<String>,
}

fn row_to_chat(row: &rusqlite::Row) -> rusqlite::Result<Chat> {
    let harness: String = row.get("harness")?;
    Ok(Chat {
        chat_id: row.get("chat_id")?,
        created_at: row.get("created_at")?,
        harness: serde_json::from_str(&harness).unwrap_or(Value::Null),
        acp_session_id: row.get("acp_session_id")?,
        status: row.get("status")?,
        error: row.get("error")?,
        claim: row.get("claim")?,
    })
}

/// A new chat ID.
pub fn new_id() -> String {
    let mut bytes = [0u8; 4];
    getrandom(&mut bytes);
    format!("chat-{}", hex::encode(bytes))
}

/// Which message chat-steer sends next: a queued one, by its queue ID, or new text.
pub enum Steer<'a> {
    Queued(&'a str),
    Text(&'a str),
}

/// The chat's folder in the state folder, where its harness runs.
pub fn folder(id: &str) -> PathBuf {
    crate::state::state_dir().join("chats").join(id)
}

/// What chat-delete did with a chat.
#[derive(Debug, PartialEq)]
pub enum Deletion {
    /// No daemon hosted it, so its rows are gone; its folder is next.
    Now,
    /// Its host deletes it once its turn and harness stop.
    ByDaemon,
}

/// Where eevee keeps the transcripts of the chat's sessions: outside the chat's folder, which
/// is the agent's workspace.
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

/// Deletes chat `id` if it is marked deleting, its rows and then its folder, once nothing runs in
/// that folder; false when it isn't marked.
pub fn finish_delete(store: &ChatStore, id: &str) -> Result<bool, String> {
    if !store.remove_deleting(id).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    remove_folder(id).map_err(|e| format!("deleting {}: {e}", folder(id).display()))?;
    Ok(true)
}

fn object(value: &Value) -> StoreResult<String> {
    if !value.is_object() {
        return Err(StoreError::Invalid(
            "a chat item must be a JSON object".into(),
        ));
    }
    Ok(dumps(value, &SORTED))
}

pub struct ChatStore {
    connection: Mutex<Connection>,
}

impl ChatStore {
    /// Opens the run database's chat tables, creating them when they are new;
    /// `db::prepare` first checks the database's schema version.
    pub fn open(path: &Path) -> StoreResult<ChatStore> {
        crate::db::prepare(path)?;
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_millis(5000))?;
        connection.execute_batch(SCHEMA)?;
        Ok(ChatStore {
            connection: Mutex::new(connection),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn row(connection: &Connection, id: &str) -> StoreResult<Option<Chat>> {
        Ok(connection
            .query_row(
                "SELECT * FROM chats WHERE chat_id = ?",
                params![id],
                row_to_chat,
            )
            .optional()?)
    }

    pub fn get(&self, id: &str) -> StoreResult<Option<Chat>> {
        Self::row(&self.lock(), id)
    }

    /// A new idle chat with the harness `setting`.
    pub fn create(&self, id: &str, setting: &Value) -> StoreResult<Chat> {
        let connection = self.lock();
        connection.execute(
            "INSERT INTO chats (chat_id, created_at, harness, status) VALUES (?, ?, ?, 'idle')",
            params![id, now(), dumps(setting, &SORTED)],
        )?;
        Self::row(&connection, id)?
            .ok_or_else(|| StoreError::Database(format!("chat {id} was not saved")))
    }

    /// Every chat, newest first, without those being deleted.
    pub fn list(&self) -> StoreResult<Vec<Chat>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT * FROM chats WHERE status != 'deleting' ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = statement.query_map([], row_to_chat)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every item, oldest first, each its fields with its `seq`, `at`, and `kind`.
    pub fn items(&self, id: &str) -> StoreResult<Vec<Value>> {
        let connection = self.lock();
        let mut statement = connection
            .prepare("SELECT seq, at, kind, json FROM chat_items WHERE chat_id = ? ORDER BY seq")?;
        let rows = statement.query_map(params![id], |row| {
            let text: String = row.get(3)?;
            let mut item: Map<String, Value> = serde_json::from_str(&text).unwrap_or_default();
            item.insert("seq".into(), json!(row.get::<_, i64>(0)?));
            item.insert("at".into(), json!(row.get::<_, String>(1)?));
            item.insert("kind".into(), json!(row.get::<_, String>(2)?));
            Ok(Value::Object(item))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The chat's queued messages, front first, each as a `queued` item without a `seq`.
    pub fn queued(&self, id: &str) -> StoreResult<Vec<Value>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT queue_id, at, text FROM chat_queue WHERE chat_id = ? ORDER BY position",
        )?;
        let rows = statement.query_map(params![id], |row| {
            Ok(json!({
                "kind": "queued",
                "status": "queued",
                "queue_id": row.get::<_, String>(0)?,
                "at": row.get::<_, String>(1)?,
                "text": row.get::<_, String>(2)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The text of the chat's first or last user item.
    fn user_text(&self, id: &str, order: &str) -> StoreResult<Option<String>> {
        let found: Option<String> = self
            .lock()
            .query_row(
                &format!(
                    "SELECT json_extract(json, '$.text') FROM chat_items \
                     WHERE chat_id = ? AND kind = 'user' ORDER BY seq {order} LIMIT 1"
                ),
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found)
    }

    pub fn first_user_text(&self, id: &str) -> StoreResult<Option<String>> {
        self.user_text(id, "ASC")
    }

    pub fn last_user_text(&self, id: &str) -> StoreResult<Option<String>> {
        self.user_text(id, "DESC")
    }

    fn insert_item(
        connection: &Connection,
        id: &str,
        kind: &str,
        item: &Value,
    ) -> StoreResult<i64> {
        let encoded = object(item)?;
        let seq: i64 = connection.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM chat_items WHERE chat_id = ?",
            params![id],
            |row| row.get(0),
        )?;
        connection.execute(
            "INSERT INTO chat_items (chat_id, seq, at, kind, json) VALUES (?, ?, ?, ?, ?)",
            params![id, seq, now(), kind, encoded],
        )?;
        Ok(seq)
    }

    /// Appends an item with the next `seq`; its `seq`.
    pub fn add_item(&self, id: &str, kind: &str, item: &Value) -> StoreResult<i64> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = Self::insert_item(&transaction, id, kind, item)?;
        transaction.commit()?;
        Ok(seq)
    }

    /// Replaces an item's fields.
    pub fn set_item(&self, id: &str, seq: i64, item: &Value) -> StoreResult<()> {
        let encoded = object(item)?;
        self.lock().execute(
            "UPDATE chat_items SET json = ? WHERE chat_id = ? AND seq = ?",
            params![encoded, id, seq],
        )?;
        Ok(())
    }

    /// An item's fields.
    pub fn item(&self, id: &str, seq: i64) -> StoreResult<Option<Value>> {
        let found: Option<String> = self
            .lock()
            .query_row(
                "SELECT json FROM chat_items WHERE chat_id = ? AND seq = ?",
                params![id, seq],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// Saves the user's message: to an idle chat, as its next turn, which the daemon runs; while a
    /// turn runs, to the back of the queue. A waiting chat refuses it.
    pub fn send(&self, id: &str, text: &str) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(found) = Self::row(&transaction, id)? else {
            return Err(StoreError::Invalid(format!("There is no chat {id}.")));
        };
        match found.status.as_str() {
            "idle" => {
                transaction.execute(
                    "UPDATE chats SET status = 'waiting', error = NULL WHERE chat_id = ?",
                    params![id],
                )?;
                Self::insert_item(&transaction, id, "user", &json!({"text": text}))?;
            }
            // Waiting too: a second quick send lands before the daemon takes the first.
            "waiting" | "running" | "needs_you" | "cancelling" => {
                Self::enqueue(&transaction, id, text, false)?;
            }
            status => {
                return Err(StoreError::Conflict(format!(
                    "Chat {id} is {status}; send once the agent's turn ends, or cancel it"
                )));
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Queues `text` at the front of the chat's queue or its back; its queue ID.
    fn enqueue(connection: &Connection, id: &str, text: &str, front: bool) -> StoreResult<String> {
        let position: i64 = connection.query_row(
            if front {
                "SELECT COALESCE(MIN(position), 0) - 1 FROM chat_queue WHERE chat_id = ?"
            } else {
                "SELECT COALESCE(MAX(position), 0) + 1 FROM chat_queue WHERE chat_id = ?"
            },
            params![id],
            |row| row.get(0),
        )?;
        let mut bytes = [0u8; 4];
        getrandom(&mut bytes);
        let queue_id = format!("q-{}", hex::encode(bytes));
        connection.execute(
            "INSERT INTO chat_queue (chat_id, queue_id, position, at, text) \
             VALUES (?, ?, ?, ?, ?)",
            params![id, queue_id, position, now(), text],
        )?;
        Ok(queue_id)
    }

    /// Turns the front queued message into the chat's newest user item; false when none waits.
    fn dequeue(connection: &Connection, id: &str) -> StoreResult<bool> {
        let front: Option<(String, String)> = connection
            .query_row(
                "SELECT queue_id, text FROM chat_queue WHERE chat_id = ? \
                 ORDER BY position LIMIT 1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((queue_id, text)) = front else {
            return Ok(false);
        };
        connection.execute(
            "DELETE FROM chat_queue WHERE chat_id = ? AND queue_id = ?",
            params![id, queue_id],
        )?;
        Self::insert_item(connection, id, "user", &json!({"text": text}))?;
        Ok(true)
    }

    /// Why a write to queued message `queue_id` changed nothing.
    fn not_queued(connection: &Connection, id: &str, queue_id: &str) -> StoreError {
        match Self::row(connection, id) {
            Err(error) => error,
            Ok(None) => StoreError::Invalid(format!("There is no chat {id}.")),
            Ok(Some(_)) => StoreError::Conflict(format!(
                "Chat {id} has no queued message {queue_id}; it was sent or removed."
            )),
        }
    }

    /// Replaces the text of a message that still waits in the queue.
    pub fn queue_edit(&self, id: &str, queue_id: &str, text: &str) -> StoreResult<()> {
        let connection = self.lock();
        let changed = connection.execute(
            "UPDATE chat_queue SET text = ? WHERE chat_id = ? AND queue_id = ?",
            params![text, id, queue_id],
        )?;
        if changed != 1 {
            return Err(Self::not_queued(&connection, id, queue_id));
        }
        Ok(())
    }

    /// Drops a message that still waits in the queue.
    pub fn queue_remove(&self, id: &str, queue_id: &str) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "DELETE FROM chat_queue WHERE chat_id = ? AND queue_id = ?",
            params![id, queue_id],
        )?;
        if changed != 1 {
            return Err(Self::not_queued(&transaction, id, queue_id));
        }
        Self::release_empty_hold(&transaction, id)?;
        transaction.commit()?;
        Ok(())
    }

    /// Drops Stop's hold once the queue it holds is empty, so it never holds messages queued
    /// during a later turn the user didn't stop.
    fn release_empty_hold(connection: &Connection, id: &str) -> StoreResult<()> {
        connection.execute(
            "DELETE FROM chat_queue_held WHERE chat_id = ?1 \
             AND NOT EXISTS (SELECT 1 FROM chat_queue WHERE chat_id = ?1)",
            params![id],
        )?;
        Ok(())
    }

    /// Puts `message` at the front of the queue and has it run next: an idle chat sends it now,
    /// and a running turn becomes cancelling, so the daemon cancels it and sends this message
    /// once the agent stops. A waiting chat sends it after the message the daemon is about to
    /// send, and a cancelling one once the agent stops.
    pub fn steer(&self, id: &str, message: Steer<'_>) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(found) = Self::row(&transaction, id)? else {
            return Err(StoreError::Invalid(format!("There is no chat {id}.")));
        };
        match message {
            Steer::Queued(queue_id) => {
                let changed = transaction.execute(
                    "UPDATE chat_queue SET position = \
                     (SELECT MIN(position) FROM chat_queue WHERE chat_id = ?1) - 1 \
                     WHERE chat_id = ?1 AND queue_id = ?2",
                    params![id, queue_id],
                )?;
                if changed != 1 {
                    return Err(Self::not_queued(&transaction, id, queue_id));
                }
            }
            Steer::Text(text) => {
                Self::enqueue(&transaction, id, text, true)?;
            }
        }
        transaction.execute("DELETE FROM chat_queue_held WHERE chat_id = ?", params![id])?;
        match found.status.as_str() {
            "idle" => {
                Self::dequeue(&transaction, id)?;
                transaction.execute(
                    "UPDATE chats SET status = 'waiting', error = NULL WHERE chat_id = ?",
                    params![id],
                )?;
            }
            "running" | "needs_you" => {
                transaction.execute(
                    "UPDATE chats SET status = 'cancelling' WHERE chat_id = ?",
                    params![id],
                )?;
            }
            _ => {}
        }
        transaction.commit()?;
        Ok(())
    }

    /// Whether Stop holds the chat's queue.
    pub fn queue_held(&self, id: &str) -> StoreResult<bool> {
        Ok(self.lock().query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_queue_held WHERE chat_id = ?)",
            params![id],
            |row| row.get(0),
        )?)
    }

    /// Lets a held queue go again: an idle chat sends its oldest queued message now.
    pub fn resume_queue(&self, id: &str) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(found) = Self::row(&transaction, id)? else {
            return Err(StoreError::Invalid(format!("There is no chat {id}.")));
        };
        transaction.execute("DELETE FROM chat_queue_held WHERE chat_id = ?", params![id])?;
        let queued: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_queue WHERE chat_id = ?)",
            params![id],
            |row| row.get(0),
        )?;
        if found.status == "idle" && queued {
            Self::dequeue(&transaction, id)?;
            transaction.execute(
                "UPDATE chats SET status = 'waiting', error = NULL WHERE chat_id = ?",
                params![id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Moves the chat from status `from` to `to`; false when it wasn't `from`.
    pub fn move_status(&self, id: &str, from: &str, to: &str) -> StoreResult<bool> {
        let changed = self.lock().execute(
            "UPDATE chats SET status = ? WHERE chat_id = ? AND status = ?",
            params![to, id, from],
        )?;
        Ok(changed == 1)
    }

    /// Marks the requests still waiting for an answer cancelled.
    fn close_permissions(connection: &Connection, id: &str) -> StoreResult<()> {
        connection.execute(
            &format!(
                "UPDATE chat_items SET json = json_set(json, '$.status', 'cancelled') \
                 WHERE chat_id = ? AND kind IN {ASKED} \
                 AND json_extract(json, '$.status') = 'waiting'"
            ),
            params![id],
        )?;
        Ok(())
    }

    /// Cancels the permission requests still waiting for an answer.
    pub fn cancel_permissions(&self, id: &str) -> StoreResult<()> {
        Self::close_permissions(&self.lock(), id)
    }

    /// Ends the chat's turn, its waiting permission requests cancelled. Without `error`, the
    /// front queued message becomes the next turn and the chat waits for the daemon, or the chat
    /// is idle when none is queued; with `error`, the chat is idle with an error item and that
    /// error, and its queue stays.
    pub fn end_turn(&self, id: &str, error: Option<&str>) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(text) = error {
            Self::insert_item(&transaction, id, "error", &json!({"text": text}))?;
        }
        Self::close_permissions(&transaction, id)?;
        let queued: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_queue WHERE chat_id = ?)",
            params![id],
            |row| row.get(0),
        )?;
        // Stop holds the queue, as Cursor and Codex do, until Resume or Send now.
        let held: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_queue_held WHERE chat_id = ?)",
            params![id],
            |row| row.get(0),
        )?;
        let next = error.is_none() && queued && !held;
        Self::release_empty_hold(&transaction, id)?;
        let status = if next { "waiting" } else { "idle" };
        let changed = transaction.execute(
            &format!(
                "UPDATE chats SET status = ?, error = ? \
                 WHERE chat_id = ? AND status IN {UNFINISHED}"
            ),
            params![status, error, id],
        )?;
        if next && changed == 1 {
            Self::dequeue(&transaction, id)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Cancels the chat's turn: a message the daemon hasn't sent stays unsent, and a running
    /// turn becomes cancelling until the agent stops, and its queue is held until Resume or Send
    /// now. An idle chat stays as it is.
    pub fn cancel(&self, id: &str) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(found) = Self::row(&transaction, id)? else {
            return Err(StoreError::Invalid(format!("There is no chat {id}.")));
        };
        match found.status.as_str() {
            "waiting" => {
                transaction.execute(
                    "UPDATE chats SET status = 'idle' WHERE chat_id = ?",
                    params![id],
                )?;
                let note = json!({"text": "Cancelled before the agent read this message."});
                Self::insert_item(&transaction, id, "error", &note)?;
                // Messages queued behind the cancelled one wait for Resume or Send now.
                transaction.execute(
                    "INSERT OR IGNORE INTO chat_queue_held (chat_id) VALUES (?)",
                    params![id],
                )?;
                Self::release_empty_hold(&transaction, id)?;
            }
            "running" | "needs_you" => {
                transaction.execute(
                    "UPDATE chats SET status = 'cancelling' WHERE chat_id = ?",
                    params![id],
                )?;
                transaction.execute(
                    "INSERT OR IGNORE INTO chat_queue_held (chat_id) VALUES (?)",
                    params![id],
                )?;
            }
            _ => {}
        }
        transaction.commit()?;
        Ok(())
    }

    /// Saves the user's answer, one of its options, to the request `request_id` (a permission
    /// request, question, or plan) that waits for one; the daemon passes it to the agent.
    pub fn approve(&self, id: &str, request_id: &str, option_id: &str) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: Option<(i64, String)> = transaction
            .query_row(
                &format!(
                    "SELECT seq, json FROM chat_items WHERE chat_id = ? AND kind IN {ASKED} \
                     AND json_extract(json, '$.request_id') = ? \
                     AND json_extract(json, '$.status') = 'waiting' ORDER BY seq DESC LIMIT 1"
                ),
                params![id, request_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((seq, text)) = found else {
            return Err(StoreError::Conflict(format!(
                "Chat {id} has no request {request_id} waiting for an answer."
            )));
        };
        let mut item: Value = serde_json::from_str(&text).unwrap_or_default();
        let offered: Vec<&str> = item["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|option| option["option_id"].as_str())
            .collect();
        if !offered.contains(&option_id) {
            return Err(StoreError::Invalid(format!(
                "Request {request_id} has no option {option_id}; its options are {}.",
                offered.join(", ")
            )));
        }
        item["status"] = json!("answered");
        item["answer"] = json!(option_id);
        transaction.execute(
            "UPDATE chat_items SET json = ? WHERE chat_id = ? AND seq = ?",
            params![object(&item)?, id, seq],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Keeps the ACP session the chat's agent created, which a later harness loads.
    pub fn set_session(&self, id: &str, session_id: &str) -> StoreResult<()> {
        self.lock().execute(
            "UPDATE chats SET acp_session_id = ? WHERE chat_id = ?",
            params![session_id, id],
        )?;
        Ok(())
    }

    /// Records that the chat's agent created `experiment_id`; false when there is no such chat.
    pub fn link_experiment(&self, chat_id: &str, experiment_id: &str) -> StoreResult<bool> {
        let changed = self.lock().execute(
            "INSERT OR IGNORE INTO chat_experiments (experiment_id, chat_id, created_at) \
             SELECT ?, chat_id, ? FROM chats WHERE chat_id = ?",
            params![experiment_id, now(), chat_id],
        )?;
        Ok(changed == 1)
    }

    /// Clears chat `id` from every chat table. The run database leaves SQLite's foreign keys off,
    /// so ON DELETE CASCADE never fires; each table is cleared here. Its experiments stay, and
    /// only their link to it goes.
    fn delete_rows(connection: &Connection, id: &str) -> StoreResult<()> {
        for table in [
            "chat_items",
            "chat_queue",
            "chat_queue_held",
            "chat_experiments",
            "chats",
        ] {
            connection.execute(
                &format!("DELETE FROM {table} WHERE chat_id = ?"),
                params![id],
            )?;
        }
        Ok(())
    }

    /// chat-delete: deletes the chat's rows now when no daemon hosts it, so no harness runs in its
    /// folder; otherwise marks it deleting, and its host stops the turn and the harness, then
    /// deletes it (`remove_deleting`).
    pub fn delete(&self, id: &str) -> StoreResult<Deletion> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found = Self::row(&transaction, id)?.filter(|found| found.status != "deleting");
        let Some(found) = found else {
            return Err(StoreError::Invalid(format!("There is no chat {id}.")));
        };
        let deletion = if found.claim.is_none() {
            Self::delete_rows(&transaction, id)?;
            Deletion::Now
        } else {
            transaction.execute(
                "UPDATE chats SET status = 'deleting' WHERE chat_id = ?",
                params![id],
            )?;
            Deletion::ByDaemon
        };
        transaction.commit()?;
        Ok(deletion)
    }

    /// Deletes the rows of chat `id` if it is marked deleting; false when it isn't.
    pub fn remove_deleting(&self, id: &str) -> StoreResult<bool> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleting = Self::row(&transaction, id)?.is_some_and(|found| found.status == "deleting");
        if deleting {
            Self::delete_rows(&transaction, id)?;
        }
        transaction.commit()?;
        Ok(deleting)
    }

    /// The chats marked deleting, which an earlier daemon left when it stopped.
    pub fn list_deleting(&self) -> StoreResult<Vec<String>> {
        let connection = self.lock();
        let mut statement =
            connection.prepare("SELECT chat_id FROM chats WHERE status = 'deleting'")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The experiments the chat's agent created, newest first.
    pub fn experiments(&self, id: &str) -> StoreResult<Vec<String>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT experiment_id FROM chat_experiments WHERE chat_id = ? \
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = statement.query_map(params![id], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The daemon's claims on chats.
impl ChatStore {
    /// The chats whose message waits for a host, oldest first.
    pub fn list_waiting(&self) -> StoreResult<Vec<String>> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT chat_id FROM chats WHERE status = 'waiting' AND claim IS NULL \
             ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Claims a waiting chat for daemon instance `claim`; false when another claim or a status
    /// change came first.
    pub fn claim(&self, id: &str, claim: &str) -> StoreResult<bool> {
        let changed = self.lock().execute(
            "UPDATE chats SET claim = ? WHERE chat_id = ? AND status = 'waiting' AND claim IS NULL",
            params![claim, id],
        )?;
        Ok(changed == 1)
    }

    /// Drops `claim`'s hold on the chat.
    pub fn release(&self, id: &str, claim: &str) -> StoreResult<()> {
        self.lock().execute(
            "UPDATE chats SET claim = NULL WHERE chat_id = ? AND claim = ?",
            params![id, claim],
        )?;
        Ok(())
    }

    /// Whether a chat `claim` holds has a turn under way or about to start.
    pub fn busy(&self, claim: &str) -> StoreResult<bool> {
        Ok(self.lock().query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM chats WHERE claim = ? AND status IN {UNFINISHED})"
            ),
            params![claim],
            |row| row.get(0),
        )?)
    }

    /// Releases the chats an earlier daemon claimed. A turn it was running ended with it, since
    /// its harness stopped too, so it ends with an error; a message it hadn't sent waits for this
    /// daemon, whose harness loads the session again. The chats released, by ID.
    pub fn recover(&self) -> StoreResult<Vec<String>> {
        let claimed: Vec<(String, String)> = {
            let connection = self.lock();
            let mut statement = connection.prepare(
                "SELECT chat_id, status FROM chats WHERE claim IS NOT NULL ORDER BY rowid",
            )?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (id, status) in &claimed {
            if matches!(status.as_str(), "running" | "needs_you" | "cancelling") {
                self.end_turn(id, Some("Golem restarted during this turn, so it stopped."))?;
            }
            self.lock().execute(
                "UPDATE chats SET claim = NULL WHERE chat_id = ?",
                params![id],
            )?;
        }
        Ok(claimed.into_iter().map(|(id, _)| id).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, ChatStore) {
        let folder = tempfile::tempdir().unwrap();
        let store = ChatStore::open(&folder.path().join("runs.db")).unwrap();
        (folder, store)
    }

    fn statuses(store: &ChatStore, id: &str) -> (String, Option<String>) {
        let found = store.get(id).unwrap().unwrap();
        (found.status, found.error)
    }

    fn permission(store: &ChatStore, id: &str, request_id: &str) -> i64 {
        let item = json!({"request_id": request_id, "title": "Run gh", "status": "waiting",
                          "options": [{"option_id": "allow", "name": "Allow", "kind": "allow_once"}]});
        store.add_item(id, "permission", &item).unwrap()
    }

    /// Each queued message's field `field`, front first.
    fn queued(store: &ChatStore, id: &str, field: &str) -> Vec<String> {
        store
            .queued(id)
            .unwrap()
            .iter()
            .map(|item| item[field].as_str().unwrap().to_string())
            .collect()
    }

    /// A chat whose turn with "first" runs, with "a" and "b" queued behind it; their queue IDs.
    fn running_with_two_queued(store: &ChatStore) -> Vec<String> {
        store.create("chat-1", &json!("devin")).unwrap();
        store.send("chat-1", "first").unwrap();
        assert!(store.move_status("chat-1", "waiting", "running").unwrap());
        store.send("chat-1", "a").unwrap();
        store.send("chat-1", "b").unwrap();
        assert_eq!(statuses(store, "chat-1").0, "running");
        assert_eq!(queued(store, "chat-1", "text"), ["a", "b"]);
        queued(store, "chat-1", "queue_id")
    }

    fn last_user(store: &ChatStore) -> String {
        store.last_user_text("chat-1").unwrap().unwrap()
    }

    #[test]
    fn messages_sent_during_a_turn_queue_and_run_one_per_turn_in_order() {
        let (_folder, store) = store();
        running_with_two_queued(&store);
        let front = store.queued("chat-1").unwrap().remove(0);
        assert_eq!(
            (&front["kind"], &front["status"]),
            (&json!("queued"), &json!("queued"))
        );
        assert_eq!(store.items("chat-1").unwrap().len(), 1);
        store.end_turn("chat-1", None).unwrap();
        assert_eq!(statuses(&store, "chat-1"), ("waiting".into(), None));
        assert_eq!(last_user(&store), "a");
        assert_eq!(queued(&store, "chat-1", "text"), ["b"]);
        assert!(store.move_status("chat-1", "waiting", "running").unwrap());
        // A turn that fails leaves the queue as it is.
        store.end_turn("chat-1", Some("boom")).unwrap();
        assert_eq!(
            statuses(&store, "chat-1"),
            ("idle".into(), Some("boom".into()))
        );
        assert_eq!(queued(&store, "chat-1", "text"), ["b"]);
    }

    #[test]
    fn stop_holds_only_the_queue_it_stopped() {
        let (_folder, store) = store();
        store.create("chat-1", &json!("devin")).unwrap();
        store.send("chat-1", "first").unwrap();
        assert!(store.move_status("chat-1", "waiting", "running").unwrap());
        // Stop with nothing queued: there is nothing to hold once the turn ends.
        store.cancel("chat-1").unwrap();
        store.end_turn("chat-1", None).unwrap();
        assert!(!store.queue_held("chat-1").unwrap());
        // A later turn the user didn't stop sends the message queued during it.
        store.send("chat-1", "second").unwrap();
        assert!(store.move_status("chat-1", "waiting", "running").unwrap());
        store.send("chat-1", "third").unwrap();
        store.cancel("chat-1").unwrap();
        store.end_turn("chat-1", None).unwrap();
        assert!(store.queue_held("chat-1").unwrap());
        // Removing the last held message drops the hold too.
        let ids = queued(&store, "chat-1", "queue_id");
        store.queue_remove("chat-1", &ids[0]).unwrap();
        assert!(!store.queue_held("chat-1").unwrap());
        store.send("chat-1", "fourth").unwrap();
        assert!(store.move_status("chat-1", "waiting", "running").unwrap());
        store.send("chat-1", "fifth").unwrap();
        store.end_turn("chat-1", None).unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "waiting");
        assert_eq!(last_user(&store), "fifth");
        // Stop before the agent read a message holds the messages queued behind it.
        store.send("chat-1", "sixth").unwrap();
        store.cancel("chat-1").unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "idle");
        assert!(store.queue_held("chat-1").unwrap());
        assert_eq!(queued(&store, "chat-1", "text"), ["sixth"]);
        store.resume_queue("chat-1").unwrap();
        assert_eq!(last_user(&store), "sixth");
    }

    #[test]
    fn a_queued_message_can_be_edited_or_removed_until_it_is_sent() {
        let (_folder, store) = store();
        let ids = running_with_two_queued(&store);
        store.queue_edit("chat-1", &ids[1], "b, edited").unwrap();
        store.queue_remove("chat-1", &ids[0]).unwrap();
        assert_eq!(queued(&store, "chat-1", "text"), ["b, edited"]);
        store.end_turn("chat-1", None).unwrap();
        assert_eq!(last_user(&store), "b, edited");
        for late in [
            store.queue_edit("chat-1", &ids[1], "late"),
            store.queue_remove("chat-1", &ids[0]),
        ] {
            assert!(
                matches!(&late, Err(StoreError::Conflict(text))
                         if text.ends_with("it was sent or removed.")),
                "{late:?}"
            );
        }
        assert!(matches!(
            store.queue_remove("chat-9", &ids[0]),
            Err(StoreError::Invalid(_))
        ));
    }

    #[test]
    fn a_steer_moves_its_message_to_the_front_and_cancels_the_running_turn() {
        let (_folder, store) = store();
        let ids = running_with_two_queued(&store);
        let asked = permission(&store, "chat-1", "1");
        assert!(store.move_status("chat-1", "running", "needs_you").unwrap());
        store.steer("chat-1", Steer::Queued(&ids[1])).unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "cancelling");
        assert_eq!(queued(&store, "chat-1", "text"), ["b", "a"]);
        store.steer("chat-1", Steer::Text("now")).unwrap();
        assert_eq!(queued(&store, "chat-1", "text"), ["now", "b", "a"]);
        assert!(matches!(
            store.steer("chat-1", Steer::Queued("q-none")),
            Err(StoreError::Conflict(_))
        ));
        // The agent stops: the steered message runs next, and the permission request is cancelled.
        store.end_turn("chat-1", None).unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "waiting");
        assert_eq!(last_user(&store), "now");
        assert_eq!(
            store.item("chat-1", asked).unwrap().unwrap()["status"],
            "cancelled"
        );
        // An idle chat sends the steered message at once.
        assert!(store.move_status("chat-1", "waiting", "running").unwrap());
        store.end_turn("chat-1", Some("boom")).unwrap();
        store.steer("chat-1", Steer::Queued(&ids[0])).unwrap();
        assert_eq!(statuses(&store, "chat-1"), ("waiting".into(), None));
        assert_eq!(last_user(&store), "a");
        assert_eq!(queued(&store, "chat-1", "text"), ["b"]);
    }

    #[test]
    fn a_waiting_chat_queues_a_message_and_items_keep_their_order() {
        let (_folder, store) = store();
        let chat = store.create("chat-1", &json!("devin")).unwrap();
        assert_eq!(
            (chat.status.as_str(), chat.harness),
            ("idle", json!("devin"))
        );
        store.send("chat-1", "first").unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "waiting");
        store.send("chat-1", "second").unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "waiting");
        assert!(matches!(
            store.send("chat-9", "x"),
            Err(StoreError::Invalid(_))
        ));
        let seq = store
            .add_item("chat-1", "agent", &json!({"text": "Hel"}))
            .unwrap();
        store
            .set_item("chat-1", seq, &json!({"text": "Hello"}))
            .unwrap();
        let items = store.items("chat-1").unwrap();
        let shown: Vec<(&Value, &Value, &Value)> = items
            .iter()
            .map(|item| (&item["seq"], &item["kind"], &item["text"]))
            .collect();
        assert_eq!(
            shown,
            [
                (&json!(1), &json!("user"), &json!("first")),
                (&json!(2), &json!("agent"), &json!("Hello")),
            ]
        );
        assert_eq!(
            store.last_user_text("chat-1").unwrap().as_deref(),
            Some("first")
        );
        assert_eq!(
            store.first_user_text("chat-1").unwrap().as_deref(),
            Some("first")
        );
    }

    #[test]
    fn an_answer_must_name_a_waiting_request_and_one_of_its_options() {
        let (_folder, store) = store();
        store.create("chat-1", &json!("devin")).unwrap();
        let seq = permission(&store, "chat-1", "7");
        assert!(matches!(
            store.approve("chat-1", "7", "always"),
            Err(StoreError::Invalid(text)) if text.ends_with("its options are allow.")
        ));
        assert!(matches!(
            store.approve("chat-1", "8", "allow"),
            Err(StoreError::Conflict(_))
        ));
        store.approve("chat-1", "7", "allow").unwrap();
        let item = store.item("chat-1", seq).unwrap().unwrap();
        assert_eq!(
            (&item["status"], &item["answer"]),
            (&json!("answered"), &json!("allow"))
        );
        assert!(matches!(
            store.approve("chat-1", "7", "allow"),
            Err(StoreError::Conflict(_))
        ));
    }

    #[test]
    fn a_question_or_plan_is_answered_like_a_permission_and_an_ended_turn_closes_them() {
        let (_folder, store) = store();
        store.create("chat-1", &json!("cursor")).unwrap();
        let ask = |kind: &str, request: &str, option: &str| {
            let item = json!({"request_id": request, "title": "?", "status": "waiting",
                              "options": [{"option_id": option, "name": option, "kind": ""}]});
            store.add_item("chat-1", kind, &item).unwrap()
        };
        let question = ask("question", "q", "dev");
        let plan = ask("plan", "p", "approve");
        store.approve("chat-1", "q", "dev").unwrap();
        assert_eq!(
            store.item("chat-1", question).unwrap().unwrap()["answer"],
            "dev"
        );
        store.send("chat-1", "go").unwrap();
        store.end_turn("chat-1", None).unwrap();
        assert_eq!(
            store.item("chat-1", plan).unwrap().unwrap()["status"],
            "cancelled"
        );
        // Any other kind of item is no request.
        store
            .add_item(
                "chat-1",
                "tool",
                &json!({"request_id": "t", "status": "waiting"}),
            )
            .unwrap();
        assert!(matches!(
            store.approve("chat-1", "t", "x"),
            Err(StoreError::Conflict(_))
        ));
    }

    #[test]
    fn a_cancel_drops_an_unsent_message_and_stops_a_running_turn() {
        let (_folder, store) = store();
        store.create("chat-1", &json!("devin")).unwrap();
        store.cancel("chat-1").unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "idle");
        store.send("chat-1", "hi").unwrap();
        store.cancel("chat-1").unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "idle");
        let last = store.items("chat-1").unwrap().pop().unwrap();
        assert_eq!(last["kind"], "error");
        store.send("chat-1", "again").unwrap();
        assert!(store.move_status("chat-1", "waiting", "running").unwrap());
        assert!(!store.move_status("chat-1", "waiting", "running").unwrap());
        let seq = permission(&store, "chat-1", "1");
        store.cancel("chat-1").unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "cancelling");
        store.end_turn("chat-1", None).unwrap();
        assert_eq!(statuses(&store, "chat-1"), ("idle".into(), None));
        assert_eq!(
            store.item("chat-1", seq).unwrap().unwrap()["status"],
            "cancelled"
        );
    }

    #[test]
    fn a_claim_is_taken_once_and_recovery_ends_an_interrupted_turn() {
        let (_folder, store) = store();
        for id in ["chat-a", "chat-b"] {
            store.create(id, &json!("devin")).unwrap();
            store.send(id, "hi").unwrap();
        }
        assert_eq!(store.list_waiting().unwrap(), ["chat-a", "chat-b"]);
        assert!(store.claim("chat-a", "d1").unwrap());
        assert!(!store.claim("chat-a", "d2").unwrap());
        assert!(store.claim("chat-b", "d1").unwrap());
        assert!(store.list_waiting().unwrap().is_empty());
        assert!(store.busy("d1").unwrap());
        assert!(!store.busy("d2").unwrap());
        store.move_status("chat-a", "waiting", "running").unwrap();
        assert_eq!(store.recover().unwrap(), ["chat-a", "chat-b"]);
        assert_eq!(
            statuses(&store, "chat-a"),
            (
                "idle".into(),
                Some("Golem restarted during this turn, so it stopped.".into())
            )
        );
        // The message chat-b's daemon hadn't sent waits for the next daemon.
        assert_eq!(store.list_waiting().unwrap(), ["chat-b"]);
        store.release("chat-b", "d1").unwrap();
        assert!(store.claim("chat-b", "d2").unwrap());
        store.release("chat-b", "d1").unwrap();
        assert_eq!(
            store.get("chat-b").unwrap().unwrap().claim.as_deref(),
            Some("d2")
        );
    }

    #[test]
    fn a_delete_removes_an_unhosted_chat_now_and_marks_a_hosted_one_for_its_host() {
        let (_folder, store) = store();
        running_with_two_queued(&store);
        store.cancel("chat-1").unwrap();
        store.link_experiment("chat-1", "exp-a").unwrap();
        store.create("chat-2", &json!("devin")).unwrap();
        store.link_experiment("chat-2", "exp-b").unwrap();
        // chat-1's turn ran without a host here, so it has no claim.
        assert_eq!(store.delete("chat-1").unwrap(), Deletion::Now);
        assert!(store.get("chat-1").unwrap().is_none());
        assert!(store.items("chat-1").unwrap().is_empty());
        assert!(store.queued("chat-1").unwrap().is_empty());
        assert!(!store.queue_held("chat-1").unwrap());
        assert!(store.experiments("chat-1").unwrap().is_empty());
        // A hosted chat is left for its host, and is gone for everyone else.
        store.send("chat-2", "hi").unwrap();
        assert!(store.claim("chat-2", "d1").unwrap());
        assert_eq!(store.delete("chat-2").unwrap(), Deletion::ByDaemon);
        assert!(store.list().unwrap().is_empty());
        assert_eq!(store.list_deleting().unwrap(), ["chat-2"]);
        assert!(matches!(
            store.delete("chat-2"),
            Err(StoreError::Invalid(_))
        ));
        assert!(!store.move_status("chat-2", "waiting", "running").unwrap());
        // The end of a cancelled turn leaves it deleting.
        store.end_turn("chat-2", None).unwrap();
        assert_eq!(statuses(&store, "chat-2").0, "deleting");
        assert!(store.remove_deleting("chat-2").unwrap());
        assert!(store.get("chat-2").unwrap().is_none());
        assert!(store.experiments("chat-2").unwrap().is_empty());
        assert!(!store.remove_deleting("chat-2").unwrap());
    }

    #[test]
    fn experiments_link_only_to_a_chat_that_exists_newest_first() {
        let (_folder, store) = store();
        store.create("chat-1", &json!("devin")).unwrap();
        assert!(store.link_experiment("chat-1", "exp-a").unwrap());
        assert!(store.link_experiment("chat-1", "exp-b").unwrap());
        assert!(!store.link_experiment("chat-9", "exp-c").unwrap());
        assert_eq!(store.experiments("chat-1").unwrap(), ["exp-b", "exp-a"]);
        store.set_session("chat-1", "sess-1").unwrap();
        let found = store.get("chat-1").unwrap().unwrap();
        assert_eq!(found.acp_session_id.as_deref(), Some("sess-1"));
    }
}
