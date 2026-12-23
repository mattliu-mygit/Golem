//! Host commands the Smol CLI runs: output captured, and a deadline after which the command and
//! everything it started are stopped (`eevee_os::process::run`). A machine's VM process starts a
//! session of its own and outlives the CLI command that started it, so stopping what is left of
//! the command's tree never stops a machine.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use eevee_os::process::{Limits, RunError};

/// The most of each of a command's stdout and stderr kept: far more than a listing or a version
/// prints.
const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;

/// A finished command: its exit code (None when a signal ended it) and output.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `argv` in `cwd`, with exactly `env` when given (else the parent's environment), and
/// waits up to `timeout`; a command still running then is stopped, with what it started, and
/// reported as timed out.
pub fn run(
    argv: &[&str],
    cwd: Option<&Path>,
    env: Option<&[(&str, String)]>,
    timeout: Duration,
) -> Result<Output, String> {
    let mut command = Command::new(argv[0]);
    command.args(&argv[1..]);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    if let Some(env) = env {
        command.env_clear();
        for (name, value) in env {
            command.env(name, value);
        }
    }
    let limits = Limits {
        limit: Some(timeout),
        stop: None,
    };
    match eevee_os::process::run(&mut command, None, OUTPUT_LIMIT, limits) {
        Ok(ran) => Ok(Output {
            code: ran.status.code(),
            stdout: String::from_utf8_lossy(&ran.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&ran.stderr).into_owned(),
        }),
        Err(RunError::TimedOut | RunError::Stopped) => Err(format!(
            "Command '{}' timed out after {} seconds",
            argv[0],
            timeout.as_secs()
        )),
        Err(RunError::Spawn(error) | RunError::Output(error)) => Err(error.to_string()),
    }
}

/// `" ".join(text.split())[:500]`: a one-line excerpt of a command's error output.
pub fn excerpt(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(500)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn captures_output_and_kills_at_the_deadline() {
        let done = run(
            &["sh", "-c", "echo out; echo err >&2; exit 3"],
            None,
            None,
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(
            (done.code, done.stdout.as_str(), done.stderr.as_str()),
            (Some(3), "out\n", "err\n")
        );
        let env = [("ONLY", "1".to_string())];
        let done = run(&["/usr/bin/env"], None, Some(&env), Duration::from_secs(30)).unwrap();
        assert_eq!(done.stdout, "ONLY=1\n");
        let started = Instant::now();
        assert!(
            run(&["sleep", "30"], None, None, Duration::from_millis(200))
                .unwrap_err()
                .contains("timed out")
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_timeout_stops_what_the_command_started_too() {
        let folder = tempfile::tempdir().unwrap();
        let pid_file = folder.path().join("grandchild");
        let script = "sleep 30 & echo $! >\"$1\"; wait";
        let started = Instant::now();
        let ran = run(
            &["/bin/sh", "-c", script, "sh", pid_file.to_str().unwrap()],
            None,
            None,
            Duration::from_millis(500),
        );
        assert!(ran.unwrap_err().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(10));
        let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 only checks whether the process exists.
        let alive = || unsafe { libc::kill(pid, 0) } == 0;
        let until = Instant::now() + Duration::from_secs(2);
        while alive() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let left = alive();
        if left {
            // SAFETY: the grandchild this test started, which outlived the timeout.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(!left, "the grandchild {pid} outlived the command's timeout");
    }
}
