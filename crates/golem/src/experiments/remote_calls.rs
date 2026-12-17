//! Draft and judge calls on an execution provider: a [`Runner`] that runs each CLI call in an
//! environment of its own instead of on the Mac.
//!
//! ```text
//! first call of the CLI: create the warm environment from calls_image, with only the CLI's hosts
//!                        and its login as a secret; snapshot it; delete it
//! each call:             create from that snapshot; put the call's folder at the same path;
//!                        exec the same command line, which first writes the login from the
//!                        secret; get each file the caller reads back (Devin's export); delete,
//!                        whether the call succeeded, failed, timed out, or was cancelled
//! the runner dropped:    delete the snapshot
//! ```
//!
//! The answer parsing and transcript conversion stay on the Mac (`golem_eval::judges::cli`).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use execution_provider::client::Provider as ExecutionProvider;
use execution_provider::error::{Error, ErrorKind};
use execution_provider::types::{
    CreateRequest, EnvironmentDefinition, EnvironmentId, ExecRequest, Network, Resources,
    SnapshotId, Stream,
};
use golem_eval::judges::cli::{AttemptSpec, CliError, Provider, Runner, timed_out_stderr};
use serde_json::Map;

use super::placement::{Kind, Placement};

/// The folder commands start in, and the one a snapshot captures.
const WORKDIR: &str = "/workspace";
/// What one call's environment may use.
const CPU: &str = "1";
const MEMORY: &str = "2Gi";
/// How much longer than its call's timeout a call's environment may live, so a crashed daemon's
/// environment ends soon after its call would have.
pub(crate) const CALL_GRACE_SECONDS: u64 = 5 * 60;
/// How long a warm environment may live: an experiment's time limit plus 30 minutes, capped at a
/// day. Golem's experiments have no time limit, so the cap applies; a warm environment lives only
/// until its snapshot, unless the daemon dies first.
pub(crate) const WARM_LIFETIME_SECONDS: u64 = 24 * 60 * 60;
/// How long past a command's timeout the provider may take to stop it before Golem cancels it
/// itself: the contract's 20 seconds, with room to spare.
const STOP_GRACE: Duration = Duration::from_secs(60);
/// How long a cancelled command's answer may take before Golem stops waiting for it: the
/// contract's 20 seconds, with room to spare.
const CANCEL_GRACE: Duration = Duration::from_secs(30);
/// How often a running command checks for a cancel.
const POLL: Duration = Duration::from_millis(50);
/// How much of a provider's error message a call's error keeps.
pub(crate) const MESSAGE_LIMIT: usize = 300;

/// The labels every environment of `experiment`'s `kind` of call carries: Golem's owner tag for
/// its run database, the product, the experiment, the kind, and the config's job name for it.
pub fn labels(experiment: &str, kind: Kind) -> BTreeMap<String, String> {
    let kind_name = match kind {
        Kind::Draft => "draft",
        Kind::Judge => "judge",
        Kind::Tool => "tool",
    };
    BTreeMap::from([
        ("owner".into(), crate::smol::machine::owner().to_string()),
        ("product".into(), "golem".into()),
        ("experiment".into(), experiment.to_string()),
        ("kind".into(), kind_name.to_string()),
        ("job".into(), kind.config_key().to_string()),
    ])
}

/// The hosts `cli`'s environments may reach: its API's, and for Devin each server the Mac's
/// stored login names, as tool-using calls allow (`vm::allowed_hosts`).
fn hosts(cli: Provider) -> Vec<String> {
    let own: &[&str] = match cli {
        Provider::Claude => &["api.anthropic.com"],
        Provider::Codex => &["api.openai.com", "chatgpt.com"],
        Provider::Devin => &super::vm::DEVIN_HOSTS,
        Provider::Cursor => &["api2.cursor.sh", "api2direct.cursor.sh"],
    };
    let login = match cli {
        Provider::Devin => {
            std::fs::read_to_string(crate::state::home().join(super::vm::DEVIN_LOGIN))
                .unwrap_or_default()
        }
        _ => String::new(),
    };
    super::vm::allowed_hosts(own, &login)
}

/// The provider secret holding `cli`'s login.
fn secret(cli: Provider) -> &'static str {
    match cli {
        Provider::Claude => "CLAUDE_CODE_OAUTH_TOKEN",
        Provider::Codex => "CODEX_AUTH_JSON",
        Provider::Devin => "DEVIN_CREDS",
        Provider::Cursor => "CURSOR_API_KEY",
    }
}

pub(crate) fn random_hex() -> String {
    let mut bytes = [0u8; 8];
    crate::db::getrandom(&mut bytes);
    hex::encode(bytes)
}

/// Runs one CLI's calls for one kind of call on a provider.
pub struct ProviderRunner {
    provider: Arc<ExecutionProvider>,
    /// The provider's name in the config, for errors.
    name: String,
    image: String,
    cli: Provider,
    labels: BTreeMap<String, String>,
    /// The warm environment's snapshot, once made. The lock is held while it is made, so calls
    /// starting together make it once.
    warm: Mutex<Option<SnapshotId>>,
}

/// An environment, deleted when dropped.
pub(crate) struct Environment<'a> {
    pub provider: &'a ExecutionProvider,
    pub id: EnvironmentId,
}

impl Drop for Environment<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.provider.delete(&self.id) {
            eprintln!("golem: environment {} wasn't deleted: {error}", self.id.0);
        }
    }
}

impl ProviderRunner {
    pub fn new(
        placement: &Placement,
        provider: Provider,
        labels: BTreeMap<String, String>,
    ) -> ProviderRunner {
        ProviderRunner {
            provider: placement.provider.clone(),
            name: placement.name.clone(),
            image: placement.image.clone(),
            cli: provider,
            labels,
            warm: Mutex::new(None),
        }
    }

    /// A create request for one of this CLI's environments, living `lifetime` seconds at most.
    fn request(&self, lifetime: u64, from_snapshot: Option<SnapshotId>) -> CreateRequest {
        let most = self.provider.capabilities().max_lifetime_seconds;
        CreateRequest {
            definition: EnvironmentDefinition {
                image: self.image.clone(),
                install: None,
                workdir: WORKDIR.into(),
                resources: Resources {
                    cpu: CPU.into(),
                    memory: MEMORY.into(),
                },
                lifetime_seconds: lifetime.clamp(1, most.max(1)),
                network: Network::Allow {
                    hosts: hosts(self.cli),
                },
                secrets: vec![secret(self.cli).into()],
                services: None,
            },
            labels: self.labels.clone(),
            idempotency_key: format!("golem-{}", random_hex()),
            from_snapshot,
        }
    }

    /// The warm environment's snapshot, made on first use.
    fn warm(&self) -> Result<SnapshotId, CliError> {
        let mut warm = self.warm.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(snapshot) = &*warm {
            return Ok(snapshot.clone());
        }
        let id = self
            .provider
            .create(&self.request(WARM_LIFETIME_SECONDS, None))
            .map_err(|e| self.failure("create its warm environment", e))?;
        let environment = Environment {
            provider: &self.provider,
            id,
        };
        let snapshot = self
            .provider
            .snapshot(&environment.id)
            .map_err(|e| self.failure("snapshot its warm environment", e))?;
        drop(environment);
        *warm = Some(snapshot.clone());
        Ok(snapshot)
    }

    /// A provider's error as the call's. `no_response` and `quota` pass: they are
    /// `CliError::Unavailable`, which the judge retries with its backoff, waiting at least the
    /// provider's `retry_after_seconds`, as it retries a CLI's transport failure; a dead provider
    /// answers each retry with `no_response` at once. The rest, such as `auth` and `invalid`,
    /// fail the call at once.
    fn failure(&self, doing: &str, error: Error) -> CliError {
        let retryable = matches!(error.kind, ErrorKind::NoResponse | ErrorKind::Quota);
        let category = match retryable {
            true => "retryable_process_error",
            false => "process_error",
        };
        let first_line = error.message.lines().next().unwrap_or_default();
        let message: String = first_line.chars().take(MESSAGE_LIMIT).collect();
        let message = format!(
            "{} judge couldn't {doing} on provider {}: error_category={category} \
             provider_error={}: {message}",
            self.cli.name(),
            self.name,
            error.kind
        );
        match retryable {
            true => CliError::Unavailable {
                message,
                retry_after: error.retry_after_seconds.map(Duration::from_secs),
            },
            false => CliError::Process {
                message,
                provider_issue: Map::new(),
                request_count: 1,
            },
        }
    }

    /// Runs the command in environment `id` to its end, its timeout, or a cancel.
    fn exec(
        &self,
        id: &EnvironmentId,
        spec: &AttemptSpec,
        timeout: f64,
        cancel: &AtomicBool,
    ) -> Result<(String, String, i32), CliError> {
        let stdin = !spec.stdin.is_empty();
        // `placements` refuses a provider without stdin for these calls; this guards the call
        // all the same.
        if stdin && !self.provider.capabilities().stdin {
            return Err(self.failure(
                "pass the prompt on stdin",
                Error {
                    kind: ErrorKind::Unsupported,
                    message: "the provider offers no stdin".into(),
                    retry_after_seconds: None,
                },
            ));
        }
        let request = ExecRequest {
            argv: spec.argv.clone(),
            cwd: Some(spec.cwd.display().to_string()),
            env: spec.env.clone(),
            timeout_seconds: (timeout.ceil() as u64).max(1),
            stdin,
        };
        let cancelled = || cancel.load(Ordering::SeqCst);
        match run_command(
            &self.provider,
            id,
            &request,
            spec.stdin.as_bytes(),
            &cancelled,
        ) {
            Ok(Ended::Exited {
                stdout,
                stderr,
                code,
            }) => Ok((stdout, stderr, code)),
            Ok(Ended::TimedOut { stdout, stderr }) => {
                Ok((stdout, timed_out_stderr(&stderr, timeout), -9))
            }
            Ok(Ended::Cancelled) => Err(CliError::Cancelled),
            Err(Failed { doing, error }) => Err(self.failure(&format!("{doing} the CLI"), error)),
        }
    }

    /// Brings `output` back from environment `id` to the same path on the Mac; nothing there
    /// leaves it missing, as a CLI that never wrote it would locally.
    fn fetch(&self, id: &EnvironmentId, output: &Path) -> Result<(), CliError> {
        let tar = match self.provider.get(id, &output.display().to_string()) {
            Ok(tar) => tar,
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(self.failure("bring the transcript back", e)),
        };
        let mut archive = tar::Archive::new(tar.as_slice());
        for entry in archive.entries()? {
            let mut entry = entry?;
            if entry.header().entry_type().is_file() {
                let mut content = Vec::new();
                entry.read_to_end(&mut content)?;
                std::fs::write(output, content)?;
                break;
            }
        }
        Ok(())
    }
}

/// How a command on a provider ended.
pub(crate) enum Ended {
    Exited {
        stdout: String,
        stderr: String,
        code: i32,
    },
    /// It reached its timeout and was stopped.
    TimedOut {
        stdout: String,
        stderr: String,
    },
    Cancelled,
}

/// Why a command on a provider has no end: what Golem was doing (`start`, `send the prompt to`,
/// `stop`, or `run`) and the provider's error.
pub(crate) struct Failed {
    pub doing: &'static str,
    pub error: Error,
}

/// Runs `request` in environment `id` to its end, its timeout, or a cancel, which `cancelled`
/// reports and is polled every 50 ms; `stdin` is written and closed first when the request asks
/// for stdin. If the provider overruns the timeout by a minute, Golem cancels the command itself;
/// if a cancel goes unanswered for 30 seconds, Golem stops waiting.
pub(crate) fn run_command(
    provider: &ExecutionProvider,
    id: &EnvironmentId,
    request: &ExecRequest,
    stdin: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Result<Ended, Failed> {
    let failed = |doing, error| Failed { doing, error };
    let running = Arc::new(
        provider
            .start(id, request)
            .map_err(|e| failed("start", e))?,
    );
    if request.stdin {
        running
            .write(stdin)
            .and_then(|()| running.close_stdin())
            .map_err(|e| failed("send the prompt to", e))?;
    }
    let reader = std::thread::spawn({
        let running = running.clone();
        move || {
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            while let Some((stream, data)) = running.next() {
                match stream {
                    Stream::Stdout => stdout.extend(data),
                    Stream::Stderr => stderr.extend(data),
                }
            }
            (stdout, stderr)
        }
    });
    let overdue = Instant::now() + Duration::from_secs(request.timeout_seconds) + STOP_GRACE;
    let mut stopped: Option<(Instant, bool)> = None;
    while !reader.is_finished() {
        match stopped {
            None if cancelled() => {
                let _ = running.cancel();
                stopped = Some((Instant::now(), true));
            }
            None if Instant::now() > overdue => {
                let _ = running.cancel();
                stopped = Some((Instant::now(), false));
            }
            Some((at, by_user)) if at.elapsed() > CANCEL_GRACE => {
                // The provider doesn't answer; its reader ends when the provider does.
                return match by_user {
                    true => Ok(Ended::Cancelled),
                    false => Err(failed(
                        "stop",
                        Error {
                            kind: ErrorKind::NoResponse,
                            message: format!(
                                "the provider didn't stop the command within {} seconds of its \
                                 timeout",
                                (STOP_GRACE + CANCEL_GRACE).as_secs()
                            ),
                            retry_after_seconds: None,
                        },
                    )),
                };
            }
            _ => {}
        }
        std::thread::sleep(POLL);
    }
    let (stdout, stderr) = reader.join().unwrap_or_default();
    let (stdout, stderr) = (
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    );
    let ended = match Arc::try_unwrap(running) {
        Ok(running) => running.wait(),
        Err(_) => unreachable!("the reader, which held the other reference, has ended"),
    };
    match (stopped, ended) {
        (Some((_, true)), _) => Ok(Ended::Cancelled),
        (Some((_, false)), _) => Ok(Ended::TimedOut { stdout, stderr }),
        (None, Ok(code)) => Ok(Ended::Exited {
            stdout,
            stderr,
            code,
        }),
        (None, Err(e)) if e.kind == ErrorKind::CommandTimeout => {
            Ok(Ended::TimedOut { stdout, stderr })
        }
        (None, Err(e)) => Err(failed("run", e)),
    }
}

/// A tar of `root`'s contents, keeping each file's mode, without following symlinks.
fn pack(root: &Path) -> std::io::Result<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    builder.follow_symlinks(false);
    builder.append_dir_all(".", root)?;
    builder.into_inner()
}

impl Runner for ProviderRunner {
    fn run(
        &self,
        spec: &AttemptSpec,
        timeout: f64,
        cancel: &AtomicBool,
    ) -> Result<(String, String, i32), CliError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(CliError::Cancelled);
        }
        let snapshot = self.warm()?;
        if cancel.load(Ordering::SeqCst) {
            return Err(CliError::Cancelled);
        }
        let lifetime = (timeout.max(0.0).ceil() as u64).saturating_add(CALL_GRACE_SECONDS);
        let id = self
            .provider
            .create(&self.request(lifetime, Some(snapshot)))
            .map_err(|e| self.failure("create the call's environment", e))?;
        let environment = Environment {
            provider: &self.provider,
            id,
        };
        let tar = pack(&spec.root)?;
        self.provider
            .put(&environment.id, &spec.root.display().to_string(), &tar)
            .map_err(|e| self.failure("send the call's files", e))?;
        let ran = self.exec(&environment.id, spec, timeout, cancel)?;
        for output in &spec.outputs {
            self.fetch(&environment.id, output)?;
        }
        Ok(ran)
    }

    fn logins_by_secret(&self) -> bool {
        true
    }
}

impl Drop for ProviderRunner {
    fn drop(&mut self) {
        let warm = self.warm.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(snapshot) = warm.take()
            && let Err(error) = self.provider.delete_snapshot(&snapshot)
        {
            eprintln!("golem: snapshot {} wasn't deleted: {error}", snapshot.0);
        }
    }
}
