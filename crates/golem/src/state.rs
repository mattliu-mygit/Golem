//! Golem's state folder, the files in it, and the run database's path (`plugin/settings.py`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::failure::Result;

/// `default`, or the seconds a black-box test names in environment variable `variable`, so a
/// test of a deadline doesn't wait out the real one.
pub fn test_timeout(variable: &str, default: Duration) -> Duration {
    std::env::var(variable)
        .ok()
        .and_then(|text| text.parse::<f64>().ok())
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .unwrap_or(default)
}

/// The user's home folder, `$HOME`, as Python's `Path.home()` reads it.
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// `path` with a leading `~` replaced by the home folder (Python's `expanduser`).
pub fn expand_user(path: &str) -> PathBuf {
    if path == "~" {
        home()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// `$XDG_STATE_HOME/golem`, else `~/.local/state/golem`: the folder Prompting Time watches
/// and passes XDG_STATE_HOME for. A relative XDG_STATE_HOME is ignored.
pub fn state_dir() -> PathBuf {
    let root = match std::env::var("XDG_STATE_HOME") {
        Ok(base) if !base.is_empty() && Path::new(&base).is_absolute() => PathBuf::from(base),
        _ => home().join(".local").join("state"),
    };
    root.join("golem")
}

/// The state folder's name before Golem was renamed from Monopole.
const LEGACY_STATE_NAME: &str = "monopole";

/// Moves the state folder from its old name, `monopole`, to `golem` beside it, once: only when
/// `golem` doesn't exist and `monopole` does. Runs at startup, before anything reads state. A
/// rename within one folder is atomic, so a second copy starting at the same moment finds either
/// folder whole. A failed move is reported and the command goes on with the new folder.
pub fn migrate_legacy_state_dir() {
    let new = state_dir();
    match migrate_legacy(&new) {
        Ok(Some(old)) => eprintln!(
            "golem: moved the state folder {} to {}",
            old.display(),
            new.display()
        ),
        Ok(None) => {}
        Err((old, error)) => eprintln!(
            "golem: couldn't move the state folder {} to {}: {error}; move it by hand",
            old.display(),
            new.display()
        ),
    }
}

/// Renames `<new's parent>/monopole` to `new` when `new` is missing and the old folder exists,
/// returning the old folder it moved.
fn migrate_legacy(new: &Path) -> std::result::Result<Option<PathBuf>, (PathBuf, std::io::Error)> {
    let Some(old) = new.parent().map(|root| root.join(LEGACY_STATE_NAME)) else {
        return Ok(None);
    };
    if new.symlink_metadata().is_ok() || !old.is_dir() {
        return Ok(None);
    }
    match std::fs::rename(&old, new) {
        Ok(()) => Ok(Some(old)),
        // Another copy moved it first.
        Err(_) if new.is_dir() && !old.exists() => Ok(None),
        Err(error) => Err((old, error)),
    }
}

/// Writes through a temporary file (mode 600) and a rename, so a reader never sees half a file.
pub fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut file = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .tempfile_in(parent)?;
    file.write_all(text.as_bytes())?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Whether `pid`, as a state file recorded it, names a running process.
pub fn process_alive(pid: Option<&Value>) -> bool {
    let Some(pid) = pid.and_then(Value::as_i64) else {
        return false;
    };
    if pid <= 1 || pid > i64::from(i32::MAX) {
        return false;
    }
    // SAFETY: kill with signal 0 only checks whether the process exists.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// A JSON file in the state folder, or None when it is missing or not JSON.
pub fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_legacy_state_folder_moves_to_the_new_name_once() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = (root.path().join("monopole"), root.path().join("golem"));
        std::fs::create_dir_all(old.join("chats")).unwrap();
        std::fs::write(old.join("settings.json"), "{}").unwrap();

        assert_eq!(migrate_legacy(&new).unwrap(), Some(old.clone()));
        assert!(!old.exists());
        assert_eq!(
            std::fs::read_to_string(new.join("settings.json")).unwrap(),
            "{}"
        );
        assert!(new.join("chats").is_dir());
        // Already moved: nothing to do, so nothing is logged again.
        assert_eq!(migrate_legacy(&new).unwrap(), None);
    }

    #[test]
    fn an_existing_new_state_folder_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = (root.path().join("monopole"), root.path().join("golem"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("settings.json"), "old").unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("settings.json"), "new").unwrap();

        assert_eq!(migrate_legacy(&new).unwrap(), None);
        assert_eq!(
            std::fs::read_to_string(old.join("settings.json")).unwrap(),
            "old"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("settings.json")).unwrap(),
            "new"
        );
    }

    #[test]
    fn without_a_legacy_state_folder_nothing_moves() {
        let root = tempfile::tempdir().unwrap();
        let new = root.path().join("golem");
        assert_eq!(migrate_legacy(&new).unwrap(), None);
        assert!(!new.exists());
    }
}
