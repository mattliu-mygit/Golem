//! The chat agent's read-only GitHub token. `set-github-token` stores it in the macOS Keychain
//! (service `golem.github-read`, account `token`), `github-token-status` says whose it is, and the
//! chat's host gives the harness it as `GH_TOKEN` (`chat::host`), which `gh` uses before the
//! user's own login, so the agent's `gh` reads and can't write as the user.
//!
//! The token never goes on a command line, where `ps` would show it. `security
//! add-generic-password -w` reads the password from stdin, twice to confirm it, only when it has
//! no terminal; with one, it reads the terminal and ignores stdin. So `store` runs it in a
//! session of its own (`setsid`), which has no terminal, writes the token twice, and reads it
//! back, because when the two readings differ `security` stores an empty password and still exits
//! 0. eevee's `coreweave-provider set-key` stores its key the same way. Golem reads the item with
//! `security`, the program that created it, so the Keychain doesn't ask the user.
//!
//! Other systems, such as Prompting Time's Linux cloud instance, have no Keychain: there no token
//! is stored, both actions refuse, and the agent's `gh` uses whatever login it finds.

use std::io::{IsTerminal, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};

use crate::failure::{Failure, Result, refused};

const SERVICE: &str = "golem.github-read";
const ACCOUNT: &str = "token";
/// `security`'s exit code when no item matches.
const NOT_FOUND: i32 = 44;
/// How a fine-grained personal access token starts; only those can be limited to reading.
const FINE_GRAINED: &str = "github_pat_";

/// Whether this system has the macOS Keychain the token is stored in.
pub const KEYCHAIN: bool = cfg!(target_os = "macos");
const NO_KEYCHAIN: &str = "Golem stores the chat's GitHub token in the macOS Keychain, which this \
     system doesn't have, so the chat's agent's gh uses whatever login it finds.";

/// The last line `security` or `gh` wrote to stderr: its reason, never the token.
fn reason(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    stderr.trim().lines().last().unwrap_or_default().to_string()
}

/// The stored token, or None when the Keychain has none or there is no Keychain.
pub fn stored() -> std::result::Result<Option<String>, String> {
    if !KEYCHAIN {
        return Ok(None);
    }
    let found = Command::new("security")
        .args(["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("couldn't run security: {error}"))?;
    match found.status.code() {
        Some(0) => {
            let token = String::from_utf8_lossy(&found.stdout).trim().to_string();
            Ok((!token.is_empty()).then_some(token))
        }
        Some(NOT_FOUND) => Ok(None),
        _ => Err(format!(
            "security find-generic-password failed ({}): {}",
            found.status,
            reason(&found)
        )),
    }
}

/// Stores `token` in the Keychain, replacing any stored one.
fn store(token: &str) -> Result<()> {
    if token.is_empty() {
        return Err(refused("The token is empty."));
    }
    if token.chars().any(char::is_whitespace) {
        return Err(refused("The token has a space or line break in it."));
    }
    let mut command = Command::new("security");
    command
        .args([
            "add-generic-password",
            "-U",
            "-s",
            SERVICE,
            "-a",
            ACCOUNT,
            "-w",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: the closure runs in the forked child before exec and calls only setsid, which is
    // async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|error| Failure::Other(format!("couldn't run security: {error}")))?;
    // A security that exits early closes its stdin; its exit status says why.
    let _ = child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(format!("{token}\n{token}\n").as_bytes());
    let added = child.wait_with_output()?;
    if !added.status.success() {
        return Err(Failure::Other(format!(
            "security add-generic-password failed ({}): {}",
            added.status,
            reason(&added)
        )));
    }
    if stored().map_err(Failure::Other)?.as_deref() != Some(token) {
        return Err(Failure::Other("the Keychain didn't store the token".into()));
    }
    Ok(())
}

/// `set-github-token`: stores the token on stdin's first line.
pub fn set_from_stdin() -> Result<String> {
    if !KEYCHAIN {
        return Err(refused(NO_KEYCHAIN));
    }
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(refused(
            "Pipe the token in, so it doesn't show on the screen: pbpaste | golem set-github-token",
        ));
    }
    let mut input = String::new();
    stdin.read_to_string(&mut input)?;
    store(input.lines().next().unwrap_or_default().trim())?;
    Ok(format!(
        "Stored the GitHub token in the Keychain ({SERVICE}). A chat's agent gets it as GH_TOKEN \
         when its harness next starts; `pkill -USR1 -f 'golem-run daemon'` restarts running ones."
    ))
}

/// `github-token-status`: whether a token is stored and, by `gh api user` with it, whose it is.
pub fn status() -> Result<String> {
    if !KEYCHAIN {
        return Err(refused(NO_KEYCHAIN));
    }
    let Some(token) = stored().map_err(Failure::Other)? else {
        return Err(refused(
            "No GitHub token is stored, so the chat's agent uses your own gh login. Store a \
             read-only one with: pbpaste | golem set-github-token",
        ));
    };
    let user = Command::new("gh")
        .args(["api", "user"])
        .env("GH_TOKEN", &token)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| Failure::Other(format!("couldn't run gh: {error}")))?;
    if !user.status.success() {
        return Err(refused(format!(
            "A GitHub token is stored, but `gh api user` with it failed ({}): {}",
            user.status,
            reason(&user)
        )));
    }
    let login = serde_json::from_slice::<serde_json::Value>(&user.stdout)
        .ok()
        .and_then(|user| user["login"].as_str().map(str::to_string))
        .ok_or_else(|| Failure::Other("`gh api user` printed no login".into()))?;
    let mut text = format!("A GitHub token is stored and works: gh signs in with it as {login}.");
    if !token.starts_with(FINE_GRAINED) {
        text.push_str(
            " It isn't a fine-grained token (github_pat_…), so it may be able to write; \
             replace it with a fine-grained one that only reads.",
        );
    }
    Ok(text)
}
