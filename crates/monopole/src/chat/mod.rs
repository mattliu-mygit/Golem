//! The Hill climbs page's chat with the orchestrator agent. Each chat is a live ACP session
//! (`acp`) with an agent in the harness the settings choose (`harness`), which Monopole's daemon
//! hosts (`host`); the page drives it through plugin actions (`actions`).
//!
//! Chats live in the run database, beside runs and experiments: `chats` holds each chat's
//! harness, ACP session, and status, `chat_items` what the chat shows, in order, and
//! `chat_experiments` the experiments the chat's agent created (`experiment-new` reads
//! `MONOPOLE_CHAT_ID`, which the host passes to the harness). The link is a table of its own,
//! not a column on `experiments`, because existing run databases already have that table and
//! `CREATE TABLE IF NOT EXISTS` would not add the column.
//!
//! A chat's status: idle → waiting (chat-send saved the user's text) → running (the daemon sent
//! it to the agent) ⇄ needs_you (the agent asks a permission) → idle when the turn ends.
//! chat-cancel moves a waiting chat back to idle, and a running one to cancelling until the agent
//! stops. As for experiments, the daemon claims a waiting chat through `claim` (NULL = no host).
//!
//! An item's `kind` and fields: `user` or `agent` (`text`; an agent's consecutive text chunks
//! merge into one item), `tool` (`tool_call_id`, `title`, `tool_kind`, `status`), `permission`
//! (`request_id`, `title`, `options`, `status` waiting, answered, or cancelled, and `answer`, the
//! option chosen), or `error` (`text`).
//!
//! These tables share the run database's schema version (`runs::store::SCHEMA_VERSION`): change
//! them only together with a bump there.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use monopole_ces::canonical_json::dumps;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Map, Value, json};

use crate::runs::store::{SORTED, Store, StoreError, StoreResult, getrandom, now};

pub mod acp;
pub mod actions;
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
";

/// The statuses of a chat whose turn the daemon has yet to end.
const UNFINISHED: &str = "('waiting', 'running', 'needs_you', 'cancelling')";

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

/// The chat's folder in the state folder, where its harness runs.
pub fn folder(id: &str) -> PathBuf {
    crate::state::state_dir().join("chats").join(id)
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
    /// Opens the run database's chat tables, creating them when they are new; the run store
    /// first checks the database's schema version.
    pub fn open(path: &Path) -> StoreResult<ChatStore> {
        drop(Store::open(path)?);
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

    /// Why a write that needed another status changed nothing.
    fn refusal(connection: &Connection, id: &str, what: &str) -> StoreError {
        match Self::row(connection, id) {
            Err(error) => error,
            Ok(None) => StoreError::Invalid(format!("There is no chat {id}.")),
            Ok(Some(found)) => {
                StoreError::Conflict(format!("Chat {id} is {}; {what}", found.status))
            }
        }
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

    /// Every chat, newest first.
    pub fn list(&self) -> StoreResult<Vec<Chat>> {
        let connection = self.lock();
        let mut statement =
            connection.prepare("SELECT * FROM chats ORDER BY created_at DESC, rowid DESC")?;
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

    /// Saves the user's message to an idle chat and hands its turn to the daemon.
    pub fn send(&self, id: &str, text: &str) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE chats SET status = 'waiting', error = NULL WHERE chat_id = ? AND status = 'idle'",
            params![id],
        )?;
        if changed != 1 {
            return Err(Self::refusal(
                &transaction,
                id,
                "send once the agent's turn ends, or cancel it",
            ));
        }
        Self::insert_item(&transaction, id, "user", &json!({"text": text}))?;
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

    /// Marks the permission requests still waiting for an answer cancelled.
    fn close_permissions(connection: &Connection, id: &str) -> StoreResult<()> {
        connection.execute(
            "UPDATE chat_items SET json = json_set(json, '$.status', 'cancelled') \
             WHERE chat_id = ? AND kind = 'permission' \
             AND json_extract(json, '$.status') = 'waiting'",
            params![id],
        )?;
        Ok(())
    }

    /// Cancels the permission requests still waiting for an answer.
    pub fn cancel_permissions(&self, id: &str) -> StoreResult<()> {
        Self::close_permissions(&self.lock(), id)
    }

    /// Ends the chat's turn: idle, its waiting permission requests cancelled, and with `error`,
    /// an error item and the chat's error.
    pub fn end_turn(&self, id: &str, error: Option<&str>) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(text) = error {
            Self::insert_item(&transaction, id, "error", &json!({"text": text}))?;
        }
        Self::close_permissions(&transaction, id)?;
        transaction.execute(
            &format!(
                "UPDATE chats SET status = 'idle', error = ? \
                 WHERE chat_id = ? AND status IN {UNFINISHED}"
            ),
            params![error, id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Cancels the chat's turn: a message the daemon hasn't sent stays unsent, and a running
    /// turn becomes cancelling until the agent stops. An idle chat stays as it is.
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

    /// Saves the user's answer, one of its options, to the permission request `request_id` that
    /// waits for one; the daemon passes it to the agent.
    pub fn approve(&self, id: &str, request_id: &str, option_id: &str) -> StoreResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: Option<(i64, String)> = transaction
            .query_row(
                "SELECT seq, json FROM chat_items WHERE chat_id = ? AND kind = 'permission' \
                 AND json_extract(json, '$.request_id') = ? \
                 AND json_extract(json, '$.status') = 'waiting' ORDER BY seq DESC LIMIT 1",
                params![id, request_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((seq, text)) = found else {
            return Err(StoreError::Conflict(format!(
                "Chat {id} has no permission request {request_id} waiting for an answer."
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
                "Permission request {request_id} has no option {option_id}; its options are {}.",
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
                self.end_turn(
                    id,
                    Some("Monopole restarted during this turn, so it stopped."),
                )?;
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

    #[test]
    fn a_message_goes_to_an_idle_chat_only_and_items_keep_their_order() {
        let (_folder, store) = store();
        let chat = store.create("chat-1", &json!("devin")).unwrap();
        assert_eq!(
            (chat.status.as_str(), chat.harness),
            ("idle", json!("devin"))
        );
        store.send("chat-1", "first").unwrap();
        assert_eq!(statuses(&store, "chat-1").0, "waiting");
        assert_eq!(
            store.send("chat-1", "second").unwrap_err(),
            StoreError::Conflict(
                "Chat chat-1 is waiting; send once the agent's turn ends, or cancel it".into()
            )
        );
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
                Some("Monopole restarted during this turn, so it stopped.".into())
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
