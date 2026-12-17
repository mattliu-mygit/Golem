//! The confined local-CLI judge (`judges/process.py`, `judges/cli_backend.py`): one enum of
//! providers (claude, codex, devin, cursor) and, for each, how one attempt runs its CLI and how
//! its stdout carries the answer.
//!
//! Isolation (AGENTS.md): the child gets only platform essentials and stored credential
//! locations, never parent secrets or token/proxy variables. Claude runs tool-disabled. Codex
//! gets an isolated `HOME`, a `CODEX_HOME` outside its readable workspace, and a deny-by-default
//! permission profile. Devin, which can't turn its tools off, gets an isolated `HOME` linking
//! only its stored login, an explicit `--config` there denying every tool, an empty workspace,
//! the prompt in a file outside it, and its session deleted when the call ends. Cursor's `agent`
//! runs in its read-only ask mode with a `HOME` and an empty workspace of the call's own: the home
//! links only Cursor's stored login and holds a `cli-config.json` whose permissions deny every
//! tool, and the whole folder, with whatever chat the CLI saved in it, is deleted when the call
//! ends.
//!
//! Where the CLI runs is the judge's [`Runner`]: [`LocalRunner`] runs it on the Mac, and a runner
//! whose CLIs sign in from secrets (`logins_by_secret`), such as one running each call in an
//! execution provider's environment, gets the same command line with no stored login: each call
//! has a folder of its own, `/tmp/golem-calls/<random>`, at the same path on the Mac and where
//! the CLI runs, holding every file the command reads, and the command line first writes the
//! CLI's login from its secret ([`login_preamble`]).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use crate::canonical_json::{Style, dumps};
use serde_json::{Map, Value, json};

use super::atif;
use super::inference::{
    JsonSchemaSpec, JudgeResponse, Message, explicit_schema_rejection_reason,
    json_output_contract_messages, parse_exact_json_object, raw_output_digest, safe_provider_text,
};
use crate::py;

/// Receives a call's progress events, such as a retry.
pub type Activity<'a> = &'a (dyn Fn(Value) + Sync);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
    Devin,
    Cursor,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Provider> {
        Some(match name {
            "claude" => Provider::Claude,
            "codex" => Provider::Codex,
            "devin" => Provider::Devin,
            "cursor" => Provider::Cursor,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Devin => "devin",
            Provider::Cursor => "cursor",
        }
    }

    /// Claude and Cursor answer inside a JSON envelope whose `result` is the reply's text.
    fn envelope(self) -> bool {
        matches!(self, Provider::Claude | Provider::Cursor)
    }

    /// Only Claude checks a schema itself, answering in the envelope's `structured_output`.
    fn structured(self) -> bool {
        self == Provider::Claude
    }

    /// Devin and Cursor can't enforce a schema and often fence the whole JSON reply.
    fn fenced(self) -> bool {
        matches!(self, Provider::Devin | Provider::Cursor)
    }

    /// Codex reads the output schema from a file in its workspace.
    fn schema_file(self) -> bool {
        self == Provider::Codex
    }
}

const PASSTHROUGH_ENV_KEYS: [&str; 10] = [
    "PATH", "USER", "LOGNAME", "SHELL", "TMPDIR", "TMP", "TEMP", "LANG", "LC_ALL", "LC_CTYPE",
];

/// Codex's deny-by-default permission profile: tools may read only the empty workspace and the
/// minimal OS runtime paths; `CODEX_HOME` is outside the readable workspace root.
pub const CODEX_CONFINED_ARGS: [&str; 13] = [
    "--strict-config",
    "-c",
    "default_permissions=\"judge\"",
    "-c",
    "permissions.judge.filesystem={\":minimal\"=\"read\",\":workspace_roots\"={\".\"=\"read\"}}",
    "-c",
    "permissions.judge.network.enabled=false",
    "-c",
    "allow_login_shell=false",
    "-c",
    "web_search=\"disabled\"",
    "-c",
    "features.apps=false",
];

/// Devin's judge config denies every tool; `setup_complete` keeps its first-run banner off
/// stdout. Permission rules name only Devin's file, shell, fetch, and MCP tools, so it also turns
/// subagents off, skips the account's personal plugins, and blocks every other tool call, such as
/// `skill` (which would load a team plugin's skill into the answer) or `ask_user_question`, with a
/// hook; the model sees the hook's reason and answers without tools.
pub fn devin_judge_config() -> Value {
    json!({
        "version": 1,
        "shell": {"setup_complete": true},
        "subagents_enabled": false,
        "read_config_from": {"cloud": false},
        "permissions": {"deny": ["read", "edit", "grep", "glob", "exec", "Fetch(*)", "mcp__*"]},
        "hooks": {"PreToolUse": [{"matcher": ".*", "hooks": [
            {"type": "command", "command": "echo 'This call has no tools.' >&2; exit 2"},
        ]}]},
    })
}

/// Cursor's stored login under a home, which a judge home links. Unverified: Cursor documents
/// no location. `agent login` is assumed to keep its token in this file on Linux and in the
/// macOS keychain on a Mac, which a changed `HOME` doesn't hide; `CURSOR_API_KEY` or
/// `CURSOR_AUTH_TOKEN`, when set, sign in without either.
/// macOS keeps the legacy Cursor CLI's login in the user's keychain, which the CLI finds under HOME.
const CURSOR_LOGIN: &str = "Library/Keychains";
/// Cursor's CLI settings, under a home.
const CURSOR_CONFIG: &str = ".cursor/cli-config.json";
/// The variables that carry a Cursor login, passed on only to Cursor.
const CURSOR_LOGIN_ENV: [&str; 2] = ["CURSOR_API_KEY", "CURSOR_AUTH_TOKEN"];

/// Cursor's judge settings: the user's `cli-config.json` (`user`, an object, or anything else
/// for none), which may hold its sign-in details, with permissions that deny every shell
/// command, read, and write. Ask mode already turns writes and commands off; the deny rules also
/// keep reads, as of files outside the workspace, from running.
pub fn cursor_judge_config(user: &Value) -> Value {
    let mut config = match user {
        Value::Object(fields) => fields.clone(),
        _ => Map::from_iter([("version".to_string(), json!(1))]),
    };
    config.insert(
        "permissions".into(),
        json!({"allow": [], "deny": ["Shell(*)", "Read(**)", "Write(**)"]}),
    );
    Value::Object(config)
}

/// Where judging keeps its CLI state, under the user's home (`_JUDGE_*`).
#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub codex_home: PathBuf,
    pub cwd: PathBuf,
    pub devin_root: PathBuf,
    pub cursor_root: PathBuf,
}

impl Paths {
    pub fn under(home: &Path) -> Paths {
        Paths {
            home: home.to_path_buf(),
            codex_home: home.join(".codex-judge"),
            cwd: home.join(".codex-judge").join("sandbox"),
            devin_root: home.join(".devin-judge"),
            cursor_root: home.join(".cursor-judge"),
        }
    }

    pub fn from_env() -> Paths {
        Paths::under(Path::new(
            &std::env::var("HOME").unwrap_or_else(|_| "/".into()),
        ))
    }

    fn devin_home(&self) -> PathBuf {
        self.devin_root.join("home")
    }

    pub fn devin_config(&self) -> PathBuf {
        self.devin_home()
            .join(".config")
            .join("devin")
            .join("config.json")
    }
}

/// Fills `home` as Cursor's isolated home: a link to the stored login under the user's home
/// `real`, unless the login is a secret where the call runs, and the judge settings.
fn cursor_home(real: &Path, home: &Path, secret_logins: bool) -> std::io::Result<()> {
    if !secret_logins {
        link_credential(&real.join(CURSOR_LOGIN), &home.join(CURSOR_LOGIN))?;
    }
    let user = std::fs::read_to_string(real.join(CURSOR_CONFIG))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    write_if_changed(
        &home.join(CURSOR_CONFIG),
        &dumps(&cursor_judge_config(&user), &PY_DUMPS),
    )
}

/// Links a CLI's stored login into an isolated home, leaving an existing link alone.
fn link_credential(real: &Path, isolated: &Path) -> std::io::Result<()> {
    if !real.exists() || isolated.symlink_metadata().is_ok() {
        return Ok(());
    }
    std::fs::create_dir_all(isolated.parent().unwrap())?;
    match std::os::unix::fs::symlink(real, isolated) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

/// Replaces a file atomically, only when its content differs.
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|now| now == content) {
        return Ok(());
    }
    let parent = path.parent().unwrap();
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".config-")
        .tempfile_in(parent)?;
    temporary.write_all(content.as_bytes())?;
    temporary.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// `json.dumps(value)`.
const PY_DUMPS: Style = Style {
    sort_keys: false,
    ensure_ascii: true,
    indent: None,
    compact: false,
};

/// Creates the provider's state and its minimal child environment (`prepare_cli_subprocess`).
pub fn prepare_env(
    paths: &Paths,
    provider: Provider,
    source: &BTreeMap<String, String>,
) -> std::io::Result<BTreeMap<String, String>> {
    prepare(paths, provider, source, false)
}

/// The variables a call signed in from secrets takes from the Mac: only its locale. Its `PATH`
/// and temporary folder are the environment's own, and its login is a secret there.
const SECRET_LOGIN_ENV_KEYS: [&str; 3] = ["LANG", "LC_ALL", "LC_CTYPE"];

/// `prepare_env`; with `secret_logins`, for a CLI that signs in from secrets where it runs: no
/// stored login is linked, and the child environment holds no path or login of the Mac's.
fn prepare(
    paths: &Paths,
    provider: Provider,
    source: &BTreeMap<String, String>,
    secret_logins: bool,
) -> std::io::Result<BTreeMap<String, String>> {
    let link_credential = |real: &Path, isolated: &Path| match secret_logins {
        true => Ok(()),
        false => link_credential(real, isolated),
    };
    std::fs::create_dir_all(&paths.cwd)?;
    let mut child_home = paths.home.clone();
    match provider {
        Provider::Codex => {
            child_home = paths.cwd.join("home");
            std::fs::create_dir_all(&child_home)?;
            link_credential(
                &paths.home.join(".codex").join("auth.json"),
                &paths.codex_home.join("auth.json"),
            )?;
        }
        Provider::Devin => {
            child_home = paths.devin_home();
            let credentials = Path::new(".local/share/devin/credentials.toml");
            link_credential(
                &paths.home.join(credentials),
                &paths.devin_home().join(credentials),
            )?;
            write_if_changed(
                &paths.devin_config(),
                &dumps(&devin_judge_config(), &PY_DUMPS),
            )?;
        }
        Provider::Cursor => {
            // The home `providers` checks the sign-in in; each call gets one of its own (attempt).
            child_home = paths.cursor_root.join("home");
            cursor_home(&paths.home, &child_home, secret_logins)?;
        }
        Provider::Claude => {}
    }
    let passed: &[&str] = match secret_logins {
        true => &SECRET_LOGIN_ENV_KEYS,
        false => &PASSTHROUGH_ENV_KEYS,
    };
    let mut env: BTreeMap<String, String> = passed
        .iter()
        .filter_map(|k| {
            source
                .get(*k)
                .filter(|v| !v.is_empty())
                .map(|v| (k.to_string(), v.clone()))
        })
        .collect();
    if !secret_logins {
        env.entry("PATH".into())
            .or_insert_with(|| "/bin:/usr/bin".into());
    }
    env.insert("HOME".into(), child_home.display().to_string());
    env.insert("WEAVE_AGENT_ADAPTER_DISABLE".into(), "1".into());
    env.insert("WANDB_MODE".into(), "disabled".into());
    match provider {
        Provider::Codex => {
            env.insert("CODEX_HOME".into(), paths.codex_home.display().to_string());
        }
        // Claude's and Cursor's logins are secrets where the call runs.
        Provider::Claude | Provider::Cursor if secret_logins => {}
        Provider::Claude => {
            if let Some(dir) = source.get("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
                env.insert("CLAUDE_CONFIG_DIR".into(), dir.clone());
            }
        }
        Provider::Cursor => {
            for key in CURSOR_LOGIN_ENV {
                if let Some(value) = source.get(key).filter(|v| !v.is_empty()) {
                    env.insert(key.into(), value.clone());
                }
            }
        }
        Provider::Devin => {}
    }
    Ok(env)
}

/// One call's inputs, which every attempt reuses.
struct Call {
    /// Where the call keeps its CLI's state: the judge's, or the call's own folder when its CLI
    /// signs in from secrets.
    paths: Paths,
    /// The CLI signs in from secrets where it runs, so its command line writes its login first.
    secret_logins: bool,
    model: String,
    system: String,
    user: String,
    env: BTreeMap<String, String>,
    schema: Option<JsonSchemaSpec>,
    schema_path: Option<PathBuf>,
    /// Whether the CLI prints its event stream, the transcript a caller asked for; Devin
    /// exports its transcript instead.
    stream: bool,
}

/// Devin's and Cursor's first line. Their configs deny every tool, and a denied tool request ends
/// `devin -p`'s turn at once with no answer, so a model that wants to look at a file named in the
/// prompt (the A/B task author did, in run-60bffe04) returns nothing. Cursor is assumed to act
/// the same.
const NO_TOOLS: &str = "You have no tools in this call. Any tool request is denied and \
ends the call with no answer. Answer from the text below alone.";

impl Call {
    fn prompt(&self) -> String {
        if self.system.is_empty() {
            self.user.clone()
        } else {
            format!("{}\n\n{}", self.system, self.user)
        }
    }

    /// The prompt as `provider` receives it.
    fn sent(&self, provider: Provider) -> String {
        match provider {
            Provider::Claude => self.user.clone(),
            Provider::Codex => self.prompt(),
            Provider::Devin | Provider::Cursor => format!("{NO_TOOLS}\n\n{}", self.prompt()),
        }
    }
}

/// One run of a CLI: its command, stdin, environment, and working folder, and what to clean up
/// after it.
struct Attempt {
    argv: Vec<String>,
    stdin: String,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
    /// Devin's prompt file and session export.
    devin: Option<(PathBuf, PathBuf)>,
    /// Cursor's call folder, holding the call's home and workspace.
    cursor: Option<PathBuf>,
}

impl Attempt {
    /// What the runner runs: the attempt's command line, first writing the CLI's login from its
    /// secret when the call signs in that way, in the call's folder, and the files read after it.
    fn spec(&self, call: &Call, provider: Provider) -> AttemptSpec {
        let mut argv = self.argv.clone();
        if call.secret_logins
            && let Some(preamble) = login_preamble(provider)
        {
            let script = format!("{preamble}; exec \"$@\"");
            argv.splice(
                0..0,
                ["sh".to_string(), "-c".to_string(), script, "sh".to_string()],
            );
        }
        AttemptSpec {
            argv,
            stdin: self.stdin.clone(),
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            root: call.paths.home.clone(),
            outputs: self
                .devin
                .iter()
                .map(|(_, export)| export.clone())
                .collect(),
        }
    }
}

/// The shell lines that write a CLI's login from the secret carrying it, for a call whose CLI
/// signs in from secrets; none for Claude and Cursor, which read `CLAUDE_CODE_OAUTH_TOKEN` and
/// `CURSOR_API_KEY` themselves. Codex's is the text of its `auth.json` (`CODEX_AUTH_JSON`) and
/// Devin's the text of its `credentials.toml` (`DEVIN_CREDS`); each file is written only for the
/// user to read.
pub fn login_preamble(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Codex => Some(
            "set -e; umask 077; mkdir -p \"$CODEX_HOME\"; \
             printf %s \"$CODEX_AUTH_JSON\" > \"$CODEX_HOME/auth.json\"",
        ),
        Provider::Devin => Some(
            "set -e; umask 077; mkdir -p \"$HOME/.local/share/devin\"; \
             printf %s \"$DEVIN_CREDS\" > \"$HOME/.local/share/devin/credentials.toml\"",
        ),
        Provider::Claude | Provider::Cursor => None,
    }
}

/// One run of a CLI as a [`Runner`] gets it.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptSpec {
    pub argv: Vec<String>,
    pub stdin: String,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    /// The call's own folder: every file the command reads is under it. [`LocalRunner`] ignores
    /// it.
    pub root: PathBuf,
    /// The files under `root` the caller reads after the run, such as Devin's export; a runner
    /// that runs the command elsewhere brings each back to the same path, when it exists there.
    pub outputs: Vec<PathBuf>,
}

/// Where a judge's CLI runs.
pub trait Runner: Send + Sync {
    /// Runs one CLI to its end, its timeout, or `cancel`, and returns its stdout, stderr, and exit
    /// code. A run past `timeout` seconds answers as [`LocalRunner`]'s does, with exit code -9
    /// and [`timed_out_stderr`]; a cancelled one fails with [`CliError::Cancelled`].
    fn run(
        &self,
        spec: &AttemptSpec,
        timeout: f64,
        cancel: &AtomicBool,
    ) -> Result<(String, String, i32), CliError>;

    /// Whether CLIs sign in from secrets where they run rather than from the Mac's stored logins.
    fn logins_by_secret(&self) -> bool;
}

/// Runs each CLI on the Mac, in a process group of its own (`run_process`).
pub struct LocalRunner;

impl Runner for LocalRunner {
    fn run(
        &self,
        spec: &AttemptSpec,
        timeout: f64,
        cancel: &AtomicBool,
    ) -> Result<(String, String, i32), CliError> {
        run_process(
            &spec.argv,
            &spec.stdin,
            &spec.env,
            &spec.cwd,
            timeout,
            cancel,
        )
    }

    fn logins_by_secret(&self) -> bool {
        false
    }
}

/// A call's own folder, `/tmp/golem-calls/<random>`, for a CLI that signs in from secrets: the
/// same absolute path on the Mac and where the CLI runs. Removed when dropped.
struct CallRoot(PathBuf);

/// Where calls signing in from secrets keep their folders.
const CALL_ROOTS: &str = "/tmp/golem-calls";

impl CallRoot {
    fn new() -> std::io::Result<CallRoot> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(CALL_ROOTS)?;
        let folder = tempfile::Builder::new()
            .prefix("call-")
            .tempdir_in(CALL_ROOTS)?
            .keep();
        Ok(CallRoot(folder))
    }
}

impl Drop for CallRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// `json.dumps(value, separators=(",", ":"))`.
const COMPACT_ASCII: Style = Style {
    sort_keys: false,
    ensure_ascii: true,
    indent: None,
    compact: true,
};

fn attempt(paths: &Paths, provider: Provider, call: &Call) -> std::io::Result<Attempt> {
    let cwd = paths.cwd.clone();
    Ok(match provider {
        Provider::Claude => {
            let format = if call.stream { "stream-json" } else { "json" };
            let mut argv = strings(&[
                "claude",
                "-p",
                "--output-format",
                format,
                "--model",
                &call.model,
                "--tools",
                "",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--safe-mode",
                "--disable-slash-commands",
                "--no-chrome",
            ]);
            if call.stream {
                argv.push("--verbose".into());
            }
            if let Some(spec) = &call.schema {
                argv.push("--json-schema".into());
                argv.push(dumps(&spec.schema, &COMPACT_ASCII));
            }
            if !call.system.is_empty() {
                argv.push("--system-prompt".into());
                argv.push(call.system.clone());
            }
            Attempt {
                argv,
                stdin: call.user.clone(),
                cwd,
                env: call.env.clone(),
                devin: None,
                cursor: None,
            }
        }
        Provider::Codex => {
            let mut argv = strings(&[
                "codex",
                "exec",
                "--ignore-user-config",
                "--ignore-rules",
                "--ephemeral",
                "--skip-git-repo-check",
            ]);
            argv.extend(strings(&CODEX_CONFINED_ARGS));
            argv.extend(strings(&["--model", &call.model]));
            if call.stream {
                argv.push("--json".into());
            }
            if call.schema.is_some() {
                let path = call.schema_path.as_ref().ok_or_else(|| {
                    std::io::Error::other("Codex schema mode requires an output schema file")
                })?;
                argv.push("--output-schema".into());
                argv.push(path.display().to_string());
            }
            argv.extend(strings(&["-C", &cwd.display().to_string(), "-"]));
            Attempt {
                argv,
                stdin: call.prompt(),
                cwd,
                env: call.env.clone(),
                devin: None,
                cursor: None,
            }
        }
        Provider::Devin => {
            // `devin -p` ignores stdin and a prompt can pass the argv limit, so the prompt is
            // a file, outside the workspace so the workspace stays empty. Each call starts in an
            // empty folder of its own, so a call killed before it writes its export (a timeout or
            // a cancel) still finds its session with `devin list` there (finish_devin).
            let workspaces = paths.devin_root.join("workspace");
            let prompts = paths.devin_root.join("prompts");
            std::fs::create_dir_all(&workspaces)?;
            let workspace = tempfile::Builder::new()
                .prefix("call-")
                .tempdir_in(&workspaces)?
                .keep();
            if !prompts.exists() {
                std::fs::create_dir_all(&prompts)?;
                std::fs::set_permissions(
                    &prompts,
                    std::os::unix::fs::PermissionsExt::from_mode(0o700),
                )?;
            }
            let file = tempfile::Builder::new()
                .prefix("prompt-")
                .suffix(".txt")
                .tempfile_in(&prompts)?;
            let (mut stream, path) = file.keep().map_err(|e| e.error)?;
            stream.write_all(call.sent(provider).as_bytes())?;
            let text = path.display().to_string();
            let export = PathBuf::from(format!(
                "{}.export.json",
                text.strip_suffix(".txt").unwrap_or(&text)
            ));
            let argv = strings(&[
                "devin",
                "-p",
                "--model",
                &call.model,
                "--config",
                &paths.devin_config().display().to_string(),
                "--permission-mode",
                "auto",
                "--respect-workspace-trust",
                "false",
                "--prompt-file",
                &text,
                "--export",
                &export.display().to_string(),
            ]);
            Attempt {
                argv,
                stdin: String::new(),
                cwd: workspace,
                env: call.env.clone(),
                devin: Some((path, export)),
                cursor: None,
            }
        }
        Provider::Cursor => {
            // A home and an empty workspace of the call's own, under one folder that
            // finish_attempt deletes, so the chat `agent` saves under its home goes with them,
            // a call a timeout or cancel kills included. Ask mode is read-only, and the home's
            // settings deny every tool. `--trust` trusts the empty workspace, which headless runs
            // would otherwise ask about; the flag is assumed from Cursor's docs, unverified on
            // this CLI version.
            let calls = paths.cursor_root.join("calls");
            std::fs::create_dir_all(&calls)?;
            let folder = tempfile::Builder::new()
                .prefix("call-")
                .tempdir_in(&calls)?
                .keep();
            let (home, workspace) = (folder.join("home"), folder.join("workspace"));
            std::fs::create_dir_all(&workspace)?;
            cursor_home(&paths.home, &home, call.secret_logins)?;
            let mut env = call.env.clone();
            env.insert("HOME".into(), home.display().to_string());
            // The legacy Cursor CLI (`cursor-agent update --channel cursor`): Grok Build's CLI refuses
            // accounts whose Cursor team isn't unified with Grok Build. Ask mode is read-only, and
            // the prompt goes on stdin, so its length never meets the argument limit. Auto-update is
            // off: the call's fresh home has no installed version, so the CLI would download one
            // into it every call and start it in a process group of its own, which outlives the
            // call and rewrites the deleted folder.
            let argv = strings(&[
                "agent",
                "-p",
                "--output-format",
                if call.stream { "stream-json" } else { "json" },
                "--model",
                &call.model,
                "--mode",
                "ask",
                "--trust",
                "--disable-auto-update",
            ]);
            Attempt {
                argv,
                stdin: call.sent(provider),
                cwd: workspace,
                env,
                devin: None,
                cursor: Some(folder),
            }
        }
    })
}

/// Cleans up after a call: Cursor's call folder (finish_devin for Devin). A failed cleanup never
/// fails the call. A call signed in from secrets ran elsewhere, whose sessions went with where it
/// ran: its prompt, export, workspace, and the login its first command line wrote go from the
/// call's folder, so a retry's copy of the folder carries none of them (a fake provider runs the
/// command with the Mac's paths, so it writes the login into the Mac's folder).
fn finish_attempt(attempt: &Attempt, call: &Call, provider: Provider) {
    if let Some(folder) = &attempt.cursor {
        let _ = std::fs::remove_dir_all(folder);
    }
    if !call.secret_logins {
        finish_devin(attempt);
        return;
    }
    if let Some((prompt, export)) = &attempt.devin {
        let _ = std::fs::remove_file(prompt);
        let _ = std::fs::remove_file(export);
        let _ = std::fs::remove_dir_all(&attempt.cwd);
    }
    for login in written_logins(&call.paths, provider) {
        let _ = std::fs::remove_file(login);
    }
}

/// The files `login_preamble` writes for `provider` under a call's `paths`.
fn written_logins(paths: &Paths, provider: Provider) -> Vec<PathBuf> {
    match provider {
        Provider::Codex => vec![paths.codex_home.join("auth.json")],
        Provider::Devin => vec![
            paths
                .devin_home()
                .join(".local/share/devin/credentials.toml"),
        ],
        Provider::Claude | Provider::Cursor => Vec::new(),
    }
}

/// Removes Devin's prompt file and its workspace, and deletes the call's session, named by its
/// export or, for a call killed before writing one, by `devin list` in its workspace, so the judge
/// home's session store doesn't grow.
fn finish_devin(attempt: &Attempt) {
    let Some((prompt, export)) = &attempt.devin else {
        return;
    };
    let env = &attempt.env;
    let _ = std::fs::remove_file(prompt);
    let exported = std::fs::read_to_string(export)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["session_id"].as_str().map(str::to_string));
    let sessions = match exported {
        Some(session) => vec![session],
        None => listed_sessions(&attempt.cwd, env),
    };
    let cancel = AtomicBool::new(false);
    for session in sessions {
        let argv = strings(&["devin", "rm", &session, "--force"]);
        let _ = run_process(
            &argv,
            "",
            env,
            &export.parent().unwrap().to_path_buf(),
            30.0,
            &cancel,
        );
    }
    let _ = std::fs::remove_file(export);
    let _ = std::fs::remove_dir_all(&attempt.cwd);
}

/// The sessions `devin list` names whose working folder is workspace, a call's own.
fn listed_sessions(workspace: &PathBuf, env: &BTreeMap<String, String>) -> Vec<String> {
    let argv = strings(&["devin", "list", "--format", "json"]);
    let cancel = AtomicBool::new(false);
    let Ok((stdout, _, 0)) = run_process(&argv, "", env, workspace, 30.0, &cancel) else {
        return Vec::new();
    };
    let folders = [Some(workspace.clone()), workspace.canonicalize().ok()];
    serde_json::from_str::<Vec<Value>>(&stdout)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| {
            s["working_directory"]
                .as_str()
                .is_some_and(|w| folders.iter().flatten().any(|f| Path::new(w) == f))
        })
        .filter_map(|s| s["id"].as_str().map(str::to_string))
        .collect()
}

pub const MAX_CLI_RETRIES: u32 = 2;
const DIAGNOSTIC_TAIL: usize = 16_000;
const RETRYABLE_PATTERNS: [&str; 17] = [
    "error_max_structured_output_retries",
    "at capacity",
    "rate limit",
    "too many requests",
    "overloaded",
    "timed out",
    "timeout",
    "connection error",
    "connection reset",
    "network error",
    "econnreset",
    "internal server error",
    " 500",
    " 502",
    " 503",
    " 504",
    " 429",
];

fn tail(output: &str) -> String {
    let count = output.chars().count();
    output
        .chars()
        .skip(count.saturating_sub(DIAGNOSTIC_TAIL))
        .collect()
}

/// Codex echoes the prompt; a diagnostic drops it.
fn failure_diagnostic(stdout: &str, stderr: &str, prompt: &str) -> String {
    let combined = format!("{stderr}{stdout}");
    if prompt.is_empty() {
        combined
    } else {
        combined.replace(prompt, "")
    }
}

fn is_retryable(output: &str) -> bool {
    let lower = tail(output).to_lowercase();
    if lower.contains("process timed out after") {
        return false;
    }
    RETRYABLE_PATTERNS.iter().any(|p| lower.contains(p))
}

/// Why a failed attempt is worth retrying, for its transport event (`_retry_reason`).
fn retry_reason(output: &str) -> Option<&'static str> {
    let lower = tail(output).to_lowercase();
    const REASONS: [(&str, &[&str]); 7] = [
        (
            "structured_output",
            &["error_max_structured_output_retries"],
        ),
        ("rate_limit", &["rate limit", "too many requests", "429"]),
        ("capacity", &["at capacity"]),
        ("overloaded", &["overloaded"]),
        ("timeout", &["timed out", "timeout"]),
        (
            "connection",
            &[
                "connection error",
                "connection reset",
                "network error",
                "econnreset",
            ],
        ),
        (
            "server_error",
            &["internal server error", " 500", " 502", "503", " 504"],
        ),
    ];
    REASONS
        .iter()
        .find(|(_, patterns)| patterns.iter().any(|p| lower.contains(p)))
        .map(|(reason, _)| *reason)
}

fn process_error_category(output: &str, schema: bool) -> &'static str {
    let diagnostic = tail(output);
    let lower = diagnostic.to_lowercase();
    if lower.contains("error_max_structured_output_retries") {
        return "structured_output_retry_exhausted";
    }
    if schema && explicit_schema_rejection_reason(&diagnostic).is_some() {
        return "schema_output_unsupported";
    }
    if schema
        && [
            "validation failed",
            "validation error",
            "unsupported property",
            "property type is not supported",
        ]
        .iter()
        .any(|m| lower.contains(m))
    {
        return "schema_validation_error";
    }
    if is_retryable(output) {
        return "retryable_process_error";
    }
    "process_error"
}

static PROVIDER_CODE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9_.-]{1,100}$").unwrap());

fn canonical_provider_message(value: &Value) -> Option<&'static str> {
    let lower = value.as_str()?.to_lowercase();
    let table: [(&str, &[&str]); 5] = [
        ("Provider request timed out.", &["timed out", "timeout"]),
        (
            "Provider connection failed.",
            &[
                "connection error",
                "connection reset",
                "network error",
                "econnreset",
            ],
        ),
        (
            "Provider rate limit was reached.",
            &["rate limit", "too many requests", "429"],
        ),
        (
            "Provider service was unavailable.",
            &[
                "at capacity",
                "overloaded",
                "internal server error",
                " 500",
                " 502",
                "503",
                " 504",
            ],
        ),
        (
            "Provider authentication failed.",
            &[
                "authentication",
                "authenticate",
                "unauthorized",
                "invalid api key",
            ],
        ),
    ];
    table
        .iter()
        .find(|(_, patterns)| patterns.iter().any(|p| lower.contains(p)))
        .map(|(message, _)| *message)
}

/// Only allowlisted fields of the last CLI provider error envelope in the output.
pub fn provider_issue(output: &str) -> Map<String, Value> {
    let mut issue = Map::new();
    let mut index = output.find('{');
    while let Some(at) = index {
        let payload = serde_json::Deserializer::from_str(&output[at..])
            .into_iter::<Value>()
            .next()
            .and_then(Result::ok);
        if let Some(Value::Object(payload)) = &payload {
            let mut candidate = Map::new();
            if let Some(Value::Object(error)) = payload.get("error") {
                if let Some(status) = payload.get("status").and_then(Value::as_i64)
                    && payload["status"].is_i64()
                    && (100..=599).contains(&status)
                {
                    candidate.insert("provider_status".into(), json!(status));
                }
                if let Some(code) = safe_provider_text(error.get("code").unwrap_or(&Value::Null)) {
                    candidate.insert("provider_error_code".into(), json!(code));
                }
                if let Some(message) =
                    safe_provider_text(error.get("message").unwrap_or(&Value::Null))
                {
                    candidate.insert("provider_error_message".into(), json!(message));
                }
            } else if payload.get("is_error") == Some(&json!(true)) {
                let code = payload
                    .get("subtype")
                    .and_then(Value::as_str)
                    .filter(|c| PROVIDER_CODE.is_match(c));
                if let Some(code) = code {
                    candidate.insert("provider_error_code".into(), json!(code));
                }
                let message = if code == Some("error_max_structured_output_retries") {
                    Some("Provider could not produce schema-valid output.")
                } else {
                    canonical_provider_message(payload.get("result").unwrap_or(&Value::Null))
                };
                if let Some(message) = message {
                    candidate.insert("provider_error_message".into(), json!(message));
                }
            }
            if !candidate.is_empty() {
                issue = candidate;
            }
        }
        index = output[at + 1..].find('{').map(|i| at + 1 + i);
    }
    issue
}

static FENCED_OBJECT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(&format!(
        "(?s){}",
        py::pattern(r"```(?:json)?\s*(\{.*?\})\s*```")
    ))
    .unwrap()
});
static WHOLE_FENCE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(&format!(
        r"(?s)\A(?:{})\z",
        py::pattern(r"\s*```(?:json)?\s*(\{.*\})\s*```\s*")
    ))
    .unwrap()
});

/// A judge JSON object pulled out of CLI text: a fenced object first, else the first valid
/// object at any `{`, preferring one with a `score` (`_extract_json`).
pub fn extract_json(text: &str) -> Map<String, Value> {
    for found in FENCED_OBJECT.captures_iter(text) {
        if let Ok(Value::Object(map)) = serde_json::from_str(&found[1]) {
            return map;
        }
    }
    let mut best: Option<Map<String, Value>> = None;
    let mut index = text.find('{');
    while let Some(at) = index {
        if let Some(Ok(Value::Object(map))) = serde_json::Deserializer::from_str(&text[at..])
            .into_iter::<Value>()
            .next()
        {
            if map.contains_key("score") {
                return map;
            }
            best.get_or_insert(map);
        }
        index = text[at + 1..].find('{').map(|i| at + 1 + i);
    }
    best.unwrap_or_default()
}

fn unwrap_whole_json_fence(text: &str) -> String {
    match WHOLE_FENCE.captures(text) {
        Some(found) => found[1].to_string(),
        None => text.to_string(),
    }
}

/// Python's `f"{seconds:g}"` for the timeouts used here.
fn g(seconds: f64) -> String {
    if seconds.fract() == 0.0 && seconds.abs() < 1e16 {
        format!("{}", seconds as i64)
    } else {
        format!("{seconds}")
    }
}

#[derive(Debug)]
pub enum CliError {
    Cancelled,
    /// The CLI rejected schema output; the call falls back to plain JSON.
    SchemaUnsupported {
        request_count: u32,
    },
    Process {
        message: String,
        provider_issue: Map<String, Value>,
        request_count: u32,
    },
    /// The CLI couldn't run: the Python exception's name and the error's text.
    Io(&'static str, String),
    /// Where the CLI runs failed for a while, such as a provider out of capacity or out of
    /// touch: the runner's message, holding `error_category=retryable_process_error`, and how
    /// long the provider asked to wait. The judge retries it as it retries a CLI's transport
    /// failure, waiting at least that long, and fails with a `Process` error once retries run out.
    Unavailable {
        message: String,
        retry_after: Option<Duration>,
    },
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CliError::Cancelled => f.write_str("cancelled"),
            CliError::SchemaUnsupported { .. } => f.write_str("schema_output_unsupported"),
            CliError::Process { message, .. } => f.write_str(message),
            CliError::Io(_, text) => f.write_str(text),
            CliError::Unavailable { message, .. } => f.write_str(message),
        }
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        let name = match error.kind() {
            std::io::ErrorKind::NotFound => "FileNotFoundError",
            std::io::ErrorKind::PermissionDenied => "PermissionError",
            _ => "OSError",
        };
        CliError::Io(name, error.to_string())
    }
}

fn signal_group(pid: u32, signal: i32) {
    // The child leads its own process group, so the CLI's helpers stop with it.
    unsafe {
        libc::killpg(pid as i32, signal);
    }
}

/// Whether the CLI has exited, without reaping it: until it is reaped, its PID, which is also its
/// process group's ID, can't be reused, so signalling the group can't reach another process.
fn exited(pid: u32) -> std::io::Result<bool> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    if unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.si_signo != 0)
}

/// A timed-out run's stderr: what it wrote, then that it timed out after `timeout` seconds, which
/// the judge never retries.
pub fn timed_out_stderr(stderr: &str, timeout: f64) -> String {
    py::strip(&format!(
        "{stderr}\nprocess timed out after {}s",
        g(timeout)
    ))
    .to_string()
}

/// Runs one CLI to its end, its timeout, or cancellation; returns stdout, stderr, and the exit
/// code. The CLI runs in its own process group, which cancellation TERMs, then KILLs once the CLI
/// exits or 5 s pass, and which is KILLed when the CLI exits, so nothing it started outlives it.
fn run_process(
    argv: &[String],
    stdin: &str,
    env: &BTreeMap<String, String>,
    cwd: &PathBuf,
    timeout: f64,
    cancel: &AtomicBool,
) -> Result<(String, String, i32), CliError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(CliError::Cancelled);
    }
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .env_clear()
        .envs(env)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let pid = child.id();
    let mut input = child.stdin.take().unwrap();
    let text = stdin.to_string();
    let writer = std::thread::spawn(move || {
        if !text.is_empty() {
            let _ = input.write_all(text.as_bytes());
        }
    });
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    let mut timed_out = false;
    let status = loop {
        if exited(pid)? {
            // Helpers the CLI left running, such as Cursor's worker-server, would otherwise
            // outlive every call, since each call's own HOME keeps the next from reusing them.
            signal_group(pid, libc::SIGKILL);
            break child.wait()?;
        }
        if cancel.load(Ordering::SeqCst) {
            signal_group(pid, libc::SIGTERM);
            let waited = Instant::now();
            while matches!(exited(pid), Ok(false)) && waited.elapsed() <= Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            signal_group(pid, libc::SIGKILL);
            let _ = child.wait();
            return Err(CliError::Cancelled);
        }
        if Instant::now() > deadline {
            signal_group(pid, libc::SIGKILL);
            timed_out = true;
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if cancel.load(Ordering::SeqCst) {
        return Err(CliError::Cancelled);
    }
    let _ = writer.join();
    let stdout = out.join().unwrap_or_default();
    let mut stderr = err.join().unwrap_or_default();
    if timed_out {
        stderr = timed_out_stderr(&stderr, timeout);
    }
    let code = std::os::unix::process::ExitStatusExt::signal(&status)
        .map_or_else(|| status.code().unwrap_or(-1), |signal| -signal);
    Ok((stdout, stderr, code))
}

/// What a CLI prints without its event stream, taken from the stream, so answers, usage, and
/// failures read as they do without one: Claude's and Cursor's last line is the `result`
/// envelope `--output-format json` prints; Codex's answer is its last agent message once its
/// turn completed. A stream
/// without that keeps, for the failure diagnostic, its lines that are no event, such as the CLI's
/// own error, and its `error` and `turn.failed` events: the rest, the prompt Cursor echoes as a
/// `user` event and the model's thinking and messages, can say "rate limit" or "timeout" and
/// make a failure look worth retrying.
fn streamed_output(provider: Provider, stdout: &str) -> String {
    let events = stdout
        .lines()
        .rev()
        .filter_map(|line| Some((line, serde_json::from_str::<Value>(line).ok()?)));
    let found = match provider {
        Provider::Claude | Provider::Cursor => events
            .into_iter()
            .find(|(_, event)| event["type"] == "result")
            .map(|(line, _)| line.to_string()),
        // Only a turn that completed answers: one that failed after a status message, as on a
        // rate limit, keeps its stream, so the diagnostic holds the error.
        Provider::Codex => {
            let events: Vec<(&str, Value)> = events.collect();
            let completed = events
                .iter()
                .any(|(_, event)| event["type"] == "turn.completed");
            events
                .into_iter()
                .filter(|_| completed)
                .find_map(|(_, event)| {
                    let item = &event["item"];
                    (event["type"] == "item.completed" && item["type"] == "agent_message")
                        .then(|| item["text"].as_str().map(str::to_string))
                        .flatten()
                })
        }
        Provider::Devin => None,
    };
    found.unwrap_or_else(|| {
        stdout
            .lines()
            .filter(|line| {
                serde_json::from_str::<Value>(line).map_or(true, |event| {
                    event["type"] == "error" || event["type"] == "turn.failed"
                })
            })
            .map(|line| format!("{line}\n"))
            .collect()
    })
}

/// The usage Claude's JSON envelope reports for the answered request: its integer token counts
/// (`input_tokens`, `output_tokens`, and the cache counts) and its `total_cost_usd` as
/// `cost_usd`, which Claude Code computes at API prices even under a subscription. Codex, Devin,
/// and Cursor print no usage Golem reads, so theirs is empty.
fn reported_usage(provider: Provider, stdout: &str) -> Map<String, Value> {
    if provider != Provider::Claude {
        return Map::new();
    }
    let Ok(Value::Object(envelope)) = serde_json::from_str::<Value>(stdout) else {
        return Map::new();
    };
    let mut usage: Map<String, Value> = envelope
        .get("usage")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, count)| key.ends_with("_tokens") && count.is_u64())
        .map(|(key, count)| (key.clone(), count.clone()))
        .collect();
    if let Some(cost) = envelope
        .get("total_cost_usd")
        .filter(|cost| cost.as_f64().is_some_and(|usd| usd >= 0.0))
    {
        usage.insert("cost_usd".into(), cost.clone());
    }
    usage
}

/// Writes Codex's output schema inside the confined workspace, as its strict mode takes it
/// (codex_strict_schema); removed when the call ends.
fn write_schema_file(paths: &Paths, spec: &JsonSchemaSpec) -> std::io::Result<PathBuf> {
    let file = tempfile::Builder::new()
        .prefix(".judge-output-schema-")
        .suffix(".json")
        .tempfile_in(&paths.cwd)?;
    let (mut stream, path) = file.keep().map_err(|e| e.error)?;
    stream.write_all(
        dumps(
            &super::inference::codex_strict_schema(&spec.schema),
            &PY_DUMPS,
        )
        .as_bytes(),
    )?;
    Ok(path)
}

/// A judge client over one confined local CLI (`CliJudgeClient`).
pub struct CliJudge {
    pub provider: Provider,
    pub paths: Paths,
    pub timeout: f64,
    /// The parent environment the child's essentials come from.
    pub source_env: BTreeMap<String, String>,
    pub cancel: AtomicBool,
    /// The first retry waits this long, doubling after.
    pub retry_base_delay: Duration,
    /// Where the CLI runs.
    pub runner: Arc<dyn Runner>,
}

impl CliJudge {
    pub fn new(provider: Provider) -> CliJudge {
        CliJudge::with_runner(provider, Arc::new(LocalRunner))
    }

    /// A judge whose CLI runs where `runner` runs it.
    pub fn with_runner(provider: Provider, runner: Arc<dyn Runner>) -> CliJudge {
        CliJudge {
            provider,
            paths: Paths::from_env(),
            timeout: 360.0,
            source_env: std::env::vars().collect(),
            cancel: AtomicBool::new(false),
            retry_base_delay: Duration::from_secs(5),
            runner,
        }
    }

    pub fn chat_json(
        &self,
        model: &str,
        messages: &[Message],
        schema: Option<&JsonSchemaSpec>,
        activity: Activity,
        transcript: Option<Activity>,
    ) -> Result<(Map<String, Value>, JudgeResponse), CliError> {
        let messages = match schema {
            Some(spec) => json_output_contract_messages(messages, spec),
            None => messages.to_vec(),
        };
        let join = |role: &str| {
            messages
                .iter()
                .filter(|m| m.role == role)
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        let secret_logins = self.runner.logins_by_secret();
        // Removes the call's own folder when the call ends.
        let call_root = secret_logins.then(CallRoot::new).transpose()?;
        let paths = match &call_root {
            Some(root) => Paths::under(&root.0),
            None => self.paths.clone(),
        };
        let env = prepare(&paths, self.provider, &self.source_env, secret_logins)?;
        let schema_path = match schema {
            Some(spec) if self.provider.schema_file() => Some(write_schema_file(&paths, spec)?),
            _ => None,
        };
        let call = Call {
            paths,
            secret_logins,
            model: model.into(),
            system: join("system"),
            user: join("user"),
            env,
            schema: schema.cloned(),
            schema_path,
            stream: transcript.is_some() && self.provider != Provider::Devin,
        };
        let found = match self.invoke(&call, activity, transcript) {
            Ok((mut parsed, content, raw, count)) => {
                // The nulls Codex gave for fields the schema left optional.
                if self.provider.schema_file()
                    && let Some(spec) = schema
                {
                    super::inference::drop_optional_nulls(&mut parsed, &spec.schema);
                }
                Ok((
                    parsed,
                    content,
                    raw,
                    count,
                    if schema.is_some() {
                        "json_schema"
                    } else {
                        "json_object"
                    },
                    None,
                ))
            }
            Err(CliError::SchemaUnsupported { request_count }) if schema.is_some() => {
                let plain = Call {
                    schema: None,
                    schema_path: None,
                    ..call
                };
                match self.invoke(&plain, activity, transcript) {
                    Ok((parsed, content, raw, count)) => Ok((
                        parsed,
                        content,
                        raw,
                        request_count + count,
                        "json_object_fallback",
                        Some("schema_output_unsupported"),
                    )),
                    Err(CliError::Process {
                        message,
                        provider_issue,
                        request_count: more,
                    }) => Err(CliError::Process {
                        message,
                        provider_issue,
                        request_count: request_count + more,
                    }),
                    Err(other) => Err(other),
                }
            }
            Err(other) => Err(other),
        };
        let (parsed, content, raw, count, mode, reason) = found?;
        Ok((
            parsed,
            JudgeResponse {
                content,
                model: model.into(),
                output_mode: mode,
                schema_name: schema.map(|s| s.name.clone()),
                schema_fallback_reason: reason,
                transport_request_count: count,
                raw_output_digest: raw_output_digest(&raw),
                usage: reported_usage(self.provider, &raw),
                response_diagnostics: Vec::new(),
            },
        ))
    }

    fn invoke(
        &self,
        call: &Call,
        activity: Activity,
        transcript: Option<Activity>,
    ) -> Result<(Map<String, Value>, String, String, u32), CliError> {
        let result = self.attempts(call, activity, transcript);
        if let Some(path) = &call.schema_path {
            let _ = std::fs::remove_file(path);
        }
        result
    }

    /// Runs the call's CLI, retrying transport failures. With `transcript`, each run's ATIF
    /// transcript goes to it as soon as the run ends, whatever its outcome.
    fn attempts(
        &self,
        call: &Call,
        activity: Activity,
        transcript: Option<Activity>,
    ) -> Result<(Map<String, Value>, String, String, u32), CliError> {
        let sent = call.sent(self.provider);
        let schema = call.schema.is_some();
        let output_mode = if schema { "json_schema" } else { "json_object" };
        // One transport event (`_emit_transport`); `details` follow the common fields.
        let emit = |phase: &str,
                    message: String,
                    request_attempt: u32,
                    elapsed: Duration,
                    stdout: &str,
                    stderr: &str,
                    output_sha256: String,
                    details: Map<String, Value>| {
            let mut event = Map::new();
            event.insert("phase".into(), json!(phase));
            event.insert("message".into(), json!(message));
            event.insert("model".into(), json!(call.model));
            event.insert("request_attempt".into(), json!(request_attempt));
            event.insert("max_attempts".into(), json!(MAX_CLI_RETRIES + 1));
            event.insert(
                "elapsed_seconds".into(),
                json!((elapsed.as_secs_f64() * 1000.0).round() / 1000.0),
            );
            event.insert("stdout_chars".into(), json!(stdout.chars().count()));
            event.insert("stderr_chars".into(), json!(stderr.chars().count()));
            event.insert("prompt_characters".into(), json!(sent.chars().count()));
            event.insert("output_mode".into(), json!(output_mode));
            event.insert("output_sha256".into(), json!(output_sha256));
            event.extend(details);
            activity(Value::Object(event));
        };
        let invocation_started = Instant::now();
        let mut last: Option<CliError> = None;
        for index in 0..=MAX_CLI_RETRIES {
            let started = Instant::now();
            let attempt = attempt(&call.paths, self.provider, call)?;
            let ran = self.runner.run(
                &attempt.spec(call, self.provider),
                self.timeout,
                &self.cancel,
            );
            if let Some(send) = transcript
                && let Some(atif) = self.transcript(call, &attempt, &ran)
            {
                send(atif);
            }
            finish_attempt(&attempt, call, self.provider);
            let (stdout, stderr, code) = match ran {
                // Where the CLI runs failed for a while: retried like a transport failure.
                Err(CliError::Unavailable {
                    message,
                    retry_after,
                }) => {
                    let elapsed = started.elapsed();
                    let digest = raw_output_digest(&message);
                    let mut issue = Map::new();
                    issue.insert("error_category".into(), json!("retryable_process_error"));
                    issue.insert("retry_reason".into(), json!("runner_unavailable"));
                    last = Some(CliError::Process {
                        message,
                        provider_issue: Map::new(),
                        request_count: index + 1,
                    });
                    if index < MAX_CLI_RETRIES {
                        emit(
                            "transport_retry",
                            format!(
                                "{} request failed after {:.1}s; retrying attempt {} of {}",
                                call.model,
                                elapsed.as_secs_f64(),
                                index + 2,
                                MAX_CLI_RETRIES + 1
                            ),
                            index + 2,
                            elapsed,
                            "",
                            "",
                            digest,
                            issue,
                        );
                        let backoff = self.retry_base_delay * 2u32.pow(index);
                        self.wait_before_retry(backoff.max(retry_after.unwrap_or_default()))?;
                        continue;
                    }
                    emit(
                        "transport_failed",
                        format!(
                            "{} failed after {} request attempt{}",
                            call.model,
                            index + 1,
                            if index > 0 { "s" } else { "" }
                        ),
                        index + 1,
                        invocation_started.elapsed(),
                        "",
                        "",
                        digest,
                        issue,
                    );
                    break;
                }
                other => other?,
            };
            let stdout = match call.stream {
                true => streamed_output(self.provider, &stdout),
                false => stdout,
            };
            let elapsed = started.elapsed();
            if code == 0 {
                let (parsed, content) = self.decode_output(&stdout, schema);
                if index > 0 {
                    emit(
                        "transport_recovered",
                        format!(
                            "{} recovered on request attempt {} of {}",
                            call.model,
                            index + 1,
                            MAX_CLI_RETRIES + 1
                        ),
                        index + 1,
                        invocation_started.elapsed(),
                        &stdout,
                        &stderr,
                        raw_output_digest(&stdout),
                        Map::new(),
                    );
                }
                return Ok((parsed, content, stdout, index + 1));
            }
            let diagnostic = failure_diagnostic(&stdout, &stderr, &sent);
            if schema && explicit_schema_rejection_reason(&tail(&diagnostic)).is_some() {
                return Err(CliError::SchemaUnsupported {
                    request_count: index + 1,
                });
            }
            last = Some(CliError::Process {
                message: format!(
                    "{} judge exited {code}: error_category={} process_output_sha256={}",
                    attempt.argv[0],
                    process_error_category(&diagnostic, schema),
                    raw_output_digest(&diagnostic)
                ),
                provider_issue: provider_issue(&tail(&diagnostic)),
                request_count: index + 1,
            });
            let mut issue = Map::new();
            issue.insert(
                "error_category".into(),
                json!(process_error_category(&diagnostic, schema)),
            );
            issue.insert("retry_reason".into(), json!(retry_reason(&diagnostic)));
            issue.insert("exit_code".into(), json!(code));
            issue.extend(provider_issue(&tail(&diagnostic)));
            let digest = raw_output_digest(&diagnostic);
            if index < MAX_CLI_RETRIES && is_retryable(&diagnostic) {
                emit(
                    "transport_retry",
                    format!(
                        "{} request failed after {:.1}s; retrying attempt {} of {}",
                        call.model,
                        elapsed.as_secs_f64(),
                        index + 2,
                        MAX_CLI_RETRIES + 1
                    ),
                    index + 2,
                    elapsed,
                    &stdout,
                    &stderr,
                    digest,
                    issue,
                );
                self.wait_before_retry(self.retry_base_delay * 2u32.pow(index))?;
                continue;
            }
            emit(
                "transport_failed",
                format!(
                    "{} failed after {} request attempt{}",
                    call.model,
                    index + 1,
                    if index > 0 { "s" } else { "" }
                ),
                index + 1,
                invocation_started.elapsed(),
                &stdout,
                &stderr,
                digest,
                issue,
            );
            break;
        }
        Err(last.expect("an attempt ran"))
    }

    /// One run's ATIF transcript: Devin's export, which must be read before finish_devin deletes
    /// it, or the other CLIs' event stream converted.
    fn transcript(
        &self,
        call: &Call,
        attempt: &Attempt,
        ran: &Result<(String, String, i32), CliError>,
    ) -> Option<Value> {
        if let Some((_, export)) = &attempt.devin {
            let text = std::fs::read_to_string(export).ok()?;
            return serde_json::from_str(&text).ok();
        }
        let (stdout, ..) = ran.as_ref().ok()?;
        let sent = call.sent(self.provider);
        let prompt = atif::Prompt {
            system: (self.provider == Provider::Claude).then_some(call.system.as_str()),
            user: &sent,
        };
        let trajectory = match self.provider {
            Provider::Claude => atif::from_claude_stream(&prompt, &call.model, stdout),
            Provider::Cursor => atif::from_cursor_stream(&prompt, &call.model, stdout),
            Provider::Codex => atif::from_codex_jsonl(&prompt, &call.model, stdout),
            Provider::Devin => return None,
        };
        serde_json::to_value(trajectory).ok()
    }

    fn wait_before_retry(&self, delay: Duration) -> Result<(), CliError> {
        let deadline = Instant::now() + delay;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                return Err(CliError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            std::thread::sleep((deadline - now).min(Duration::from_millis(250)));
        }
    }

    fn decode_output(&self, stdout: &str, strict: bool) -> (Map<String, Value>, String) {
        let mut content = stdout.to_string();
        if self.provider.envelope() {
            let envelope: Option<Value> = serde_json::from_str(stdout).ok();
            if strict && self.provider.structured() {
                let Some(structured) = envelope
                    .as_ref()
                    .and_then(|e| e.as_object())
                    .and_then(|e| e.get("structured_output"))
                else {
                    return (Map::new(), stdout.to_string());
                };
                let content = match structured {
                    Value::String(text) => text.clone(),
                    other => dumps(
                        other,
                        &Style {
                            sort_keys: false,
                            ensure_ascii: false,
                            indent: None,
                            compact: false,
                        },
                    ),
                };
                return (parse_exact_json_object(&content), content);
            }
            if let Some(result) = envelope
                .as_ref()
                .and_then(|e| e.as_object())
                .and_then(|e| e.get("result"))
            {
                content = py::str_of(result);
            }
        }
        if strict {
            if self.provider.fenced() {
                content = unwrap_whole_json_fence(&content);
            }
            return (parse_exact_json_object(&content), content);
        }
        (extract_json(&content), content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_codex_turn_that_failed_after_a_message_keeps_its_error() {
        let stdout = [
            serde_json::json!({"type": "item.completed",
                               "item": {"type": "agent_message", "text": "I'll read the note first."}}),
            serde_json::json!({"type": "error", "message": "stream error: rate limit reached"}),
            serde_json::json!({"type": "turn.failed", "error": {"message": "rate limit reached"}}),
        ]
        .map(|event| event.to_string())
        .join("\n");
        let output = streamed_output(Provider::Codex, &stdout);
        assert!(
            is_retryable(&failure_diagnostic(&output, "", "")),
            "{output}"
        );
        // A turn that completed answers with its last message.
        let done = format!(
            "{}\n{}",
            serde_json::json!({"type": "item.completed",
                               "item": {"type": "agent_message", "text": "{\"score\": 1}"}}),
            serde_json::json!({"type": "turn.completed"})
        );
        assert_eq!(streamed_output(Provider::Codex, &done), "{\"score\": 1}");
    }

    #[test]
    fn a_failed_stream_leaves_the_echoed_prompt_out_of_its_diagnostic() {
        // Cursor echoes the prompt as a user event; a failure with no result line keeps the stream.
        let echo = serde_json::json!({"type": "user", "message": {"content": [
            {"type": "text", "text": "Retry on a rate limit or a timeout."}]}});
        let stdout = format!("{{\"type\":\"system\",\"subtype\":\"init\"}}\n{echo}\n");
        let output = streamed_output(Provider::Cursor, &stdout);
        assert!(
            !is_retryable(&failure_diagnostic(&output, "", "")),
            "{output}"
        );
        // Nor does the model's own thinking, which can paraphrase the prompt; a line that isn't
        // an event, such as the CLI's own error, stays.
        let thinking =
            serde_json::json!({"type": "thinking", "text": "about 500 lines of timeout handling"});
        let stdout = format!("{thinking}\nError: usage limit reached\n");
        assert_eq!(
            streamed_output(Provider::Cursor, &stdout),
            "Error: usage limit reached\n"
        );
    }

    #[test]
    fn claudes_envelope_reports_its_token_counts_and_cost_and_the_other_clis_none() {
        let envelope = r#"{"type": "result", "structured_output": {"score": 1},
            "total_cost_usd": 0.0123,
            "usage": {"input_tokens": 12, "cache_creation_input_tokens": 300,
                      "cache_read_input_tokens": 40, "output_tokens": 56,
                      "server_tool_use": {"web_search_requests": 0}, "service_tier": "standard"}}"#;
        assert_eq!(
            Value::Object(reported_usage(Provider::Claude, envelope)),
            json!({"input_tokens": 12, "cache_creation_input_tokens": 300,
                   "cache_read_input_tokens": 40, "output_tokens": 56, "cost_usd": 0.0123})
        );
        assert!(reported_usage(Provider::Claude, r#"{"structured_output": {}}"#).is_empty());
        assert!(reported_usage(Provider::Claude, "not json").is_empty());
        assert!(reported_usage(Provider::Codex, envelope).is_empty());
        assert!(reported_usage(Provider::Devin, envelope).is_empty());
        assert!(reported_usage(Provider::Cursor, envelope).is_empty());
    }

    #[test]
    fn cursors_answer_is_its_envelopes_result_text_with_any_fence_around_it_dropped() {
        let judge = CliJudge::new(Provider::Cursor);
        let stdout = json!({
            "type": "result", "subtype": "success", "is_error": false, "session_id": "s-1",
            "result": "```json\n{\"score\": 1, \"reason\": \"ok\"}\n```",
        })
        .to_string();
        let (strict, content) = judge.decode_output(&stdout, true);
        assert_eq!(Value::Object(strict), json!({"score": 1, "reason": "ok"}));
        assert_eq!(content, "{\"score\": 1, \"reason\": \"ok\"}");
        let (loose, _) = judge.decode_output(&stdout, false);
        assert_eq!(loose["score"], 1);
        // Without an envelope, the whole output is the answer.
        let (bare, _) = judge.decode_output("{\"score\": 0}", true);
        assert_eq!(bare["score"], 0);
    }

    #[test]
    fn cursors_judge_settings_keep_the_users_but_deny_every_tool() {
        let user = json!({"version": 1, "authInfo": {"email": "a@b.c"},
                          "permissions": {"allow": ["Shell(*)"], "deny": []}});
        let config = cursor_judge_config(&user);
        assert_eq!(config["authInfo"], user["authInfo"]);
        assert_eq!(
            config["permissions"],
            json!({"allow": [], "deny": ["Shell(*)", "Read(**)", "Write(**)"]})
        );
        assert_eq!(cursor_judge_config(&Value::Null)["version"], 1);
    }
}
