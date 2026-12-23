//! Whether each local CLI an experiment step can call (Claude, Codex, Devin, Cursor) is signed
//! in, checked without calling a model (`plugin/providers.py`), and the last check and sign-in as
//! `providers` prints them and `status` turns into blockers.
//!
//! eevee's sign-in check (`eevee::once::signed_in`) asks each CLI: its version first, as eevee
//! checks it before every call (one older than eevee's minimum, or whose version eevee can't
//! read, is `outdated`, with eevee's message, since every call would refuse it), then its own
//! status command, which its docs list, in the environment a judge call's CLI gets from eevee
//! (the user's home for Claude, else an isolated home linking only the stored login and holding
//! level `none`'s files, removed after the check), so the check sees the same stored login and
//! settings a judge call would. A command that doesn't say, such as one that doesn't answer in
//! time, is `unknown`. `codex login status` only reads Codex's saved file, so an expired Codex
//! login still reads as signed in.
//! The result goes to `<state folder>/providers.json`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use eevee::error::Kind;
use eevee::once::{SignedIn, signed_in, status_env};
use golem_eval::canonical_json::{INDENTED_ASCII, dumps};
use golem_eval::judges::cli::{ADDED_ENV, Provider};
use jiff::{SignedDuration, Timestamp};
use prompting_time_plugin::status::{Blocker, Dot};
use serde_json::{Value, json};

use crate::failure::Result as Outcome;
use crate::state::{process_alive, read_json, state_dir};
use crate::text::one_line;
use eevee_os::fs::write_atomic;

/// How long a CLI's status command may take (eevee's `login_check`).
pub const CHECK_TIMEOUT: Duration = eevee::timing::Timing::PRODUCTION.login_check;
/// The most characters of a check's or sign-in's detail line.
pub const DETAIL_LIMIT: usize = 240;
const CODEX_NOTE: &str =
    "Codex checks only its saved login file, so an expired login still reads as signed in.";

pub fn title(provider: &str) -> &'static str {
    match provider {
        "claude" => "Claude",
        "codex" => "Codex",
        "devin" => "Devin",
        "cursor" => "Cursor",
        _ => "",
    }
}

fn result(provider: &str, state: &str, detail: Option<&str>) -> Value {
    json!({
        "id": provider,
        "title": title(provider),
        "state": state,
        "detail": one_line(detail, DETAIL_LIMIT),
    })
}

/// Python's `shutil.which(name, path=path)`: the first executable file named `name` in a PATH
/// folder, or `name` itself when it holds a slash.
pub fn which(name: &str, path: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |candidate: &Path| {
        std::fs::metadata(candidate)
            .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
    };
    if name.contains('/') {
        return executable(Path::new(name)).then(|| PathBuf::from(name));
    }
    path.split(':')
        .map(|folder| Path::new(if folder.is_empty() { "." } else { folder }).join(name))
        .find(|candidate| executable(candidate))
}

/// Asks `provider`'s CLI whether it is signed in (`eevee::once::signed_in`), in the home and
/// environment a judge call's CLI gets (`status_env`, kept until the check ends, when an
/// isolated home is removed), with the variables Golem adds to every call.
fn check_cli(provider: Provider) -> Value {
    let name = provider.name();
    let found =
        status_env(provider.cli(), &eevee::env::process_env()).and_then(|(home, mut env)| {
            // A call's additions come last, as eevee adds them.
            env.extend(
                ADDED_ENV
                    .iter()
                    .map(|(key, value)| (key.to_string(), value.to_string())),
            );
            let signed_in = signed_in(provider.cli(), &env);
            drop(home);
            signed_in
        });
    match found {
        Ok(SignedIn::Yes) => {
            let note = (provider == Provider::Codex).then_some(CODEX_NOTE);
            result(name, "signed_in", note)
        }
        Ok(SignedIn::No { why }) => result(name, "signed_out", Some(&why)),
        Ok(SignedIn::Unknown { why }) => result(name, "unknown", Some(&why)),
        // eevee refuses to run a CLI older than its minimum, so a signed-in one that old would
        // fail every call. A CLI newer than eevee tested still runs, so its warning blocks nothing.
        Err(error) => {
            let state = match error.kind {
                Kind::CliMissing => "not_installed",
                Kind::CliVersion => "outdated",
                _ => "unknown",
            };
            result(name, state, Some(&error.message))
        }
    }
}

/// How long a CLI's status command may take: eevee's, or the seconds a black-box test names in
/// `GOLEM_TEST_CLI_CHECK_TIMEOUT`, set before any check reads it.
fn set_check_timeout() {
    let mut timing = eevee::timing::Timing::PRODUCTION;
    timing.login_check = crate::state::test_timeout("GOLEM_TEST_CLI_CHECK_TIMEOUT", CHECK_TIMEOUT);
    let _ = eevee::timing::set(timing);
}

/// Runs every check at once, saves the result in the state folder, and returns it.
pub fn check_providers() -> Outcome<Value> {
    set_check_timeout();
    let providers: Vec<Value> = std::thread::scope(|scope| {
        let checks = [
            Provider::Claude,
            Provider::Codex,
            Provider::Devin,
            Provider::Cursor,
        ]
        .map(|provider| scope.spawn(move || check_cli(provider)));
        checks
            .map(|check| check.join().expect("a check never panics"))
            .into()
    });
    let found = json!({
        "format": 1,
        "checked_at": crate::now_iso(),
        "providers": providers,
    });
    write_atomic(
        &state_dir().join("providers.json"),
        (dumps(&found, &INDENTED_ASCII) + "\n").as_bytes(),
        0o600,
    )?;
    Ok(found)
}

/// A check older than this no longer blocks anything in Prompting Time; the user rechecks it.
const BLOCKER_MAX_AGE: SignedDuration = SignedDuration::from_hours(24);

/// The last saved check, or an empty one before the first.
pub fn last_check() -> Value {
    read_json(&state_dir().join("providers.json"))
        .unwrap_or_else(|| json!({"format": 1, "checked_at": null, "providers": []}))
}

/// The last sign-in's state. A waiting sign-in whose action process is gone, as when Prompting
/// Time quit, reads as stopped.
pub fn current_sign_in() -> Value {
    let Some(mut found) = read_json(&state_dir().join("sign-in.json")) else {
        return Value::Null;
    };
    let stopped = found.get("state") == Some(&json!("waiting")) && !process_alive(found.get("pid"));
    if stopped && let Some(map) = found.as_object_mut() {
        map.insert("state".into(), json!("stopped"));
        map.insert(
            "message".into(),
            json!("The sign-in stopped without finishing."),
        );
    }
    found
}

/// Python's `datetime.fromisoformat` for the offset timestamps Golem writes.
pub fn parse_time(text: &str) -> Result<Timestamp, String> {
    text.parse::<Timestamp>()
        .map_err(|error| format!("Invalid isoformat string: {text:?} ({error})"))
}

/// Status-format blockers for the providers a check in the last day found signed out, or too
/// old for eevee to run.
pub fn blockers(now: Timestamp) -> Result<Vec<Blocker>, String> {
    let check = last_check();
    let Some(checked_at) = check
        .get("checked_at")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    else {
        return Ok(Vec::new());
    };
    if now.duration_since(parse_time(checked_at)?) > BLOCKER_MAX_AGE {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    let providers = check.get("providers").and_then(Value::as_array);
    for provider in providers.into_iter().flatten() {
        let state = provider.get("state").and_then(Value::as_str).unwrap_or("");
        let id = provider.get("id").and_then(Value::as_str).unwrap_or("");
        let words = match state {
            "signed_out" => "is signed out",
            "outdated" => "needs an update",
            _ => continue,
        };
        let title = provider.get("title").and_then(Value::as_str).unwrap_or("");
        found.push(Blocker {
            id: format!("{id}-{}", state.replace('_', "-")),
            title: format!("{title} {words}"),
            dot: Dot::Error,
            route: "/providers".into(),
            action: Some("check-providers".into()),
        });
    }
    Ok(found)
}
