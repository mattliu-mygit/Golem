//! `status`: Prompting Time's status format 2 (ported from `tests/plugin/test_status.py`).

mod common;

use common::*;
use serde_json::{Value, json};

const MANIFEST: &str = include_str!("../../../prompting-time-plugin.json");

/// Whether `status` fits Prompting Time's status format 2.
fn fits(status: &Value) -> bool {
    let schema: Value = serde_json::from_str(prompting_time_plugin::schemas::STATUS_V2).unwrap();
    jsonschema::validator_for(&schema).unwrap().is_valid(status)
}

#[test]
fn status_lists_no_items_and_fits_the_manifest() {
    let plugin = Plugin::new();
    plugin.sql(
        "INSERT INTO runs (run_id, status, created_at) VALUES ('run-1', 'judging', '2026-11-05T22:00:00+00:00')",
    );
    let printed = plugin.run(&["status"]).json();
    assert!(fits(&printed), "{printed}");
    assert_eq!(
        printed,
        json!({
            "format": 2, "agent": {"words": "Idle", "dot": "idle"}, "blockers": [], "items": [],
            "truncated": false,
        })
    );
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap();
    assert_eq!(manifest["status"]["format"], 2);
    assert!(!manifest["status"]["groups"].as_array().unwrap().is_empty());
}

fn save_check(plugin: &Plugin, hours_ago: i64, providers: Value) {
    let checked_at = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(hours_ago);
    plugin.write_state(
        "providers.json",
        &json!({"format": 1, "checked_at": checked_at.to_string(), "providers": providers}),
    );
}

#[test]
fn a_recent_check_that_found_providers_signed_out_blocks_every_experiment() {
    let plugin = Plugin::new();
    save_check(
        &plugin,
        1,
        json!([
            {"id": "codex", "title": "Codex", "state": "signed_out", "detail": "Not logged in"},
            {"id": "claude", "title": "Claude", "state": "signed_in", "detail": null},
            {"id": "devin", "title": "Devin", "state": "not_installed", "detail": null},
        ]),
    );
    let printed = plugin.run(&["status"]).json();
    assert!(fits(&printed), "{printed}");
    assert_eq!(
        printed["blockers"],
        json!([
            {"id": "codex-signed-out", "title": "Codex is signed out", "dot": "error", "route": "/providers", "action": "check-providers"},
        ])
    );
    assert_eq!(
        printed["agent"],
        json!({"words": "Idle · Codex is signed out", "dot": "error"})
    );
}

#[test]
fn a_recent_check_that_found_a_cli_too_old_for_eevee_blocks_every_experiment() {
    let plugin = Plugin::new();
    save_check(
        &plugin,
        1,
        json!([
            {"id": "devin", "title": "Devin", "state": "outdated",
             "detail": "`devin` is version 3000.11.1, older than 3000.11.234, the oldest eevee runs: update devin"},
            {"id": "claude", "title": "Claude", "state": "signed_in", "detail": null},
        ]),
    );
    let printed = plugin.run(&["status"]).json();
    assert_eq!(
        printed["blockers"],
        json!([
            {"id": "devin-outdated", "title": "Devin needs an update", "dot": "error", "route": "/providers", "action": "check-providers"},
        ])
    );
}

#[test]
fn a_check_older_than_a_day_blocks_nothing() {
    let plugin = Plugin::new();
    save_check(
        &plugin,
        25,
        json!([{"id": "codex", "title": "Codex", "state": "signed_out", "detail": null}]),
    );
    assert_eq!(plugin.run(&["status"]).json()["blockers"], json!([]));
}

#[test]
fn providers_prints_the_last_check_and_a_dead_sign_in_as_stopped() {
    let plugin = Plugin::new();
    assert_eq!(
        plugin.run(&["providers"]).json(),
        json!({"format": 1, "checked_at": null, "providers": [], "sign_in": null})
    );
    plugin.write_state(
        "sign-in.json",
        &json!({"provider": "codex", "state": "waiting", "pid": 999_999_999}),
    );
    let sign_in = &plugin.run(&["providers"]).json()["sign_in"];
    assert_eq!(
        *sign_in,
        json!({"provider": "codex", "state": "stopped", "pid": 999_999_999, "message": "The sign-in stopped without finishing."})
    );
}
