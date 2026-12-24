//! The Python-generated record (scripts/golden_cli_providers.py) of what the claude, codex, and
//! devin CLIs receive from the confined CLI judge, and what it makes of their answers: the Rust
//! judge must give the same stand-in CLI (fixtures/fake-judge-cli) the same argv, environment,
//! working folder, stdin, prompt/schema/config files, and HOME, from a parent environment holding
//! secrets and proxies, and leave the same files behind. Devin's prompts since gained a no-tools
//! first line (`NO_TOOLS`), and Devin's calls a workspace folder of their own
//! (`workspace/call-X`), both edited into the record by hand.
//!
//! Since the judge runs each CLI through eevee, the record was changed in these places only
//! (rulings G-E3 and G-E5 of eevee plan 3), each the same for every scenario it touches:
//!
//! - Every run streams: Claude gets `--output-format stream-json --verbose` and Codex `--json`
//!   (and Cursor, outside the record, `stream-json`). The stand-in's answers are streams: Claude's
//!   old reply as its `result` line (`"type": "result"` added), and Codex's code-0 replies as an
//!   agent message and `turn.completed`. So the digests and character counts taken from the
//!   CLI's output changed: `raw_output_digest` of the three Claude answers, and in "claude
//!   structured output retries exhausted" and "codex failure with provider envelope, prompt echo
//!   dropped" the error's `process_output_sha256` and the events' `output_sha256` and
//!   `stdout_chars` (the Codex echo gains the newline each kept stream line ends with, 37 to
//!   38). "claude schema missing structured output"'s `content` is the result line, the stream's
//!   form of the old whole-stdout reply. Parsed answers, output modes, error categories, request
//!   counts, and every other event field are unchanged.
//! - Codex writes its last message to an answer file in eevee's run folder (`-o`), with or
//!   without a schema.
//! - Flag order is eevee's: Claude's bare flags, and Codex's `--model` before its config flags.
//! - Paths are eevee's layout: each attempt's folder `<TMP>/golem-call-X` (in the parent's
//!   temporary folder) holds the workdir (`work`, Codex's `-C` and every CLI's working folder)
//!   and eevee's run folder (`<cli>-RUN`), which holds Codex's schema (`answer-schema.json`) and
//!   answer (`answer.txt`) and Devin's prompt (`prompt.txt`) and export (`export.json`), and
//!   where `devin rm` runs; Codex's, Devin's, and Cursor's isolated home is `<EEVEE_HOME>`, which
//!   eevee makes in this process's temporary folder (Codex's run `HOME` is its `home` inside),
//!   with Devin's config in it. The judge homes Golem kept in the user's home (`.codex-judge`,
//!   `.devin-judge`) are gone from the homes the CLIs see and from the files left behind.
//! - JSON that eevee writes is the same JSON in its own spelling: Claude's `--json-schema` keeps
//!   non-ASCII as is, and Codex's schema file and Devin's config are compact, with non-ASCII as
//!   is (eevee ruling E16); their keys and values are unchanged.
//! - `WANDB_MODE` and `WEAVE_AGENT_ADAPTER_DISABLE` now arrive through eevee's additions, with
//!   the same values.
//! - A flag's value is joined to it, as eevee passes it since 16c67b5: `--model=<model>` for
//!   every CLI and Claude's `--system-prompt=<prompt>`, each with the same value.
//!
//! Since Golem runs every step at high effort, Claude's argv gains `--effort high` and Codex's
//! `-c model_reasoning_effort="high"`, both after `--model=<model>`, edited into the record by
//! hand; Devin's model names carry their own level, so its argv is unchanged.

use eevee_os::spawn::Spawn;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use golem_eval::judges::cli::{CliError, CliJudge, Provider};
use golem_eval::judges::inference::{JsonSchemaSpec, Message};
use regex::Regex;
use serde_json::{Value, json};

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake-judge-cli");

/// Writes `text` to `path` as an executable a test then runs, through [`install_executable`].
fn write_executable(path: &Path, text: &str) {
    let source = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(source.path(), text).unwrap();
    install_executable(source.path(), path);
}

/// Copies `source` to `path` as an executable a test then runs. `install`, a child process,
/// writes the copy, so this process never holds `path` open for writing. A child that another
/// test thread forks while this process held it open would keep it open until that child execs,
/// and running `path` meanwhile fails with "Text file busy" (ETXTBSY) on Linux.
fn install_executable(source: &Path, path: &Path) {
    let installed = std::process::Command::new("install")
        .args(["-m", "755"])
        .arg(source)
        .arg(path)
        .status_locked()
        .unwrap();
    assert!(installed.success());
}

/// Waits until `path` holds a whole line, which a stand-in CLI writes once it gets that far;
/// panics naming `what` if it never does.
fn wait_for_file(path: &Path, what: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !std::fs::read_to_string(path).is_ok_and(|text| text.ends_with('\n')) {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn golden() -> Value {
    serde_json::from_str(include_str!("fixtures/cli-providers-golden.json")).unwrap()
}

fn source_env(tmp: &str, home: &str, bin: &str) -> BTreeMap<String, String> {
    [
        ("PATH", format!("{bin}:/usr/bin:/bin")),
        ("HOME", home.into()),
        ("USER", "judge".into()),
        ("LANG", "en_US.UTF-8".into()),
        ("TMPDIR", tmp.into()),
        ("SHELL", "/bin/zsh".into()),
        ("LC_ALL", String::new()),
        ("OPENAI_API_KEY", "sk-secret".into()),
        ("ANTHROPIC_API_KEY", "secret".into()),
        ("WANDB_API_KEY", "wandb-secret".into()),
        ("HTTPS_PROXY", "http://proxy:8080".into()),
        ("CLAUDE_CONFIG_DIR", format!("{home}/claude-config")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn setup(tmp: &Path, answers: &[Value]) {
    let (home, bin) = (tmp.join("home"), tmp.join("bin"));
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/auth.json"), r#"{"token": "codex"}"#).unwrap();
    std::fs::create_dir_all(home.join(".local/share/devin")).unwrap();
    std::fs::write(
        home.join(".local/share/devin/credentials.toml"),
        "token = 'devin'\n",
    )
    .unwrap();
    std::fs::create_dir_all(bin.join("answers")).unwrap();
    for name in ["claude", "codex", "devin"] {
        install_executable(Path::new(FAKE), &bin.join(name));
    }
    for (index, found) in answers.iter().enumerate() {
        let k = index + 1;
        std::fs::write(
            bin.join(format!("answers/{k}.out")),
            found["out"].as_str().unwrap(),
        )
        .unwrap();
        std::fs::write(
            bin.join(format!("answers/{k}.err")),
            found["err"].as_str().unwrap(),
        )
        .unwrap();
        std::fs::write(
            bin.join(format!("answers/{k}.code")),
            found["code"].to_string(),
        )
        .unwrap();
    }
}

fn mask(text: &str, tmp: &Path) -> String {
    let resolved = tmp.canonicalize().unwrap().display().to_string();
    let plain = tmp.display().to_string();
    let mut roots = vec![resolved, plain];
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let mut text = text.to_string();
    for root in roots {
        text = text.replace(&root, "<TMP>");
    }
    let text = Regex::new(r"prompt-[A-Za-z0-9_]+\.")
        .unwrap()
        .replace_all(&text, "prompt-X.");
    let text = Regex::new(r"/call-[A-Za-z0-9_]+")
        .unwrap()
        .replace_all(&text, "/call-X");
    let text = Regex::new(r"\.judge-output-schema-[A-Za-z0-9_]+")
        .unwrap()
        .replace_all(&text, ".judge-output-schema-X");
    // A call's own folder, the eevee run folder in it, and eevee's isolated home, which eevee
    // makes in this process's temporary folder.
    let text = Regex::new(r"/golem-call-[A-Za-z0-9_]+")
        .unwrap()
        .replace_all(&text, "/golem-call-X");
    let text = Regex::new(r"/(claude|codex|devin|agent)-[0-9]+-[0-9]+-[0-9]+")
        .unwrap()
        .replace_all(&text, "/$1-RUN");
    Regex::new(r#"/[^\s"=]*eevee-home-[0-9]+-[0-9]+-[0-9a-f]+"#)
        .unwrap()
        .replace_all(&text, "<EEVEE_HOME>")
        .into_owned()
}

fn dumps(bin: &Path, tmp: &Path) -> Vec<Value> {
    let root = bin.join("dump");
    let mut numbers: Vec<u32> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().parse().unwrap())
        .collect();
    numbers.sort();
    numbers
        .into_iter()
        .map(|n| {
            let folder = root.join(n.to_string());
            let mut call = serde_json::Map::new();
            for part in [
                "name", "argv", "env", "cwd", "stdin", "prompt", "schema", "config", "home",
            ] {
                if let Ok(text) = std::fs::read_to_string(folder.join(part)) {
                    call.insert(part.into(), json!(mask(&text, tmp)));
                }
            }
            let argv: Vec<String> = call["argv"]
                .as_str()
                .unwrap()
                .split('\0')
                .map(str::to_string)
                .collect();
            call.insert("argv".into(), json!(argv[..argv.len() - 1]));
            let env: Vec<&str> = call["env"]
                .as_str()
                .unwrap()
                .lines()
                .filter(|l| {
                    !["_=", "SHLVL=", "PWD=", "OLDPWD="]
                        .iter()
                        .any(|p| l.starts_with(p))
                })
                .collect();
            call.insert("env".into(), json!(env));
            let links = std::fs::read_to_string(folder.join("links")).unwrap();
            call.insert("links".into(), json!(mask(&links, tmp)));
            Value::Object(call)
        })
        .collect()
}

fn left(tmp: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![tmp.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(tmp).unwrap();
            if relative
                .components()
                .any(|c| matches!(c.as_os_str().to_str(), Some("dump" | "answers")))
            {
                continue;
            }
            found.push(mask(&relative.display().to_string(), tmp));
            if path.is_dir() && !path.is_symlink() {
                stack.push(path);
            }
        }
    }
    found.sort();
    found
}

/// One test per scenario of the record, so they run in parallel; `SCENARIOS` lists them all.
macro_rules! scenarios {
    ($($test:ident => $name:literal,)*) => {
        const SCENARIOS: &[&str] = &[$($name),*];
        $(
            #[test]
            fn $test() {
                provider_gets_what_python_gives_it($name);
            }
        )*
    };
}

scenarios! {
    claude_schema_envelope => "claude schema envelope",
    claude_plain_result_text => "claude plain result text",
    claude_schema_missing_structured_output => "claude schema missing structured output",
    codex_schema_file_and_prose => "codex schema file and prose",
    codex_plain_fenced => "codex plain fenced",
    codex_rejects_schema_then_answers_plain => "codex rejects schema then answers plain",
    codex_failure_with_provider_envelope => "codex failure with provider envelope, prompt echo dropped",
    devin_fenced_schema_answer_and_session_cleanup => "devin fenced schema answer and session cleanup",
    devin_retries_a_rate_limit => "devin retries a rate limit",
    claude_structured_output_retries_exhausted => "claude structured output retries exhausted",
}

#[test]
fn every_scenario_of_the_record_has_a_test() {
    let golden = golden();
    let names: Vec<&str> = golden["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|scenario| scenario["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, SCENARIOS);
}

/// The record's scenario `name`: the judge must give the stand-in CLI what Python gave it, and
/// make the same of its answers.
fn provider_gets_what_python_gives_it(name: &str) {
    let golden = golden();
    let spec = JsonSchemaSpec {
        name: "judge".into(),
        schema: golden["schema"].clone(),
        examples: golden["examples"].as_array().unwrap().clone(),
    };
    let elapsed = Regex::new(r"after \d+\.\ds").unwrap();
    let scenario = golden["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|scenario| scenario["name"] == name)
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let tmp = folder.path();
    setup(tmp, scenario["answers"].as_array().unwrap());
    let (home, bin) = (tmp.join("home"), tmp.join("bin"));
    let mut judge = CliJudge::new(Provider::parse(scenario["provider"].as_str().unwrap()).unwrap());
    judge.timeout = 30.0;
    judge.retry_base_delay = Duration::ZERO;
    judge.source_env = source_env(
        &tmp.display().to_string(),
        &home.display().to_string(),
        &bin.display().to_string(),
    );
    let messages: Vec<Message> = scenario["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| Message::new(m["role"].as_str().unwrap(), m["content"].as_str().unwrap()))
        .collect();
    let schema = scenario["schema"].as_bool().unwrap().then_some(&spec);
    let events = std::sync::Mutex::new(Vec::new());
    let record = |event: Value| events.lock().unwrap().push(event);
    let found = judge.chat_json(
        scenario["model"].as_str().unwrap(),
        &messages,
        schema,
        &record,
        None,
    );
    let result = match found {
        Ok((parsed, response)) => json!({
            "parsed": parsed,
            "content": response.content,
            "output_mode": response.output_mode,
            "schema_name": response.schema_name,
            "schema_fallback_reason": response.schema_fallback_reason,
            "transport_request_count": response.transport_request_count,
            "raw_output_digest": response.raw_output_digest,
        }),
        Err(CliError::Process {
            message,
            provider_issue,
            request_count,
        }) => json!({
            "error": message,
            "provider_issue": provider_issue,
            "transport_request_count": request_count,
        }),
        Err(other) => panic!("{name}: {other}"),
    };
    assert_eq!(result, scenario["result"], "{name}: result");
    let events: Vec<Value> = events
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|mut event| {
            let event_map = event.as_object_mut().unwrap();
            assert!(event_map.remove("elapsed_seconds").unwrap().is_f64());
            let message = event_map["message"].as_str().unwrap();
            let message = elapsed.replace(message, "after Ns").into_owned();
            event_map.insert("message".into(), json!(message));
            event
        })
        .collect();
    assert_eq!(json!(events), scenario["events"], "{name}: events");
    let calls = dumps(&bin, tmp);
    let want = scenario["calls"].as_array().unwrap();
    assert_eq!(calls.len(), want.len(), "{name}: calls");
    for (index, (got, want)) in calls.iter().zip(want).enumerate() {
        for (key, value) in want.as_object().unwrap() {
            assert_eq!(&got[key], value, "{name}: call {index} {key}");
        }
        assert_eq!(
            got.as_object().unwrap().len(),
            want.as_object().unwrap().len()
        );
    }
    assert_eq!(json!(left(tmp)), scenario["left"], "{name}: files left");
}

#[test]
fn cancelling_stops_the_cli_and_its_children_at_once() {
    use std::sync::atomic::Ordering;

    let folder = tempfile::tempdir().unwrap();
    let (home, bin) = (folder.path().join("home"), folder.path().join("bin"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("claude"),
        &format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\nsleep 30 &\necho $! > {}\nsleep 30\n",
            folder.path().join("child").display()
        ),
    );
    let mut judge = CliJudge::new(Provider::Claude);
    judge.source_env = source_env(
        "/tmp",
        &home.display().to_string(),
        &bin.display().to_string(),
    );
    let judge = std::sync::Arc::new(judge);
    let cancelling = judge.clone();
    let child_file = folder.path().join("child");
    // Cancels once the CLI has written its child's PID, which a fixed delay can miss under load.
    let cancelled_at = std::thread::spawn(move || {
        wait_for_file(&child_file, "the CLI to write its child's PID");
        cancelling.cancel.store(true, Ordering::SeqCst);
        std::time::Instant::now()
    });

    let found = judge.chat_json(
        "claude-opus-5",
        &[Message::new("user", "hi")],
        None,
        &|_| {},
        None,
    );

    let stopped_after = cancelled_at.join().unwrap().elapsed();
    assert!(matches!(found, Err(CliError::Cancelled)), "{found:?}");
    assert!(stopped_after < Duration::from_secs(2), "{stopped_after:?}");
    let child = std::fs::read_to_string(folder.path().join("child")).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let alive = std::process::Command::new("kill")
        .args(["-0", child.trim()])
        .status_locked()
        .unwrap()
        .success();
    assert!(!alive, "the CLI's background child was stopped with it");
}

/// A helper that ignores TERM would outlive a cancel that stops only once the CLI itself exits.
#[test]
fn cancelling_kills_a_child_that_ignores_term() {
    use std::sync::atomic::Ordering;

    let folder = tempfile::tempdir().unwrap();
    let (home, bin) = (folder.path().join("home"), folder.path().join("bin"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("claude"),
        &format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\n(trap '' TERM; exec sleep 30) </dev/null >/dev/null 2>&1 &\necho $! > {}\nsleep 30\n",
            folder.path().join("child").display()
        ),
    );
    let mut judge = CliJudge::new(Provider::Claude);
    judge.source_env = source_env(
        "/tmp",
        &home.display().to_string(),
        &bin.display().to_string(),
    );
    let judge = std::sync::Arc::new(judge);
    let cancelling = judge.clone();
    let started = folder.path().join("child");
    std::thread::spawn(move || {
        wait_for_file(&started, "the CLI to write its child's PID");
        cancelling.cancel.store(true, Ordering::SeqCst);
    });

    let found = judge.chat_json(
        "claude-opus-5",
        &[Message::new("user", "hi")],
        None,
        &|_| {},
        None,
    );

    assert!(matches!(found, Err(CliError::Cancelled)), "{found:?}");
    let child = std::fs::read_to_string(folder.path().join("child")).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let alive = std::process::Command::new("kill")
        .args(["-0", child.trim()])
        .status_locked()
        .unwrap()
        .success();
    if alive {
        let _ = std::process::Command::new("kill")
            .args(["-9", child.trim()])
            .status_locked();
    }
    assert!(!alive, "the child that ignores TERM outlived the cancel");
}

/// Cursor's `agent` leaves a `worker-server` and a TypeScript language server running after it
/// answers, and each call's own HOME means no later call reuses them.
#[test]
fn a_cli_that_exits_leaves_no_background_child_running() {
    let folder = tempfile::tempdir().unwrap();
    let (home, bin) = (folder.path().join("home"), folder.path().join("bin"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let children = folder.path().join("children");
    write_executable(
        &bin.join("claude"),
        &format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\nsleep 30 </dev/null >/dev/null 2>&1 &\necho $! >> {}\n",
            children.display()
        ),
    );
    let mut judge = CliJudge::new(Provider::Claude);
    judge.retry_base_delay = Duration::ZERO;
    judge.source_env = source_env(
        "/tmp",
        &home.display().to_string(),
        &bin.display().to_string(),
    );

    let _ = judge.chat_json(
        "claude-opus-5",
        &[Message::new("user", "hi")],
        None,
        &|_| {},
        None,
    );

    std::thread::sleep(Duration::from_millis(100));
    let children = std::fs::read_to_string(children).unwrap();
    for child in children.lines() {
        let alive = std::process::Command::new("kill")
            .args(["-0", child])
            .status_locked()
            .unwrap()
            .success();
        assert!(!alive, "background child {child} outlived the CLI");
    }
}

/// A CLI a signal ended here reports minus the signal, as Golem's own runner did.
#[test]
fn a_cli_a_signal_ended_reports_minus_the_signal() {
    let folder = tempfile::tempdir().unwrap();
    let (home, bin) = (folder.path().join("home"), folder.path().join("bin"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("claude"),
        "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\n\
         echo 'terminated' >&2\nkill -TERM $$\nsleep 5\n",
    );
    let mut judge = CliJudge::new(Provider::Claude);
    judge.retry_base_delay = Duration::ZERO;
    judge.source_env = source_env(
        "/tmp",
        &home.display().to_string(),
        &bin.display().to_string(),
    );

    let found = judge.chat_json(
        "claude-opus-5",
        &[Message::new("user", "hi")],
        None,
        &|_| {},
        None,
    );

    let error = found
        .expect_err("a CLI a signal ended gives no answer")
        .to_string();
    assert!(error.contains("claude judge exited -15:"), "{error}");
}

/// Not in the Python record, which predates Cursor: the same stand-in CLI, installed as `agent`.
#[test]
fn a_cursor_call_runs_read_only_in_a_home_and_workspace_of_its_own_and_leaves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let tmp = folder.path();
    let answer = json!({"type": "result", "subtype": "success", "is_error": false,
                        "session_id": "chat-1", "result": "```json\n{\"score\": 0.5}\n```"});
    setup(
        tmp,
        &[json!({"out": answer.to_string(), "err": "", "code": 0})],
    );
    let (home, bin) = (tmp.join("home"), tmp.join("bin"));
    install_executable(Path::new(FAKE), &bin.join("agent"));
    std::fs::create_dir_all(home.join("Library/Keychains")).unwrap();
    std::fs::create_dir_all(home.join(".cursor")).unwrap();
    std::fs::write(
        home.join(".cursor/cli-config.json"),
        r#"{"version": 1, "editor": {"vimMode": true}, "permissions": {"allow": ["Shell(*)"], "deny": []}}"#,
    )
    .unwrap();
    let mut judge = CliJudge::new(Provider::Cursor);
    judge.timeout = 30.0;
    judge.retry_base_delay = Duration::ZERO;
    let mut env = source_env(
        &tmp.display().to_string(),
        &home.display().to_string(),
        &bin.display().to_string(),
    );
    env.insert("CURSOR_API_KEY".into(), "cursor-key".into());
    judge.source_env = env;
    let spec = JsonSchemaSpec {
        name: "judge".into(),
        schema: json!({"type": "object", "properties": {"score": {"type": "number"}},
                       "required": ["score"]}),
        examples: Vec::new(),
    };

    let (parsed, response) = judge
        .chat_json(
            "gemini-4-neon",
            &[
                Message::new("system", "Be fair."),
                Message::new("user", "Score this."),
            ],
            Some(&spec),
            &|_| {},
            None,
        )
        .unwrap();

    assert_eq!(Value::Object(parsed), json!({"score": 0.5}));
    assert_eq!(response.output_mode, "json_schema");
    let calls = dumps(&bin, tmp);
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call["name"], "agent\n");
    let argv: Vec<&str> = call["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    assert_eq!(
        argv,
        [
            "-p",
            "--output-format",
            "stream-json",
            "--model=gemini-4-neon",
            "--mode",
            "ask",
            "--trust",
            "--disable-auto-update"
        ]
    );
    let env: Vec<&str> = call["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    assert!(env.contains(&"CURSOR_API_KEY=cursor-key"), "{env:?}");
    assert!(env.contains(&"HOME=<EEVEE_HOME>"), "{env:?}");
    for secret in [
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "WANDB_API_KEY",
        "HTTPS_PROXY",
        "CLAUDE_CONFIG_DIR",
    ] {
        assert!(
            !env.iter()
                .any(|line| line.starts_with(&format!("{secret}="))),
            "{secret}: {env:?}"
        );
    }
    assert_eq!(call["cwd"], "<TMP>/golem-call-X/work\n");
    // Only the login is linked; the settings are the user's with every tool denied.
    assert_eq!(
        call["links"],
        "./Library/Keychains -> <TMP>/home/Library/Keychains\n"
    );
    let config: Value = serde_json::from_str(call["config"].as_str().unwrap()).unwrap();
    assert_eq!(config["editor"], json!({"vimMode": true}));
    assert_eq!(
        config["permissions"],
        json!({"allow": [], "deny": ["Shell(*)", "Read(**)", "Write(**)"]})
    );
    // The call's home and workspace, and whatever the CLI saved there, are gone.
    assert_no_call_left(&bin, tmp);
}

/// Every call's own folder (`golem-call-…` in the parent's temporary folder) and the isolated
/// home each CLI ran in, which eevee makes in this process's, are gone.
fn assert_no_call_left(bin: &Path, tmp: &Path) {
    let calls: Vec<String> = std::fs::read_dir(tmp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("golem-call-"))
        .collect();
    assert!(calls.is_empty(), "{calls:?}");
    for entry in std::fs::read_dir(bin.join("dump")).unwrap() {
        let env = std::fs::read_to_string(entry.unwrap().path().join("env")).unwrap();
        let home = env
            .lines()
            .find_map(|line| line.strip_prefix("HOME="))
            .unwrap();
        assert!(!Path::new(home).exists(), "{home} was left");
    }
}

#[test]
fn a_devin_call_killed_before_its_export_still_deletes_its_session_and_workspace() {
    let folder = tempfile::tempdir().unwrap();
    let tmp = folder.path();
    setup(tmp, &[]);
    let (home, bin) = (tmp.join("home"), tmp.join("bin"));
    // `devin -p` notes that it started, then runs until it is stopped and writes no export;
    // `devin list` names this call's session and one another call started in another folder;
    // `devin rm` notes what it deletes.
    let started = tmp.join("started");
    write_executable(
        &bin.join("devin"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n  --version) echo 'devin 3000.11.234 (0a1b2c3)' ;;\n  list) printf '[{{\"id\": \"mine\", \"working_directory\": \"%s\"}}, {{\"id\": \"other\", \"working_directory\": \"%s/workspace/call-other\"}}]' \"$(pwd -P)\" \"$HOME/..\" ;;\n  rm) echo \"$2\" >> {rm} ;;\n  *) echo > {started}; exec sleep 30 ;;\nesac\n",
            rm = tmp.join("removed").display(),
            started = started.display(),
        ),
    );
    let mut judge = CliJudge::new(Provider::Devin);
    judge.retry_base_delay = Duration::ZERO;
    judge.source_env = source_env(
        &tmp.display().to_string(),
        &home.display().to_string(),
        &bin.display().to_string(),
    );
    let judge = std::sync::Arc::new(judge);
    let cancelling = judge.clone();
    // Stops the call once `devin -p` runs: a short timeout instead could end it during eevee's
    // `--version`, before any session, under load.
    std::thread::spawn(move || {
        wait_for_file(&started, "devin -p to start");
        cancelling
            .cancel
            .store(true, std::sync::atomic::Ordering::SeqCst);
    });

    let found = judge.chat_json(
        "claude-opus-5",
        &[Message::new("user", "hi")],
        None,
        &|_| {},
        None,
    );

    assert!(matches!(found, Err(CliError::Cancelled)), "{found:?}");
    let removed = std::fs::read_to_string(tmp.join("removed")).unwrap();
    assert!(
        !removed.is_empty() && removed.lines().all(|l| l == "mine"),
        "{removed}"
    );
    // Each attempt's folder, its workdir and prompt included, is gone.
    let calls: Vec<String> = std::fs::read_dir(tmp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("golem-call-"))
        .collect();
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn a_transcript_callback_receives_each_devin_runs_export_failed_runs_included() {
    let folder = tempfile::tempdir().unwrap();
    let tmp = folder.path();
    let retryable = json!({"out": "", "err": "rate limit", "code": 1});
    let answered = json!({"out": "{\"reply\": \"hi\"}", "err": "", "code": 0});
    setup(tmp, &[retryable, answered]);
    let (home, bin) = (tmp.join("home"), tmp.join("bin"));
    let mut judge = CliJudge::new(Provider::Devin);
    judge.timeout = 30.0;
    judge.retry_base_delay = Duration::ZERO;
    judge.source_env = source_env(
        &tmp.display().to_string(),
        &home.display().to_string(),
        &bin.display().to_string(),
    );
    let transcripts = std::sync::Mutex::new(Vec::new());
    let keep = |atif: Value| transcripts.lock().unwrap().push(atif);

    let found = judge.chat_json(
        "claude-sonnet-5-medium",
        &[Message::new("user", "Say hi")],
        None,
        &|_| {},
        Some(&keep),
    );

    assert_eq!(found.unwrap().0["reply"], "hi");
    let transcripts = transcripts.into_inner().unwrap();
    let sessions: Vec<&Value> = transcripts.iter().map(|t| &t["session_id"]).collect();
    // Call 2 is the first run's `devin rm`, so the second run is call 3.
    assert_eq!(sessions, [&json!("session-1"), &json!("session-3")]);
    assert!(
        transcripts
            .iter()
            .all(|t| t["schema_version"] == "ATIF-v1.7")
    );
}

#[test]
fn with_a_transcript_callback_claude_cursor_and_codex_stream_and_still_answer() {
    let cases = [
        (
            Provider::Claude,
            include_str!("fixtures/streams/claude.jsonl"),
            &["--output-format stream-json", "--verbose"][..],
            "hi",
        ),
        (
            Provider::Cursor,
            include_str!("fixtures/streams/cursor.jsonl"),
            &["--output-format stream-json"][..],
            "The note says: pin the toolchain.",
        ),
        (
            Provider::Codex,
            include_str!("fixtures/streams/codex.jsonl"),
            &["--json"][..],
            "hi",
        ),
    ];
    for (provider, stream, flags, reply) in cases {
        let name = provider.name();
        let folder = tempfile::tempdir().unwrap();
        let tmp = folder.path();
        setup(tmp, &[json!({"out": stream, "err": "", "code": 0})]);
        let (home, bin) = (tmp.join("home"), tmp.join("bin"));
        install_executable(Path::new(FAKE), &bin.join("agent"));
        std::fs::create_dir_all(home.join("Library/Keychains")).unwrap();
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        std::fs::write(home.join(".cursor/cli-config.json"), r#"{"version": 1}"#).unwrap();
        let mut judge = CliJudge::new(provider);
        judge.timeout = 30.0;
        judge.retry_base_delay = Duration::ZERO;
        judge.source_env = source_env(
            &tmp.display().to_string(),
            &home.display().to_string(),
            &bin.display().to_string(),
        );
        let transcripts = std::sync::Mutex::new(Vec::new());
        let keep = |atif: Value| transcripts.lock().unwrap().push(atif);

        let (parsed, _) = judge
            .chat_json(
                "m",
                &[
                    Message::new("system", "Answer in JSON."),
                    Message::new("user", "Go."),
                ],
                None,
                &|_| {},
                Some(&keep),
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));

        assert_eq!(parsed.get("reply"), Some(&json!(reply)), "{name}");
        let transcripts = transcripts.into_inner().unwrap();
        assert_eq!(transcripts.len(), 1, "{name}");
        assert_eq!(transcripts[0]["schema_version"], "ATIF-v1.7", "{name}");
        // The trajectory Golem's own converter gave for this call before eevee built them.
        let before = match provider {
            Provider::Claude => include_str!("fixtures/atif/claude.json"),
            Provider::Cursor => include_str!("fixtures/atif/cursor.json"),
            _ => include_str!("fixtures/atif/codex.json"),
        };
        let mut before = serde_json::from_str::<Value>(before).unwrap();
        // Cursor's and Codex's streams don't say their version, so the trajectory now carries
        // the one eevee read from `--version` before the run, where Golem's converter said
        // "unknown"; Claude's says its own.
        match provider {
            Provider::Cursor => before["agent"]["version"] = json!("2026.12.04-0a1b2c3"),
            Provider::Codex => before["agent"]["version"] = json!("0.162.1"),
            _ => {}
        }
        assert_eq!(transcripts[0], before, "{name}: trajectory");
        let steps = transcripts[0]["steps"].as_array().unwrap();
        assert!(
            steps.iter().any(|s| s["tool_calls"].is_array()),
            "{name}: {steps:?}"
        );
        let argv: Vec<String> = dumps(&bin, tmp)[0]["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        let shown = argv.join(" ");
        for flag in flags {
            assert!(shown.contains(flag), "{name}: {flag} in {shown}");
        }
    }
}
