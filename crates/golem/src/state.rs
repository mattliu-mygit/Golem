//! Golem's state folder and the files in it (`plugin/settings.py`).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;

use crate::failure::{Result, configuration};

/// `default`, or the seconds a black-box test names in environment variable `variable`, so a
/// test of a deadline doesn't wait out the real one.
pub fn test_timeout(variable: &str, default: Duration) -> Duration {
    std::env::var(variable)
        .ok()
        .and_then(|text| text.parse::<f64>().ok())
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .unwrap_or(default)
}

/// The user's home folder, `$HOME`, which [`find_state_dir`] has checked is set.
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .expect("Golem starts only with HOME set (state::find_state_dir)")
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

static STATE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Finds the state folder, `$XDG_STATE_HOME/golem`, else `~/.local/state/golem`
/// (`eevee_os::dirs::state_dir`): the folder Prompting Time watches and passes XDG_STATE_HOME
/// for. A relative XDG_STATE_HOME is ignored; an unset or empty HOME is a configuration error
/// rather than a guess. `main` calls it before any action.
pub fn find_state_dir() -> Result<()> {
    let found = eevee_os::dirs::state_dir("golem", None)
        .map_err(|error| configuration(error.to_string()))?;
    let _ = STATE_DIR.set(found);
    Ok(())
}

/// The state folder [`find_state_dir`] found.
pub fn state_dir() -> PathBuf {
    STATE_DIR
        .get_or_init(|| {
            eevee_os::dirs::state_dir("golem", None).expect("main found the state folder first")
        })
        .clone()
}

/// The cache folder, for what Golem makes again: `$XDG_CACHE_HOME/golem` when that is an absolute
/// path, else `~/.cache/golem`. On Prompting Time's cloud instance the state folder is snapshotted
/// and kept when the instance is replaced, and the cache folder isn't.
pub fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(".cache"))
        .join("golem")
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
