//! Whether each local CLI an experiment step can call (Claude, Codex, Devin, Cursor) is signed
//! in, checked without calling a model (`plugin/providers.py`), and the last check and sign-in as
//! `providers` prints them and `status` turns into blockers.
//!
//! Each local CLI's version is checked first, as eevee checks it before every call: one older than
//! eevee's minimum, or whose version eevee can't read, is `outdated`, with eevee's message, since
//! every call would refuse it. Then each runs its own status command in the environment a judge
//! call's CLI gets from eevee (the user's home for Claude, else an isolated home linking only the
//! stored login and holding level `none`'s files, removed after the check), so the check sees the
//! same stored login and settings a judge call would. `claude auth status` and `devin models` ask
//! the provider; `codex login status` only reads Codex's saved file, so an expired Codex login
//! still reads as signed in. Cursor's `agent status` is assumed to ask Cursor; it was not checked
//! live.
//! The result goes to `<state folder>/providers.json`.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eevee::home::RunHome;
use eevee::once::status_env;
use golem_eval::canonical_json::{INDENTED_ASCII, dumps};
use golem_eval::judges::cli::{ADDED_ENV, Provider};
use jiff::{SignedDuration, Timestamp};
use prompting_time_plugin::status::{Blocker, Dot};
use serde_json::{Value, json};

use crate::failure::Result as Outcome;
use crate::state::{process_alive, read_json, state_dir};
use crate::text::{one_line, py_splitlines, py_strip};
use eevee_os::fs::write_atomic;

/// How long a CLI's status command may take; black-box tests may name another in
/// `GOLEM_TEST_CLI_CHECK_TIMEOUT`.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// The most characters of a check's or sign-in's detail line.
pub const DETAIL_LIMIT: usize = 240;
const CODEX_NOTE: &str =
    "Codex checks only its saved login file, so an expired login still reads as signed in.";

/// `claude auth status --text`'s own wording for a missing login.
const CLAUDE_SIGNED_OUT: &str = "Not logged in. Run claude auth login to authenticate.";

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

/// Where `provider`'s check runs: the home a judge call's CLI gets (kept until the check ends,
/// when an isolated one is removed), an empty folder of its own to start in, and the
/// environment, with the variables Golem adds to every call.
fn check_env(
    provider: Provider,
) -> Result<(RunHome, tempfile::TempDir, BTreeMap<String, String>), String> {
    let folder = tempfile::Builder::new()
        .prefix("golem-check-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    // The user's home for Claude; else an isolated one with the files a call's level none run
    // puts there: Devin's config, which keeps its first-run banner off stdout, and Cursor's
    // settings, which may hold its sign-in.
    let (home, mut env) =
        status_env(provider.cli(), &eevee::env::process_env()).map_err(|error| error.message)?;
    // A call's additions come last, as eevee adds them.
    env.extend(
        ADDED_ENV
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string())),
    );
    Ok((home, folder, env))
}

/// Runs `argv` in `cwd` to its end or `timeout`; stdout, stderr, and the exit code, or None on
/// timeout.
fn run_captured(
    program: &Path,
    argv: &[&str],
    env: &BTreeMap<String, String>,
    cwd: &Path,
    timeout: Duration,
) -> std::io::Result<Option<(String, String, Option<i32>)>> {
    let mut child = Command::new(program)
        .args(&argv[1..])
        .env_clear()
        .envs(env)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    Ok(Some((stdout, stderr, status.code())))
}

fn first_line(texts: &[&str]) -> Option<String> {
    texts
        .iter()
        .flat_map(|text| py_splitlines(text))
        .find(|line| !py_strip(line).is_empty())
        .map(str::to_string)
}

fn check_cli(provider: Provider, argv: &[&str]) -> Value {
    let name = provider.name();
    let (_home, folder, env) = match check_env(provider) {
        Ok(found) => found,
        Err(error) => {
            return result(
                name,
                "unknown",
                Some(&format!("{} could not start: {error}", argv.join(" "))),
            );
        }
    };
    let path = env.get("PATH").cloned().unwrap_or_default();
    let Some(program) = which(argv[0], &path) else {
        return result(
            name,
            "not_installed",
            Some(&format!("{} is not on PATH", argv[0])),
        );
    };
    // eevee refuses to run a CLI older than its minimum, so a signed-in one that old would fail
    // every call. A CLI newer than eevee tested still runs, so its warning blocks nothing.
    if let Err(error) = eevee::version::check(provider.cli(), &program, &env) {
        return result(name, "outdated", Some(&error.message));
    }
    let command = argv.join(" ");
    let timeout = crate::state::test_timeout("GOLEM_TEST_CLI_CHECK_TIMEOUT", CHECK_TIMEOUT);
    let (stdout, stderr, code) = match run_captured(&program, argv, &env, folder.path(), timeout) {
        Ok(Some(finished)) => finished,
        Ok(None) => {
            return result(
                name,
                "unknown",
                Some(&format!(
                    "{command} did not answer in {} s",
                    timeout.as_secs()
                )),
            );
        }
        Err(error) => {
            return result(
                name,
                "unknown",
                Some(&format!("{command} could not start: {error}")),
            );
        }
    };
    // Claude prints JSON whose loggedIn decides: one report has the command exit non-zero while
    // signed in. Its first line is only "{", so a signed-out detail never quotes it.
    let claude = match provider {
        Provider::Claude => serde_json::from_str::<Value>(&stdout).ok(),
        _ => None,
    };
    let signed_in = match claude.as_ref().and_then(|status| status.get("loggedIn")) {
        Some(logged_in) => logged_in == &json!(true),
        // Unverified: `agent status` may exit 0 while it says it is signed out, so its words
        // decide too.
        None if provider == Provider::Cursor => {
            let said = format!("{stdout}\n{stderr}").to_lowercase();
            code == Some(0)
                && ![
                    "not logged in",
                    "not authenticated",
                    "unauthenticated",
                    "logged out",
                ]
                .iter()
                .any(|words| said.contains(words))
        }
        None => code == Some(0),
    };
    if signed_in {
        let note = (provider == Provider::Codex).then_some(CODEX_NOTE);
        return result(name, "signed_in", note);
    }
    let detail = match &claude {
        Some(status) if status.get("loggedIn") == Some(&json!(false)) => {
            Some(CLAUDE_SIGNED_OUT.to_string())
        }
        Some(_) => first_line(&[&stderr]),
        None => first_line(&[&stderr, &stdout]),
    }
    .unwrap_or_else(|| format!("{command} reports no login"));
    result(name, "signed_out", Some(&detail))
}

/// Runs every check at once, saves the result in the state folder, and returns it.
pub fn check_providers() -> Outcome<Value> {
    let providers: Vec<Value> = std::thread::scope(|scope| {
        let checks = [
            scope.spawn(|| check_cli(Provider::Claude, &["claude", "auth", "status"])),
            scope.spawn(|| check_cli(Provider::Codex, &["codex", "login", "status"])),
            // `devin auth status` only looks for the credentials file and exits 0 either way.
            scope.spawn(|| check_cli(Provider::Devin, &["devin", "models"])),
            scope.spawn(|| check_cli(Provider::Cursor, &["agent", "status"])),
        ];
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
