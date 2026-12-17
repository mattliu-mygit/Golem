//! Draft and judge calls on an execution provider: a [`Runner`] that runs each CLI call in an
//! environment of its own instead of on the Mac.
//!
//! ```text
//! each call: create an environment from calls_image, reaching only the CLI's hosts, with its
//!            login as a secret; put the call's folder at the same path; exec the same command
//!            line, which first writes the login from the secret; read each file the caller reads
//!            back (Devin's export) through a command there that prints it without the login;
//!            delete it, whether the call succeeded, failed, timed out, or was cancelled
//! ```
//!
//! The answer parsing and transcript conversion stay on the Mac (`golem_eval::judges::cli`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use execution_provider::client::Provider as ExecutionProvider;
use execution_provider::error::{Error, ErrorKind};
use execution_provider::types::{
    CreateRequest, EnvironmentDefinition, EnvironmentId, ExecRequest, Network, Resources, Stream,
};
use golem_eval::judges::cli::{AttemptSpec, CliError, Provider, Runner, timed_out_stderr};
use serde_json::Map;

use super::placement::{Kind, Placement};

/// The folder commands start in.
const WORKDIR: &str = "/workspace";
/// What one call's environment may use.
const CPU: &str = "1";
const MEMORY: &str = "2Gi";
/// How much longer than its call's timeout a call's environment may live, so a crashed daemon's
/// environment ends soon after its call would have.
pub(crate) const CALL_GRACE_SECONDS: u64 = 5 * 60;
/// How long past a command's timeout the provider may take to stop it before Golem cancels it
/// itself: the contract's 20 seconds, with room to spare.
const STOP_GRACE: Duration = Duration::from_secs(60);
/// How long a cancelled command's answer may take before Golem stops waiting for it: the
/// contract's 20 seconds, with room to spare.
const CANCEL_GRACE: Duration = Duration::from_secs(30);
/// How often a running command checks for a cancel.
const POLL: Duration = Duration::from_millis(50);
/// How long the redaction of a call's output may run.
const REDACT_TIMEOUT_SECONDS: u64 = 60;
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

fn random_hex() -> String {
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
}

/// An environment, deleted when dropped.
struct Environment<'a> {
    provider: &'a ExecutionProvider,
    id: EnvironmentId,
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
        }
    }

    /// A create request for one of this CLI's environments, living `lifetime` seconds at most.
    fn request(&self, lifetime: u64) -> CreateRequest {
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
            from_snapshot: None,
        }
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

    /// Brings the files the call reads back (Devin's export) from environment `id` to the same
    /// paths on the Mac, without the CLI's login: REDACT_SCRIPT reads them in the environment
    /// and prints them redacted, so the login never leaves it and nothing is fetched by `get`. A
    /// missing file stays missing, as a CLI that never wrote it would leave it locally. A failure
    /// fails the call, and writes nothing.
    fn bring_back(
        &self,
        id: &EnvironmentId,
        spec: &AttemptSpec,
        cancel: &AtomicBool,
    ) -> Result<(), CliError> {
        let outputs: Vec<String> = spec
            .outputs
            .iter()
            .map(|output| output.display().to_string())
            .collect();
        let outputs: Vec<&str> = outputs.iter().map(String::as_str).collect();
        let login_file = match self.cli {
            Provider::Devin => super::vm::DEVIN_LOGIN,
            _ => "",
        };
        let request = ExecRequest {
            argv: redact_command(secret(self.cli), login_file, &outputs),
            cwd: Some("/".into()),
            env: spec.env.clone(),
            timeout_seconds: REDACT_TIMEOUT_SECONDS,
            stdin: false,
        };
        let cancelled = || cancel.load(Ordering::SeqCst);
        let unredacted = |message: String| {
            self.failure(
                "bring the CLI's output back without its login",
                Error {
                    kind: ErrorKind::Provider,
                    message,
                    retry_after_seconds: None,
                },
            )
        };
        let stdout = match run_command(&self.provider, id, &request, &[], &cancelled) {
            Ok(Ended::Exited {
                code: 0, stdout, ..
            }) => stdout,
            Ok(Ended::Exited { code, .. }) => {
                return Err(unredacted(format!("the redaction exited {code}")));
            }
            Ok(Ended::TimedOut { .. }) => {
                return Err(unredacted(format!(
                    "the redaction ran past {REDACT_TIMEOUT_SECONDS} seconds"
                )));
            }
            Ok(Ended::Cancelled) => return Err(CliError::Cancelled),
            Err(Failed { doing, error }) => {
                return Err(self.failure(&format!("{doing} the redaction of its login"), error));
            }
        };
        let files = redacted_files(&stdout, spec.outputs.len()).map_err(unredacted)?;
        for (output, file) in spec.outputs.iter().zip(files) {
            if let Some(content) = file {
                std::fs::write(output, content)?;
            }
        }
        Ok(())
    }
}

/// Reads files in an environment and prints them without the login the environment was given,
/// so Golem gets them only from its output and never `get`s them. Run from `/` as
/// `perl -e REDACT_SCRIPT -- <secret> <login file> <files>`: `<secret>` names the environment
/// variable holding the login (the provider's secret, which reaches every command), `<login
/// file>` is where the login was written under `$HOME` (empty for none), read now in case the
/// CLI refreshed it, and each file is a path relative to `/`.
///
/// What it replaces: each login's whole text, and the value of each of its lines whose key names
/// a key, token, secret, or password, at least 8 characters, as written and as a JSON string
/// escapes it, longest first, with `[redacted]`, as Golem's own redaction does. Each file is
/// opened once without following a link and must then be a plain file; its contents are read
/// once and redacted in memory, so nothing that writes the file afterwards, such as a child the
/// CLI left running, changes what Golem gets. It prints one line per file, in order: `missing`,
/// or `file <base64 of the redacted contents>` (`redacted_files` reads them), all at the end.
/// Anything else at a path, such as a link, a folder, or a file it can't read, makes it exit 1
/// having printed nothing. The values reach it only through its environment and the login file;
/// it never prints one, and writes nothing to stderr.
pub(crate) const REDACT_SCRIPT: &str = r#"use strict;
use Fcntl qw(O_RDONLY O_NOFOLLOW O_NONBLOCK);
use Errno qw(ENOENT);
my ($name, $login, @files) = @ARGV;
my @texts = grep { defined && length } ($ENV{$name});
if (length $login && open(my $fh, "<", "$ENV{HOME}/$login")) { local $/; push @texts, scalar <$fh>; }
my %found;
for my $text (@texts) {
  (my $whole = $text) =~ s/^\s+|\s+$//g;
  $found{$whole} = 1 if length($whole) >= 8;
  for my $line (split /\n/, $text) {
    my ($key, $value) = split /=/, $line, 2;
    next unless defined $value && lc($key) =~ /key|token|secret|password/;
    $value =~ s/^\s+|\s+$//g;
    $value =~ s/^["']+|["']+$//g;
    $found{$value} = 1 if length($value) >= 8;
  }
}
my @secrets;
for my $secret (keys %found) {
  push @secrets, $secret;
  (my $json = $secret) =~ s/(["\\])/\\$1/g;
  $json =~ s/\n/\\n/g; $json =~ s/\r/\\r/g; $json =~ s/\t/\\t/g;
  $json =~ s/([\x00-\x1f])/sprintf("\\u%04x", ord($1))/ge;
  push @secrets, $json;
}
@secrets = sort { length($b) <=> length($a) } @secrets;
sub base64 {
  my $encoded = pack("u", $_[0]);
  $encoded =~ s/^.//mg;
  $encoded =~ tr/\n//d;
  $encoded =~ tr|` -_|AA-Za-z0-9+/|;
  my $padding = (3 - length($_[0]) % 3) % 3;
  $encoded =~ s/.{$padding}$/"=" x $padding/e if $padding;
  return $encoded;
}
my $out = "";
for my $file (@files) {
  my $in;
  if (!sysopen($in, $file, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)) {
    exit 1 unless $! == ENOENT;
    $out .= "missing\n";
    next;
  }
  exit 1 unless -f $in;
  binmode $in;
  my $content = do { local $/; <$in> };
  exit 1 unless defined $content;
  close $in;
  for my $secret (@secrets) { $content =~ s/\Q$secret\E/[redacted]/g; }
  $out .= "file " . base64($content) . "\n";
}
binmode STDOUT;
print $out;
"#;

/// The command line that runs REDACT_SCRIPT from `/` on `files` (absolute paths in the
/// environment), for the login in the secret `secret`, also written at `$HOME/<login_file>`.
pub(crate) fn redact_command(secret: &str, login_file: &str, files: &[&str]) -> Vec<String> {
    let mut command: Vec<String> = ["perl", "-e", REDACT_SCRIPT, "--", secret, login_file]
        .into_iter()
        .map(String::from)
        .collect();
    command.extend(
        files
            .iter()
            .map(|file| file.trim_start_matches('/').to_string()),
    );
    command
}

/// What REDACT_SCRIPT printed for `count` files: each file's redacted contents, or `None` when
/// it was missing.
pub(crate) fn redacted_files(stdout: &str, count: usize) -> Result<Vec<Option<Vec<u8>>>, String> {
    use base64::Engine;
    let files: Vec<Option<Vec<u8>>> = stdout
        .lines()
        .map(|line| match line {
            "missing" => Ok(None),
            _ => line
                .strip_prefix("file ")
                .and_then(|encoded| {
                    base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .ok()
                })
                .map(Some)
                .ok_or_else(|| "the redaction printed something unexpected".to_string()),
        })
        .collect::<Result<_, _>>()?;
    match files.len() == count {
        true => Ok(files),
        false => Err(format!(
            "the redaction reported {} of {count} files",
            files.len()
        )),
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
        let lifetime = (timeout.max(0.0).ceil() as u64).saturating_add(CALL_GRACE_SECONDS);
        let id = self
            .provider
            .create(&self.request(lifetime))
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
        if !spec.outputs.is_empty() {
            self.bring_back(&environment.id, spec, cancel)?;
        }
        Ok(ran)
    }

    fn logins_by_secret(&self) -> bool {
        true
    }
}
