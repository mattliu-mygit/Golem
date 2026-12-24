//! `check-providers`, `sign-in`, `sign-in-code`, and `sign-in-cancel` (ported from
//! `tests/plugin/test_providers.py` and `test_signin.py`). Fake `claude`, `codex`, `devin`, and
//! `agent` scripts stand in for the CLIs; no real login or provider call runs.

mod common;

use eevee_os::spawn::Spawn;
use std::time::{Duration, Instant};

use common::*;
use serde_json::{Value, json};

// Each check stand-in answers `--version` with its CLI's last tested version, as eevee checks it
// first, and notes the home its status command ran in, beside it, in `<name>.home`.
const CLAUDE_IN: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\necho \"$HOME\" >\"$0.home\"\necho '{\"loggedIn\": true, \"authMethod\": \"claude.ai\"}'\nexit 1\n";
const CODEX_IN: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo 'codex-cli 0.162.1' && exit 0\necho \"$HOME\" >\"$0.home\"\necho 'Logged in using ChatGPT'\n";
/// Devin and Cursor also copy the settings in their home to `<name>.config`.
const DEVIN_OUT: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo 'devin 3000.11.234 (0a1b2c3)' && exit 0\necho \"$HOME\" >\"$0.home\"\ncp \"$HOME/.config/devin/config.json\" \"$0.config\" 2>/dev/null\necho 'Error: Not logged in. Run devin auth login' >&2\nexit 1\n";
/// `agent status` signed out, exiting 0 as Cursor's CLI may.
const CURSOR_OUT: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo '2026.12.04-0a1b2c3' && exit 0\necho \"$HOME\" >\"$0.home\"\ncp \"$HOME/.cursor/cli-config.json\" \"$0.config\" 2>/dev/null\n[ \"$1\" = status ] || exit 2\necho 'Not logged in'\n";

fn by_id(result: &Value) -> serde_json::Map<String, Value> {
    result["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap().to_string(), p.clone()))
        .collect()
}

fn states(result: &Value) -> Value {
    Value::Object(
        by_id(result)
            .into_iter()
            .map(|(id, p)| (id, p["state"].clone()))
            .collect(),
    )
}

fn env_refs<'a>(pairs: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    pairs.iter().map(|(k, v)| (*k, v.as_str())).collect()
}

#[test]
fn each_provider_is_checked_the_way_its_research_found_reliable() {
    let plugin = Plugin::new();
    let path = fake_bin(
        plugin.folder.path(),
        &[
            ("claude", CLAUDE_IN),
            ("codex", CODEX_IN),
            ("devin", DEVIN_OUT),
            ("agent", CURSOR_OUT),
        ],
    );
    // The user's own Cursor settings, which may hold its sign-in details.
    let cursor_settings = plugin.folder.path().join("home/.cursor");
    std::fs::create_dir_all(&cursor_settings).unwrap();
    std::fs::write(
        cursor_settings.join("cli-config.json"),
        r#"{"version": 1, "authInfo": {"email": "user@example.com"}}"#,
    )
    .unwrap();
    let env = vec![("PATH", path)];
    let result = plugin
        .run_with(&["check-providers"], &env_refs(&env))
        .json();
    assert_eq!(
        states(&result),
        json!({"claude": "signed_in", "codex": "signed_in", "devin": "signed_out", "cursor": "signed_out"})
    );
    let found = by_id(&result);
    assert_eq!(
        found["codex"]["detail"],
        "Codex checks only its saved login file, so an expired login still reads as signed in."
    );
    assert_eq!(
        found["devin"]["detail"],
        "Error: Not logged in. Run devin auth login"
    );
    assert_eq!(found["cursor"]["detail"], "Not logged in");
    assert_eq!(found["cursor"]["title"], "Cursor");
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(plugin.state().join("providers.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved, result);
    let mut shown = plugin.run(&["providers"]).json();
    shown.as_object_mut().unwrap().remove("sign_in");
    assert_eq!(shown, result);
    // Each CLI ran in the environment a judge call's CLI gets: Claude in the user's home, and
    // Codex, Devin, and Cursor each in an isolated home of its own, gone once the check ended.
    let ran_in = |name: &str| {
        let home = std::fs::read_to_string(plugin.folder.path().join(format!("bin/{name}.home")));
        std::path::PathBuf::from(home.unwrap().trim_end())
    };
    let user_home = plugin.folder.path().join("home");
    assert_eq!(ran_in("claude"), user_home);
    for name in ["codex", "devin", "agent"] {
        let home = ran_in(name);
        assert_ne!(home, user_home, "{name}");
        assert!(
            home.to_string_lossy().contains("eevee-home-"),
            "{name}: {}",
            home.display()
        );
        assert!(!home.exists(), "{name}: {} was left", home.display());
    }
    // Devin's and Cursor's homes held the files their calls' homes hold: Devin's config, which
    // keeps its first-run banner off stdout, and Cursor's settings, the user's with every tool
    // denied.
    let config = |name: &str| -> Value {
        let text = std::fs::read_to_string(plugin.folder.path().join(format!("bin/{name}.config")));
        serde_json::from_str(&text.unwrap()).unwrap()
    };
    assert_eq!(config("devin")["shell"]["setup_complete"], true);
    let cursor = config("agent");
    assert_eq!(cursor["authInfo"]["email"], "user@example.com");
    assert_eq!(
        cursor["permissions"]["deny"],
        json!(["Shell(*)", "Read(**)", "Write(**)"])
    );
}

#[test]
fn missing_programs_and_unexpected_answers() {
    let plugin = Plugin::new();
    let path = fake_bin(
        plugin.folder.path(),
        &[
            (
                "claude",
                "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\necho '{}'\n",
            ),
            (
                "codex",
                "#!/bin/sh\n[ \"$1\" = --version ] && echo 'codex-cli 0.162.1' && exit 0\necho 'Not logged in'\nexit 1\n",
            ),
        ],
    );
    // No devin anywhere on this PATH.
    let path = path.replace(":/usr/bin:/bin", ":/bin");
    let env = vec![("PATH", path)];
    let result = plugin
        .run_with(&["check-providers"], &env_refs(&env))
        .json();
    assert_eq!(
        states(&result),
        json!({"claude": "unknown", "codex": "signed_out", "devin": "not_installed", "cursor": "not_installed"})
    );
    let found = by_id(&result);
    // Claude's JSON without loggedIn says nothing either way.
    assert_eq!(
        found["claude"]["detail"],
        "`claude auth status --json` printed no loggedIn"
    );
    assert_eq!(found["codex"]["detail"], "Not logged in");
    assert_eq!(found["devin"]["detail"], "`devin` isn't on PATH");
}

/// `claude auth status` signed out (Claude Code 2.x): pretty-printed JSON on stdout, exit 1.
const CLAUDE_OUT: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\ncat <<'EOF'\n{\n  \"loggedIn\": false,\n  \"authMethod\": \"none\",\n  \"apiProvider\": \"firstParty\"\n}\nEOF\nexit 1\n";

#[test]
fn signed_out_claude_reads_its_json_instead_of_showing_a_brace() {
    let plugin = Plugin::new();
    let path = fake_bin(plugin.folder.path(), &[("claude", CLAUDE_OUT)]);
    let env = vec![("PATH", path)];
    let result = plugin
        .run_with(&["check-providers"], &env_refs(&env))
        .json();
    let claude = &by_id(&result)["claude"];
    assert_eq!(claude["state"], "signed_out");
    assert_eq!(
        claude["detail"],
        "Not logged in. Run claude auth login to authenticate."
    );
}

#[test]
fn a_cli_that_does_not_answer_is_unknown_after_the_timeout() {
    let plugin = Plugin::new();
    let path = fake_bin(
        plugin.folder.path(),
        &[(
            "claude",
            "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\nexec sleep 30\n",
        )],
    );
    let env = vec![
        ("PATH", path),
        ("GOLEM_TEST_CLI_CHECK_TIMEOUT", "1".to_string()),
    ];
    let started = Instant::now();
    let result = plugin
        .run_with(&["check-providers"], &env_refs(&env))
        .json();
    assert!(started.elapsed() < Duration::from_secs(20));
    let claude = &by_id(&result)["claude"];
    assert_eq!(claude["state"], "unknown");
    assert_eq!(
        claude["detail"],
        "`claude auth status --json` didn't answer in 1 s"
    );
}

// The sign-in stand-ins answer `--version` too, for the check that follows a sign-in.
fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const FAKE_CLAUDE: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo '2.1.314 (Claude Code)' && exit 0\necho \"Opening browser to sign in...\"\necho \"If the browser didn't open, visit: https://claude.com/cai/oauth/authorize?code=true&state=abc\"\nprintf \"Paste code here if prompted > \"\nread code\necho \"$code\" > \"$FAKE_OUT\"\necho \"Login successful.\"\n";
const FAKE_CODEX_FAILS: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo 'codex-cli 0.162.1' && exit 0\necho \"Starting local login server on http://localhost:1455\"\necho \"Error: login was not completed\" >&2\nexit 1\n";
const FAKE_CODEX_DEVICE: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo 'codex-cli 0.162.1' && exit 0\n[ \"$*\" = \"login --device-auth\" ] || exit 2\necho \"Follow these steps to sign in with ChatGPT using device code authorization:\"\necho\necho \"1. Open this link in your browser and sign in to your account\"\nprintf \"   \\033[94mhttps://auth.openai.com/codex/device\\033[0m\\n\"\necho\necho \"2. Enter this one-time code \\033[90m(expires in 15 minutes)\\033[0m\"\nprintf \"   \\033[94mBUT6-0M8K4\\033[0m\\n\"\nwhile [ ! -e \"$FAKE_OUT\" ]; do sleep 0.02; done\necho \"Successfully logged in\"\n";
const FAKE_WAITS: &str = "#!/bin/sh\n[ \"$1\" = --version ] && echo 'devin 3000.11.234 (0a1b2c3)' && exit 0\n[ \"$1\" = models ] && exit 0\necho \"Waiting for the browser...\"\nsleep 30\n";

/// A plugin whose claude, codex, and devin are the fake login scripts; their status commands
/// answer the provider check the same way, so it runs nothing real either.
fn clis(codex: &str) -> (Plugin, Vec<(&'static str, String)>) {
    let plugin = Plugin::new();
    let path = fake_bin(
        plugin.folder.path(),
        &[
            ("claude", FAKE_CLAUDE),
            ("codex", codex),
            ("devin", FAKE_WAITS),
        ],
    );
    let out = plugin
        .folder
        .path()
        .join("typed-code")
        .display()
        .to_string();
    (plugin, vec![("PATH", path), ("FAKE_OUT", out)])
}

fn sign_in_state(plugin: &Plugin) -> Value {
    std::fs::read_to_string(plugin.state().join("sign-in.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

/// Starts a confirmed sign-in in the background and waits until it is waiting.
fn start_sign_in(plugin: &Plugin, env: &[(&str, &str)], args: &[&str]) -> std::process::Child {
    let mut print = vec!["sign-in"];
    print.extend(args);
    print.push("--print");
    let fingerprint = plugin.run_with(&print, env).fingerprint();
    let mut run = vec!["sign-in"];
    run.extend(args);
    run.extend(["--expect", fingerprint.as_str()]);
    let child = plugin
        .command(&run, env)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn_locked()
        .unwrap();
    wait_for("the sign-in to wait", || {
        sign_in_state(plugin)["state"] == "waiting"
    });
    child
}

fn finished(child: std::process::Child) -> Value {
    let done = ran(child.wait_with_output().unwrap());
    done.json()
}

#[test]
fn codex_sign_in_confirms_with_the_warning_and_print_runs_nothing() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    let printed = plugin.run_with(&["sign-in", "--item", "codex", "--print"], &env);
    printed.fingerprint();
    let request: Value = serde_json::from_str(
        &std::fs::read_to_string(plugin.state().join("sign-in-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        request,
        json!({
            "action": "sign-in",
            "provider": "Codex",
            "runs": "codex login",
            "waits": "until the browser sign-in finishes, at most 10 min",
            "warning": "Starting sign-in removes the current Codex login, even if you cancel.",
        })
    );
    assert_eq!(sign_in_state(&plugin), Value::Null);
    assert_eq!(plugin.run(&["providers"]).json()["sign_in"], Value::Null);
}

#[test]
fn claude_sign_in_shows_the_link_takes_a_pasted_code_and_rechecks_providers() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    let child = start_sign_in(&plugin, &env, &["--item", "claude"]);
    wait_for("the login to ask for a code", || {
        sign_in_state(&plugin)["asks_for_code"] == true
    });
    let waiting = plugin.run(&["providers"]).json()["sign_in"].clone();
    assert_eq!(
        waiting["link"],
        "https://claude.com/cai/oauth/authorize?code=true&state=abc"
    );
    assert_eq!(waiting["state"], "waiting");
    let sent = plugin.run_with(
        &["sign-in-code", "--item", "claude", "--code", "abc123"],
        &env,
    );
    assert_eq!(sent.json(), json!({"format": 1, "sent": true}));
    let done = finished(child);
    assert_eq!(
        std::fs::read_to_string(plugin.folder.path().join("typed-code")).unwrap(),
        "abc123\n"
    );
    assert!(!plugin.state().join("sign-in-code").exists());
    assert_eq!(done["sign_in"]["state"], "signed_in");
    assert!(
        done["sign_in"]["message"]
            .as_str()
            .unwrap()
            .ends_with("Login successful.")
    );
    assert_eq!(done["providers"]["providers"].as_array().unwrap().len(), 4);
    assert_eq!(sign_in_state(&plugin)["state"], "signed_in");
}

#[test]
fn a_login_that_exits_non_zero_reads_as_failed_with_its_last_line() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    let fingerprint = plugin
        .run_with(&["sign-in", "--item", "codex", "--print"], &env)
        .fingerprint();
    for _ in 0..2 {
        let done = plugin
            .run_with(
                &["sign-in", "--item", "codex", "--expect", &fingerprint],
                &env,
            )
            .json();
        assert_eq!(done["sign_in"]["state"], "failed");
        assert_eq!(
            done["sign_in"]["message"],
            "codex login exited with 1: Error: login was not completed"
        );
    }
}

#[test]
fn cancel_stops_the_waiting_login() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    let child = start_sign_in(&plugin, &env, &["--item", "devin"]);
    let started = Instant::now();
    let cancelling = plugin.run_with(&["sign-in-cancel", "--item", "devin"], &env);
    assert_eq!(cancelling.json(), json!({"format": 1, "cancelling": true}));
    let done = finished(child);
    // The login waits 30 s, so a cancel that waited it out would take longer.
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(done["sign_in"]["state"], "cancelled");
    assert_eq!(done["sign_in"]["message"], "You cancelled the sign-in.");
}

#[test]
fn a_login_that_never_finishes_stops_at_the_timeout() {
    let (plugin, mut env) = clis(FAKE_CODEX_FAILS);
    env.push(("GOLEM_TEST_SIGN_IN_TIMEOUT", "0.3".into()));
    let env = env_refs(&env);
    let fingerprint = plugin
        .run_with(&["sign-in", "--item", "devin", "--print"], &env)
        .fingerprint();
    let done = plugin
        .run_with(
            &["sign-in", "--item", "devin", "--expect", &fingerprint],
            &env,
        )
        .json();
    assert_eq!(done["sign_in"]["state"], "timed_out");
    assert_eq!(
        done["sign_in"]["message"],
        "The sign-in didn't finish in 0 s."
    );
}

#[test]
fn a_pasted_code_is_written_for_its_owner_alone() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    // A sign-in waiting in this test's process, which reads no code, so the file stays to look at.
    plugin.write_state(
        "sign-in.json",
        &json!({"provider": "claude", "state": "waiting", "pid": std::process::id()}),
    );
    let mut send = plugin.command(
        &["sign-in-code", "--item", "claude", "--code", "abc123"],
        &env,
    );
    // SAFETY: umask(2) is async-signal-safe and touches only the child.
    unsafe {
        use std::os::unix::process::CommandExt;
        send.pre_exec(|| {
            libc::umask(0o022);
            Ok(())
        });
    }
    let sent = ran(send.output_locked().unwrap());
    assert_eq!(sent.json(), json!({"format": 1, "sent": true}));
    use std::os::unix::fs::PermissionsExt;
    let code = std::fs::metadata(plugin.state().join("sign-in-code")).unwrap();
    assert_eq!(code.permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_code_or_cancel_needs_a_waiting_sign_in_for_that_provider() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    let refused = plugin.run_with(&["sign-in-code", "--item", "claude", "--code", "abc"], &env);
    assert_eq!(refused.code, 1);
    assert!(
        refused
            .err
            .contains("No Claude sign-in is waiting for a code")
    );
    assert_eq!(
        plugin
            .run_with(&["sign-in-cancel", "--item", "codex"], &env)
            .code,
        1
    );
    assert!(!plugin.state().join("sign-in-code").exists());
    let spaced = plugin.run_with(&["sign-in-code", "--item", "claude", "--code", "a b"], &env);
    assert!(
        spaced
            .err
            .contains("Paste the code as one word, with no spaces.")
    );
}

#[test]
fn a_second_sign_in_is_refused_while_one_waits() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    let child = start_sign_in(&plugin, &env, &["--item", "devin"]);
    let fingerprint = plugin
        .run_with(&["sign-in", "--item", "claude", "--print"], &env)
        .fingerprint();
    let refused = plugin.run_with(
        &["sign-in", "--item", "claude", "--expect", &fingerprint],
        &env,
    );
    assert_eq!(refused.code, 1);
    assert!(refused.err.contains("Another sign-in is waiting"));
    plugin.run_with(&["sign-in-cancel", "--item", "devin"], &env);
    assert_eq!(finished(child)["sign_in"]["state"], "cancelled");
}

#[test]
fn a_sign_in_whose_process_is_gone_reads_as_stopped() {
    let plugin = Plugin::new();
    plugin.write_state(
        "sign-in.json",
        &json!({"provider": "claude", "state": "waiting", "pid": 999_999_999}),
    );
    let shown = plugin.run(&["providers"]).json();
    assert_eq!(shown["sign_in"]["state"], "stopped");
}

#[test]
fn codex_device_code_sign_in_shows_the_link_and_the_code() {
    let (plugin, env) = clis(FAKE_CODEX_DEVICE);
    let env = env_refs(&env);
    let child = start_sign_in(&plugin, &env, &["--item", "codex", "--device-auth"]);
    let request: Value = serde_json::from_str(
        &std::fs::read_to_string(plugin.state().join("sign-in.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(request["provider"], "codex");
    wait_for("the device code", || {
        sign_in_state(&plugin)["device_code"].is_string()
    });
    let waiting = sign_in_state(&plugin);
    assert_eq!(waiting["link"], "https://auth.openai.com/codex/device");
    assert_eq!(waiting["device_code"], "BUT6-0M8K4");
    assert_eq!(waiting["asks_for_code"], false);
    std::fs::write(plugin.folder.path().join("typed-code"), "entered").unwrap();
    assert_eq!(finished(child)["sign_in"]["state"], "signed_in");
}

#[test]
fn only_codex_signs_in_with_a_device_code() {
    let (plugin, env) = clis(FAKE_CODEX_FAILS);
    let env = env_refs(&env);
    let refused = plugin.run_with(
        &["sign-in", "--item", "claude", "--device-auth", "--print"],
        &env,
    );
    assert_eq!(refused.code, 1);
    assert!(
        refused
            .err
            .contains("Only Codex signs in with a device code")
    );
}

#[test]
fn a_cli_older_than_eevee_runs_is_outdated_with_eevees_message_and_its_status_never_runs() {
    let plugin = Plugin::new();
    let path = fake_bin(
        plugin.folder.path(),
        &[
            // Signed in, but older than eevee's minimum.
            (
                "devin",
                "#!/bin/sh\n[ \"$1\" = --version ] && echo 'devin 3000.11.1 (0a1b2c3)' && exit 0\n\
                 touch \"$0.ran\"\n",
            ),
            // Newer than eevee tested: a warning, which blocks nothing.
            (
                "codex",
                "#!/bin/sh\n[ \"$1\" = --version ] && echo 'codex-cli 1.0.0' && exit 0\n\
                 echo 'Logged in using ChatGPT'\n",
            ),
        ],
    );
    let env = vec![("PATH", path)];
    let result = plugin
        .run_with(&["check-providers"], &env_refs(&env))
        .json();
    let found = by_id(&result);
    assert_eq!(found["devin"]["state"], "outdated");
    assert_eq!(
        found["devin"]["detail"],
        "`devin` is version 3000.11.1, older than 3000.11.234, the oldest eevee runs: update devin"
    );
    assert!(!plugin.folder.path().join("bin/devin.ran").exists());
    assert_eq!(found["codex"]["state"], "signed_in");
    let blockers = plugin.run(&["status"]).json()["blockers"].clone();
    assert!(
        blockers
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| blocker["id"] == "devin-outdated"),
        "{blockers}"
    );
}
