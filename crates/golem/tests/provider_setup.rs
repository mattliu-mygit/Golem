//! A draft or judge call whose provider doesn't finish setting up the call's environment within
//! the placement's setup timeout: `golem-fake-provider` behind a wrapper that holds back every
//! `create`, with a 1-second setup timeout. The call says the setup timed out, never that the
//! CLI ran out of its own timeout, and retries it, since the CLI never started.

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

/// A stand-in for every CLI, which must never run: the setup times out before it starts.
const NEVER_CLI: &str = "#!/bin/sh\necho ran >>\"$(dirname \"$0\")/cli-ran.log\"\nexit 9\n";

fn executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The fake provider behind the holding wrapper, with its files in `root`.
fn holding_provider(root: &Path) -> Arc<Provider> {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    executable(&bin.join("provider"), HOLDING_WRAPPER);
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

#[test]
fn a_call_whose_setup_times_out_says_so_and_retries_it() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut judge = CliJudge::on(
        Cli::Devin,
        OnProvider {
            name: "fake".into(),
            placement: ProviderPlacement {
                from_snapshot: None,
                provider: holding_provider(root),
                image: "registry.example/golem-calls:1".into(),
                labels: BTreeMap::from([("product".into(), "golem".into())]),
                cpu: "1".into(),
                memory: "1Gi".into(),
                read_only: Vec::new(),
                mounts: Vec::new(),
                outputs: Vec::new(),
                start_in: None,
                setup_timeout: Duration::from_secs(1),
            },
        },
    );
    judge.retry_base_delay = Duration::from_millis(10);
    judge.source_env = BTreeMap::from([
        ("HOME".into(), home.display().to_string()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("TMPDIR".into(), root.display().to_string()),
    ]);
    let events: Mutex<Vec<Value>> = Mutex::default();
    let activity = |event: Value| events.lock().unwrap().push(event);
    let messages = [Message {
        role: "user".into(),
        content: "Reply with {}.".into(),
    }];

    let error = judge
        .chat_json("m", &messages, None, &activity, None)
        .unwrap_err();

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
    assert!(!message.contains("360"), "{message}");
    // The CLI never started, so each attempt is a new environment: three in all.
    assert_eq!(*request_count, 3, "{message}");
    assert_eq!(creates(root), 3);
    let phases: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .map(|event| event["phase"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        phases,
        ["transport_retry", "transport_retry", "transport_failed"]
    );
    assert!(!root.join("bin/cli-ran.log").exists(), "a CLI ran");
}
