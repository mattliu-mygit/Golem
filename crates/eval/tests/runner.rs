//! The `Runner` seam: a judge call's CLI run goes to the runner the judge was given, with the
//! same command line the local runner runs, and a runner that signs CLIs in from provider secrets
//! gets a call folder of its own holding no stored login.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use golem_eval::judges::cli::{
    AttemptSpec, CliError, CliJudge, MAX_CLI_RETRIES, Paths, Provider, Runner, login_preamble,
};
use golem_eval::judges::inference::Message;
use serde_json::json;

/// A runner double: records each attempt, and the symlinks under its root while it runs, and
/// answers with `stdout`.
struct Recording {
    secret_logins: bool,
    stdout: String,
    specs: Mutex<Vec<AttemptSpec>>,
    symlinks: Mutex<Vec<PathBuf>>,
    root_files: Mutex<Vec<PathBuf>>,
}

impl Recording {
    fn new(secret_logins: bool, stdout: &str) -> Arc<Recording> {
        Arc::new(Recording {
            secret_logins,
            stdout: stdout.into(),
            specs: Mutex::default(),
            symlinks: Mutex::default(),
            root_files: Mutex::default(),
        })
    }
}

fn walk(folder: &Path, found: &mut Vec<PathBuf>, links: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_symlink() {
            links.push(path);
        } else if kind.is_dir() {
            walk(&path, found, links);
        } else {
            found.push(path);
        }
    }
}

impl Runner for Recording {
    fn run(
        &self,
        spec: &AttemptSpec,
        _timeout: f64,
        _cancel: &AtomicBool,
    ) -> Result<(String, String, i32), CliError> {
        let (mut files, mut links) = (Vec::new(), Vec::new());
        walk(&spec.root, &mut files, &mut links);
        self.symlinks.lock().unwrap().extend(links);
        self.root_files.lock().unwrap().extend(files);
        self.specs.lock().unwrap().push(spec.clone());
        Ok((self.stdout.clone(), String::new(), 0))
    }

    fn logins_by_secret(&self) -> bool {
        self.secret_logins
    }
}

fn source_env(home: &Path, bin: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("PATH".into(), format!("{}:/usr/bin:/bin", bin.display())),
        ("HOME".into(), home.display().to_string()),
        ("TMPDIR".into(), "/tmp".into()),
        ("LANG".into(), "en_US.UTF-8".into()),
        ("OPENAI_API_KEY".into(), "sk-secret".into()),
    ])
}

fn messages() -> Vec<Message> {
    vec![
        Message::new("system", "Judge the answer."),
        Message::new("user", "Score it."),
    ]
}

#[test]
fn a_judge_call_runs_through_the_runner_it_was_given() {
    let folder = tempfile::tempdir().unwrap();
    let (home, bin) = (folder.path().join("home"), folder.path().join("bin"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let argv_file = folder.path().join("argv");
    let envelope = json!({"type": "result", "result": "{\"score\": 1}"}).to_string();
    // A stand-in claude for the local runner, recording its argv.
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$0\" \"$@\" > '{}'\nprintf '%s' '{envelope}'\n",
        argv_file.display()
    );
    std::fs::write(bin.join("claude"), script).unwrap();
    std::process::Command::new("chmod")
        .args(["755"])
        .arg(bin.join("claude"))
        .status()
        .unwrap();

    let mut local = CliJudge::new(Provider::Claude);
    local.paths = Paths::under(&home);
    local.source_env = source_env(&home, &bin);
    let (found, _) = local
        .chat_json("claude-opus-5", &messages(), None, &|_| {}, None)
        .unwrap();
    assert_eq!(found["score"], 1);
    let local_argv: Vec<String> = std::fs::read_to_string(&argv_file)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();

    let double = Recording::new(
        false,
        &json!({"type": "result", "result": "{\"score\": 7}"}).to_string(),
    );
    let mut judge = CliJudge::with_runner(Provider::Claude, double.clone());
    judge.paths = Paths::under(&home);
    judge.source_env = source_env(&home, &bin);
    let (found, response) = judge
        .chat_json("claude-opus-5", &messages(), None, &|_| {}, None)
        .unwrap();

    assert_eq!(found["score"], 7, "the double's stdout, parsed");
    assert_eq!(response.transport_request_count, 1);
    let specs = double.specs.lock().unwrap();
    assert_eq!(specs.len(), 1);
    let mut sent = specs[0].argv.clone();
    sent[0] = local_argv[0].clone(); // the stand-in saw its own path as $0
    assert_eq!(sent, local_argv, "the same argv as the local runner's");
    assert_eq!(specs[0].argv[0], "claude");
    assert_eq!(specs[0].stdin, "Score it.");
    assert_eq!(specs[0].cwd, Paths::under(&home).cwd);
    assert_eq!(specs[0].env["HOME"], home.display().to_string());
    assert!(specs[0].outputs.is_empty());
}

#[test]
fn with_logins_by_secret_no_stored_login_is_linked_and_codex_writes_its_auth_from_the_secret() {
    let folder = tempfile::tempdir().unwrap();
    let (home, bin) = (folder.path().join("home"), folder.path().join("bin"));
    // Stored logins a local call would link into its isolated homes.
    for login in [".codex/auth.json", ".local/share/devin/credentials.toml"] {
        let path = home.join(login);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "stored-login").unwrap();
    }
    std::fs::create_dir_all(&bin).unwrap();
    let double = Recording::new(true, "{\"score\": 1}");
    let mut judge = CliJudge::with_runner(Provider::Codex, double.clone());
    judge.paths = Paths::under(&home);
    judge.source_env = source_env(&home, &bin);

    let (found, _) = judge
        .chat_json("gpt-5", &messages(), None, &|_| {}, None)
        .unwrap();

    assert_eq!(found["score"], 1);
    let specs = double.specs.lock().unwrap();
    let spec = &specs[0];
    assert!(
        spec.root.starts_with("/tmp/golem-calls/"),
        "the call's own folder, at the same path on the Mac and in the environment: {:?}",
        spec.root
    );
    assert!(
        double.symlinks.lock().unwrap().is_empty(),
        "no stored login is linked: {:?}",
        double.symlinks.lock().unwrap()
    );
    let files = double.root_files.lock().unwrap();
    assert!(
        files.iter().all(|file| !file.ends_with("auth.json")),
        "no stored login is copied either: {files:?}"
    );
    let preamble = login_preamble(Provider::Codex).expect("Codex has a login preamble");
    assert!(preamble.contains("umask 077"), "{preamble}");
    assert!(preamble.contains("CODEX_AUTH_JSON"), "{preamble}");
    assert!(preamble.contains("$CODEX_HOME/auth.json"), "{preamble}");
    assert_eq!(spec.argv[..2], ["sh", "-c"]);
    assert!(spec.argv[2].starts_with(preamble), "{:?}", spec.argv);
    assert_eq!(
        spec.argv[4], "codex",
        "then the command line as it runs locally"
    );
    assert!(spec.argv.contains(&"--ignore-user-config".to_string()));
    assert!(spec.cwd.starts_with(&spec.root));
    assert_eq!(
        spec.env["CODEX_HOME"],
        spec.root.join(".codex-judge").display().to_string()
    );
    assert!(spec.env["HOME"].starts_with(&spec.root.display().to_string()));
    for key in ["PATH", "TMPDIR", "CODEX_AUTH_JSON", "OPENAI_API_KEY"] {
        assert!(
            !spec.env.contains_key(key),
            "{key} isn't the Mac's to set in the environment: {:?}",
            spec.env
        );
    }
    assert!(
        !spec.root.exists(),
        "the call's folder is removed when it ends"
    );
}

/// What a run answers: stdout, stderr, and exit code, or the error.
type Ran = Result<(String, String, i32), CliError>;

/// A runner double whose runs answer from `results` in turn, the last one again once they run
/// out, and that records the files under the call's folder at the start of each run. Its first
/// run writes Devin's login where the login preamble would, at the call's HOME, as a fake
/// provider running commands with the Mac's paths does.
struct Scripted {
    results: Mutex<Vec<Ran>>,
    runs: Mutex<Vec<Vec<PathBuf>>>,
}

impl Scripted {
    fn new(results: Vec<Ran>) -> Arc<Scripted> {
        Arc::new(Scripted {
            results: Mutex::new(results),
            runs: Mutex::default(),
        })
    }
}

impl Runner for Scripted {
    fn run(
        &self,
        spec: &AttemptSpec,
        _timeout: f64,
        _cancel: &AtomicBool,
    ) -> Result<(String, String, i32), CliError> {
        let (mut files, mut links) = (Vec::new(), Vec::new());
        walk(&spec.root, &mut files, &mut links);
        files.sort();
        self.runs.lock().unwrap().push(files);
        let login = Path::new(&spec.env["HOME"]).join(".local/share/devin/credentials.toml");
        std::fs::create_dir_all(login.parent().unwrap()).unwrap();
        std::fs::write(&login, "devin-login-from-the-secret").unwrap();
        let mut results = self.results.lock().unwrap();
        match results.len() {
            1 => match &results[0] {
                Ok(ran) => Ok(ran.clone()),
                Err(CliError::Unavailable {
                    message,
                    retry_after,
                }) => Err(CliError::Unavailable {
                    message: message.clone(),
                    retry_after: *retry_after,
                }),
                Err(other) => panic!("unscripted {other:?}"),
            },
            _ => results.remove(0),
        }
    }

    fn logins_by_secret(&self) -> bool {
        true
    }
}

fn unavailable(retry_after: Option<std::time::Duration>) -> CliError {
    CliError::Unavailable {
        message: "devin judge couldn't send the call's files on provider fake: \
                  error_category=retryable_process_error provider_error=quota: no capacity"
            .into(),
        retry_after,
    }
}

fn devin_judge(runner: Arc<Scripted>, home: &Path) -> CliJudge {
    let mut judge = CliJudge::with_runner(Provider::Devin, runner);
    judge.paths = Paths::under(home);
    judge.source_env = source_env(home, home);
    judge.retry_base_delay = std::time::Duration::ZERO;
    judge
}

#[test]
fn a_retryable_provider_error_is_retried_after_its_retry_after_and_the_call_succeeds() {
    let folder = tempfile::tempdir().unwrap();
    let runner = Scripted::new(vec![
        Err(unavailable(Some(std::time::Duration::from_secs(1)))),
        Ok(("{\"score\": 1}".into(), String::new(), 0)),
    ]);
    let judge = devin_judge(runner.clone(), folder.path());
    let events = Mutex::new(Vec::new());
    let started = std::time::Instant::now();

    let (found, response) = judge
        .chat_json(
            "m",
            &messages(),
            None,
            &|event| events.lock().unwrap().push(event),
            None,
        )
        .unwrap();

    assert_eq!(found["score"], 1);
    assert_eq!(response.transport_request_count, 2);
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(1),
        "waited the provider's retry_after: {:?}",
        started.elapsed()
    );
    let phases: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .map(|event| event["phase"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(phases, ["transport_retry", "transport_recovered"]);
    assert_eq!(
        events.lock().unwrap()[0]["error_category"],
        "retryable_process_error"
    );

    // The retry's call folder holds only its own attempt's files: the first attempt's prompt,
    // workspace, and the login its preamble wrote are gone.
    let runs = runner.runs.lock().unwrap();
    assert_eq!(runs.len(), 2);
    for files in runs.iter() {
        assert!(
            files.iter().all(|file| !file.ends_with("credentials.toml")),
            "{files:?}"
        );
        let prompts = files
            .iter()
            .filter(|file| file.to_string_lossy().contains("/prompts/prompt-"))
            .count();
        assert_eq!(prompts, 1, "{files:?}");
    }
    assert_eq!(
        runs[0].len(),
        runs[1].len(),
        "the same files each time: {runs:?}"
    );
}

#[test]
fn a_provider_error_that_keeps_coming_fails_the_call_after_the_retries() {
    let folder = tempfile::tempdir().unwrap();
    let runner = Scripted::new(vec![Err(unavailable(None))]);
    let judge = devin_judge(runner.clone(), folder.path());

    let error = judge
        .chat_json("m", &messages(), None, &|_| {}, None)
        .unwrap_err();

    let CliError::Process {
        message,
        request_count,
        ..
    } = &error
    else {
        panic!("{error:?}");
    };
    assert!(
        message.contains("error_category=retryable_process_error"),
        "{message}"
    );
    assert!(message.contains("provider fake"), "{message}");
    assert_eq!(*request_count, MAX_CLI_RETRIES + 1);
    assert_eq!(
        runner.runs.lock().unwrap().len() as u32,
        MAX_CLI_RETRIES + 1
    );
}
