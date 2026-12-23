//! `set-github-token` and `github-token-status`, with stand-ins for `security` and `gh` first on
//! PATH, so no test touches the user's Keychain or GitHub. The Keychain is macOS's, so elsewhere
//! both refuse.

mod common;

use common::{Plugin, Ran};

const FAKE_SECURITY: &str = include_str!("fixtures/fake-security");
const TOKEN: &str = "github_pat_reader123";
/// A `gh` that answers `gh api user` as the user `reader` for TOKEN or for a classic token, and
/// fails like a bad token otherwise.
const FAKE_GH: &str = "#!/bin/sh\n\
    [ \"$1 $2\" = 'api user' ] || { echo \"fake gh: unexpected $*\" >&2; exit 2; }\n\
    case \"$GH_TOKEN\" in\n\
      github_pat_reader123|ghp_classic) echo '{\"login\": \"reader\", \"id\": 1}' ;;\n\
      *) echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1 ;;\n\
    esac\n";

struct World {
    plugin: Plugin,
    path: String,
}

impl World {
    fn new() -> World {
        let plugin = Plugin::new();
        let path = common::fake_bin(
            plugin.folder.path(),
            &[("security", FAKE_SECURITY), ("gh", FAKE_GH)],
        );
        World { plugin, path }
    }

    fn set(&self, input: &str) -> Ran {
        self.plugin
            .run_input(&["set-github-token"], &[("PATH", &self.path)], input)
    }

    fn status(&self) -> Ran {
        self.plugin
            .run_with(&["github-token-status"], &[("PATH", &self.path)])
    }

    /// Every `security` call's arguments.
    fn security_calls(&self) -> String {
        std::fs::read_to_string(self.plugin.folder.path().join("keychain/calls"))
            .unwrap_or_default()
    }
}

#[test]
#[cfg(target_os = "macos")]
fn a_token_piped_in_is_stored_off_the_command_line_and_status_says_whose_it_is() {
    let world = World::new();
    let set = world.set(&format!("{TOKEN}\nignored second line\n"));
    assert_eq!(set.code, 0, "stderr: {}", set.err);
    assert!(set.err.contains("Stored the GitHub token"), "{}", set.err);
    assert!(!set.out.contains(TOKEN) && !set.err.contains(TOKEN));
    let calls = world.security_calls();
    assert!(
        calls.contains("add-generic-password -U -s golem.github-read -a token -w"),
        "{calls}"
    );
    assert!(
        !calls.contains(TOKEN),
        "the token went on a command line: {calls}"
    );
    let stored = world
        .plugin
        .folder
        .path()
        .join("keychain/golem.github-read.token");
    assert_eq!(std::fs::read_to_string(stored).unwrap(), TOKEN);

    let status = world.status();
    assert_eq!(status.code, 0, "stderr: {}", status.err);
    assert_eq!(
        status.out.trim(),
        "A GitHub token is stored and works: gh signs in with it as reader."
    );
    assert!(!status.out.contains(TOKEN) && !status.err.contains(TOKEN));
}

#[test]
#[cfg(target_os = "macos")]
fn a_second_token_replaces_the_first() {
    let world = World::new();
    assert_eq!(world.set("github_pat_old\n").code, 0);
    assert_eq!(world.set(TOKEN).code, 0);
    assert_eq!(world.status().code, 0);
}

#[test]
#[cfg(target_os = "macos")]
fn an_empty_or_spaced_token_is_refused_and_nothing_is_stored() {
    let world = World::new();
    for input in ["", "\n", "github_pat_a b\n"] {
        let set = world.set(input);
        assert_eq!(set.code, 1, "{input:?}");
        assert!(set.err.contains("The token"), "{}", set.err);
    }
    assert_eq!(world.security_calls(), "");
}

#[test]
#[cfg(target_os = "macos")]
fn status_without_a_token_says_the_chat_uses_the_users_login() {
    let world = World::new();
    let status = world.status();
    assert_eq!(status.code, 1);
    assert!(
        status.err.contains("No GitHub token is stored"),
        "{}",
        status.err
    );
    assert!(status.err.contains("set-github-token"), "{}", status.err);
}

#[test]
#[cfg(target_os = "macos")]
fn status_with_a_token_gh_refuses_says_so() {
    let world = World::new();
    assert_eq!(world.set("github_pat_revoked\n").code, 0);
    let status = world.status();
    assert_eq!(status.code, 1);
    assert!(
        status.err.contains("`gh api user` with it failed")
            && status.err.contains("Bad credentials"),
        "{}",
        status.err
    );
    assert!(!status.err.contains("github_pat_revoked"));
}

#[test]
#[cfg(target_os = "macos")]
fn status_warns_that_a_classic_token_may_write() {
    let world = World::new();
    assert_eq!(world.set("ghp_classic\n").code, 0);
    let status = world.status();
    assert_eq!(status.code, 0, "stderr: {}", status.err);
    assert!(
        status.out.contains("isn't a fine-grained token"),
        "{}",
        status.out
    );
}

#[test]
#[cfg(not(target_os = "macos"))]
fn without_a_keychain_both_refuse_and_run_no_security() {
    let world = World::new();
    for ran in [world.set(&format!("{TOKEN}\n")), world.status()] {
        assert_eq!(ran.code, 1, "stderr: {}", ran.err);
        assert!(ran.err.contains("macOS Keychain"), "{}", ran.err);
    }
    assert_eq!(world.security_calls(), "");
}
