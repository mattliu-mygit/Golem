//! The run database: one SQLite file that holds experiments (`experiments::store`) and chats
//! (`chat`), and, in databases from before Golem was only hill climbing, the retired evaluation
//! runs, which Golem leaves as they are and never reads. The file keeps its old default name and
//! location (`settings::run_db_path`) so existing chats and experiments stay.
//!
//! The schema version (`PRAGMA user_version`) stays 12, the version those databases have; the
//! experiment and chat tables share it. The database is disposable pre-release state and is never
//! migrated: a database another schema wrote is refused.

use std::path::Path;
use std::time::Duration;

use golem_eval::canonical_json::Style;
use rusqlite::{Connection, TransactionBehavior};

pub const SCHEMA_VERSION: i64 = 12;

/// `json.dumps(value, sort_keys=True)`: the store's JSON columns.
pub const SORTED: Style = Style {
    sort_keys: true,
    ensure_ascii: true,
    indent: None,
    compact: false,
};

#[derive(Debug, Clone, PartialEq)]
pub enum StoreError {
    /// The row's state refused the write.
    Conflict(String),
    /// The request itself is invalid, or the row doesn't exist.
    Invalid(String),
    /// The database failed, or was written by an incompatible Golem.
    Database(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Conflict(text) | StoreError::Invalid(text) | StoreError::Database(text) => {
                f.write_str(text)
            }
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        StoreError::Database(error.to_string())
    }
}

pub type StoreResult<T> = Result<T, StoreError>;

/// How long a write waits for another connection's write transaction.
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

/// Switches the database to WAL. SQLite answers a switch that races another connection's lock
/// with "database is locked" at once, without waiting the busy timeout, so this retries until
/// the timeout; a database already in WAL needs no lock.
fn use_wal(connection: &Connection) -> StoreResult<()> {
    let started = std::time::Instant::now();
    loop {
        match connection.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(())) {
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::DatabaseBusy
                    && started.elapsed() < BUSY_TIMEOUT =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            other => return Ok(other?),
        }
    }
}

pub fn getrandom(bytes: &mut [u8]) {
    use std::io::Read;
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = file.read_exact(bytes);
    }
}

pub fn now() -> String {
    crate::now_iso()
}

/// Readies the run database before a store opens its tables: creates the file and its folder
/// when they are new, switches it to WAL, and checks its schema version, writing it into a new,
/// empty database; refuses one another schema wrote.
///
/// A database already at this schema takes no write lock, so an action can open it while the
/// daemon writes. Readying a new one checks and writes the version in one write transaction, so
/// a daemon and actions readying a new database at once all succeed.
pub fn prepare(path: &Path) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    use_wal(&connection)?;
    let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = transaction.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let tables: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
        [],
        |r| r.get(0),
    )?;
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    if version != 0 || tables > 0 {
        return Err(StoreError::Database(format!(
            "unsupported run database schema: {version}; delete {} to start with an empty run \
             database",
            path.display()
        )));
    }
    transaction.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_database_is_schema_12_and_another_schema_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("runs.db");
        prepare(&path).unwrap();
        let version: i64 = Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 12);
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version = 11")
            .unwrap();
        let Err(StoreError::Database(message)) = prepare(&path) else {
            panic!("a v11 database must be refused");
        };
        assert!(message.starts_with("unsupported run database schema: 11; delete"));
    }

    #[test]
    fn a_daemon_and_actions_opening_a_new_database_at_once_all_succeed() {
        for _ in 0..50 {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("runs.db");
            std::thread::scope(|scope| {
                let opened = [
                    scope.spawn(|| crate::chat::ChatStore::open(&path).err()),
                    scope.spawn(|| crate::experiments::store::ExperimentStore::open(&path).err()),
                ];
                for found in opened {
                    assert_eq!(found.join().unwrap(), None);
                }
            });
        }
    }

    #[test]
    fn opening_a_current_database_waits_for_no_write_lock() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("runs.db");
        drop(crate::chat::ChatStore::open(&path).unwrap());
        let mut writer = Connection::open(&path).unwrap();
        let transaction = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(crate::chat::ChatStore::open(&path).err(), None);
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(transaction);
    }
}
