//! Provider plumbing that tool-using calls on a provider (`remote_machine`, `vm`) still use:
//! running a command in an environment to its end, its timeout, or a cancel, and reading files
//! there back only through a redaction that removes the login. Draft and judge calls on a
//! provider run through eevee (`placement::Placement::for_calls`), which holds its own copy of
//! both; this module goes when tool-using calls move to eevee too.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eevee_sandbox::client::Provider as ExecutionProvider;
use eevee_sandbox::error::{Error, ErrorKind};
use eevee_sandbox::types::{EnvironmentId, ExecRequest, Stream};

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
/// How much of a provider's error message a call's error keeps.
pub(crate) const MESSAGE_LIMIT: usize = 300;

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
        (Some((_, false)), _) => Ok(Ended::TimedOut { stderr }),
        (None, Ok(code)) => Ok(Ended::Exited {
            stdout,
            stderr,
            code,
        }),
        (None, Err(e)) if e.kind == ErrorKind::CommandTimeout => Ok(Ended::TimedOut { stderr }),
        (None, Err(e)) => Err(failed("run", e)),
    }
}
