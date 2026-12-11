//! Black-box test harness: a state folder and a run database in a temporary folder, and the
//! built binary run against them (ported from `tests/plugin/fixtures.py`).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rusqlite::Connection;
use serde_json::Value;

/// The run database's schema from before Golem was only hill climbing: its retired runs tables
/// at version 12, which existing databases still have.
pub const SCHEMA_V12: &str = include_str!("../fixtures/schema-v12.sql");

pub struct Plugin {
    pub folder: tempfile::TempDir,
}

pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Ran {
    pub fn json(&self) -> Value {
        assert_eq!(self.code, 0, "stderr: {}", self.err);
        serde_json::from_str(&self.out).expect("the action prints JSON")
    }

    /// The fingerprint on `--print`'s last line.
    pub fn fingerprint(&self) -> String {
        assert_eq!(self.code, 0, "stderr: {}", self.err);
        let last = self.out.trim().lines().last().unwrap();
        let found = last
            .strip_prefix("fingerprint: ")
            .expect("a fingerprint line");
        assert_eq!(found.len(), 64);
        found.to_string()
    }
}

impl Plugin {
    /// An empty state folder and a run database as an earlier Golem left it, with the retired
    /// runs tables and no rows.
    pub fn new() -> Plugin {
        let plugin = Plugin::bare();
        let connection = Connection::open(plugin.db()).unwrap();
        connection.execute_batch(SCHEMA_V12).unwrap();
        plugin
    }

    /// An empty state folder and no run database yet.
    pub fn bare() -> Plugin {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("home")).unwrap();
        Plugin { folder }
    }

    pub fn db(&self) -> PathBuf {
        self.folder.path().join("runs.db")
    }

    pub fn state(&self) -> PathBuf {
        self.folder.path().join("state").join("golem")
    }

    pub fn write_state(&self, name: &str, value: &Value) {
        std::fs::create_dir_all(self.state()).unwrap();
        std::fs::write(self.state().join(name), value.to_string()).unwrap();
    }

    pub fn run(&self, args: &[&str]) -> Ran {
        self.run_with(args, &[])
    }

    /// `run` with more environment variables.
    pub fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Ran {
        let output: Output = self.command(args, env).output().unwrap();
        ran(output)
    }

    /// `run_with`, with `input` on stdin.
    pub fn run_input(&self, args: &[&str], env: &[(&str, &str)], input: &str) -> Ran {
        use std::io::Write;
        let mut child = self
            .command(args, env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        ran(child.wait_with_output().unwrap())
    }

    /// The binary with the test's state folder, home, and run database, not started yet.
    pub fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_golem"));
        command
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.folder.path().join("home"))
            .env("XDG_STATE_HOME", self.folder.path().join("state"))
            .env("GOLEM_RUN_DB", self.db())
            .env("TZ", "UTC")
            .envs(env.iter().copied())
            .stdin(std::process::Stdio::null());
        command
    }

    pub fn sql(&self, statement: &str) {
        Connection::open(self.db())
            .unwrap()
            .execute_batch(statement)
            .unwrap();
    }
}

pub fn ran(output: Output) -> Ran {
    Ran {
        code: output.status.code().unwrap_or(-1),
        out: String::from_utf8(output.stdout).unwrap(),
        err: String::from_utf8(output.stderr).unwrap(),
    }
}

/// Writes executable shell scripts into `<folder>/bin` and returns a PATH that finds them first.
pub fn fake_bin(folder: &Path, scripts: &[(&str, &str)]) -> String {
    let bin = folder.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, text) in scripts {
        write_executable(&bin.join(name), text);
    }
    format!("{}:/usr/bin:/bin", bin.display())
}

/// Writes `text` to `path` as an executable a test then runs, through [`install_executable`].
pub fn write_executable(path: &Path, text: &str) {
    let source = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(source.path(), text).unwrap();
    install_executable(source.path(), path);
}

/// Copies `source` to `path` as an executable a test then runs. `install`, a child process,
/// writes the copy, so this process never holds `path` open for writing. A child that another
/// test thread forks while this process held it open would keep it open until that child execs,
/// and running `path` meanwhile fails with "Text file busy" (ETXTBSY) on Linux.
pub fn install_executable(source: &Path, path: &Path) {
    let installed = Command::new("install")
        .args(["-m", "755"])
        .arg(source)
        .arg(path)
        .status()
        .unwrap();
    assert!(installed.success());
}
