//! A draft or judge call whose provider doesn't finish setting up the call's environment within
//! the placement's setup timeout: `golem-fake-provider` behind a wrapper that holds back every
//! `create`, with a 1-second setup timeout. The call says the setup timed out, with eevee's
//! reason, never that the CLI ran out of its own timeout, and retries it once, since the CLI
//! never started. A provider that refuses the `create` instead fails the call with its own kind.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eevee::spec::ProviderPlacement;
use eevee_sandbox::client::Provider;
use golem_eval::judges::cli::{CliError, CliJudge, OnProvider, Provider as Cli};
use golem_eval::judges::inference::Message;
use serde_json::{Value, json};

/// Records every request in requests.log, then passes each line on to the fake, holding back
/// each `create` `HOLD_SECONDS` first.
const HOLDING_WRAPPER: &str = r#"#!/bin/sh
dir=$(cd "$(dirname "$0")" && pwd)
tee -a "$dir/requests.log" | while IFS= read -r line; do
  case "$line" in *'"method":"create"'*) sleep "$HOLD_SECONDS" ;; esac
  printf '%s\n' "$line"
done | "$FAKE" "$@"
"#;

/// Records every request in requests.log, and answers each `create` itself with a `quota`
/// refusal whose retry is further off than eevee waits, passing every other line on to the fake.
const REFUSING_WRAPPER: &str = r#"#!/bin/sh
dir=$(cd "$(dirname "$0")" && pwd)
exec 3>&1
tee -a "$dir/requests.log" | while IFS= read -r line; do
  case "$line" in
    *'"method":"create"'*)
      id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"the team'"'"'s occupancy quota is exhausted","data":{"kind":"quota","retry_after_seconds":3600}}}\n' "$id" >&3 ;;
    *) printf '%s\n' "$line" ;;
  esac
done | "$FAKE" "$@"
"#;

/// A stand-in for every CLI, which must never run: the setup times out before it starts.
const NEVER_CLI: &str = "#!/bin/sh\necho ran >>\"$(dirname \"$0\")/cli-ran.log\"\nexit 9\n";

fn executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The fake provider behind `wrapper`, with its files in `root`.
fn wrapped_provider(root: &Path, wrapper: &str) -> Arc<Provider> {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    executable(&bin.join("provider"), wrapper);
    executable(&bin.join("devin"), NEVER_CLI);
    let env = [
        (
            "FAKE",
            env!("CARGO_BIN_EXE_golem-fake-provider").to_string(),
        ),
        ("HOLD_SECONDS", "3".to_string()),
        (
            "FAKE_PROVIDER_STATE",
            root.join("state").display().to_string(),
        ),
        (
            "FAKE_PROVIDER_SECRET_DEVIN_CREDS",
            "devin-login".to_string(),
        ),
        ("PATH", format!("{}:/usr/bin:/bin", bin.display())),
    ]
    .map(|(key, value)| (key.to_string(), value));
    Arc::new(
        Provider::spawn(
            &[bin.join("provider").display().to_string()],
            &json!({}),
            &env,
        )
        .unwrap(),
    )
}

/// How many `create` requests the wrapper has seen.
fn creates(root: &Path) -> usize {
    std::fs::read_to_string(root.join("bin/requests.log"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|request| request["method"] == "create")
        .count()
}

/// A Devin judge on the fake provider behind `wrapper`, with a 1-second setup timeout.
fn judge_on(root: &Path, wrapper: &str) -> CliJudge {
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut judge = CliJudge::on(
        Cli::Devin,
        OnProvider {
            name: "fake".into(),
            placement: ProviderPlacement {
                from_snapshot: None,
                provider: wrapped_provider(root, wrapper),
                image: "registry.example/golem-calls:1".into(),
                labels: BTreeMap::from([("product".into(), "golem".into())]),
                cpu: "1".into(),
                memory: "1Gi".into(),
                read_only: Vec::new(),
                mounts: Vec::new(),
                outputs: Vec::new(),
                environment: None,
                start_in: None,
                setup_timeout: Duration::from_secs(1),
                session: None,
                idle: None,
                secrets: Vec::new(),
            },
        },
    );
    judge.retry_base_delay = Duration::from_millis(10);
    judge.source_env = BTreeMap::from([
        ("HOME".into(), home.display().to_string()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("TMPDIR".into(), root.display().to_string()),
    ]);
    judge
}

/// The call's error and the phases of the transport events it sent.
fn failed_call(judge: &CliJudge) -> (CliError, Vec<String>) {
    let events: Mutex<Vec<Value>> = Mutex::default();
    let activity = |event: Value| events.lock().unwrap().push(event);
    let messages = [Message {
        role: "user".into(),
        content: "Reply with {}.".into(),
    }];

    let error = judge
        .chat_json("m", &messages, None, &activity, None)
        .unwrap_err();
    let phases = events
        .lock()
        .unwrap()
        .iter()
        .map(|event| event["phase"].as_str().unwrap().to_string())
        .collect();
    (error, phases)
}

#[test]
fn a_call_whose_setup_times_out_says_so_and_retries_it_once() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let (error, phases) = failed_call(&judge_on(root, HOLDING_WRAPPER));

    let CliError::Process {
        message,
        request_count,
        ..
    } = &error
    else {
        panic!("not a process error: {error}");
    };
    assert!(
        message.contains(
            "the provider didn't finish setting up the environment within 1 second, \
             so devin never started"
        ),
        "{message}"
    );
    assert!(
        message.contains("error_category=retryable_process_error"),
        "{message}"
    );
    // eevee's own reason follows.
    assert!(
        message
            .contains("so devin never started: devin's setup on the provider timed out after 1s"),
        "{message}"
    );
    assert!(!message.contains("360"), "{message}");
    // The CLI never started, so the call tries once more, in a new environment: two in all.
    assert_eq!(*request_count, 2, "{message}");
    assert_eq!(creates(root), 2);
    assert_eq!(phases, ["transport_retry", "transport_failed"]);
    assert!(!root.join("bin/cli-ran.log").exists(), "a CLI ran");
}

#[test]
fn a_call_whose_provider_refuses_the_setup_keeps_the_refusals_kind() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let (error, phases) = failed_call(&judge_on(root, REFUSING_WRAPPER));

    let CliError::Process {
        message,
        request_count,
        ..
    } = &error
    else {
        panic!("not a process error: {error}");
    };
    assert!(
        message.starts_with(
            "devin judge couldn't run on provider fake: error_category=retryable_process_error \
             provider_error=quota: "
        ),
        "{message}"
    );
    assert!(
        message.contains("occupancy quota is exhausted"),
        "{message}"
    );
    assert!(!message.contains("setting up"), "{message}");
    // Not a setup timeout: the call fails, and an experiment's resume runs it again.
    assert_eq!(*request_count, 1, "{message}");
    assert_eq!(creates(root), 1);
    assert_eq!(phases, ["transport_failed"]);
    assert!(!root.join("bin/cli-ran.log").exists(), "a CLI ran");
}
