//! What the chat's agent is refused without asking, at every level: at `full`, the default, where
//! nothing asks (`chat_level`), these rules are all that stops the agent. README.md ("What the
//! chat's agent may not do") says why each group is here. The list is Whooper's
//! (`whooper-public/src/agent/deny.rs`) with Golem's own files added.
//!
//! The rules are of two kinds. A command is refused by the words it starts with, as each CLI's
//! rules match a command (Devin's `Exec(git push)`, Claude Code's `Bash(git push *)`). A file or
//! folder is refused to the CLI's own file-editing tools (Devin's `Write(...)`, Claude Code's
//! `Edit(...)`); neither CLI checks a shell command's paths against those rules, so a shell command
//! such as `rm -rf ~/.ssh` is stopped only when its words match a command rule. Deny rules beat
//! allow rules, so a folder holding something the agent must write can't be denied whole: Golem's
//! state is denied entry by entry, leaving `experiments`, where the agent writes datasets and
//! plans, and its own chat folder.
//!
//! Starting, resuming, and installing need the user's confirmation; `confirm::confirmed` refuses
//! them to an agent that runs without asking, by `GOLEM_CHAT_ASKS`, rather than a rule here.

use std::path::{Path, PathBuf};

/// The commands refused, by the words they start with.
const COMMANDS: &[&str] = &[
    // Running as another user.
    "sudo",
    "su",
    "doas",
    // Pushes, remote writes, and gh's named GitHub writes. The agent reads GitHub with gh, `gh
    // api` included, to build datasets, and holds the user's gh login, so `gh api <path> -f ...`,
    // which posts without naming its method first, still runs: a rule matches only the words a
    // command starts with, and refusing all of `gh api` would refuse the reads of review comments
    // that datasets are built from.
    "git push",
    "git remote add",
    "git remote set-url",
    "git config --global",
    "gh pr create",
    "gh pr merge",
    "gh pr comment",
    "gh pr review",
    "gh pr edit",
    "gh pr close",
    "gh pr reopen",
    "gh pr ready",
    "gh issue create",
    "gh issue comment",
    "gh issue edit",
    "gh issue close",
    "gh issue reopen",
    "gh issue delete",
    "gh issue transfer",
    "gh release",
    "gh repo create",
    "gh repo delete",
    "gh repo edit",
    "gh repo rename",
    "gh repo archive",
    "gh repo fork",
    "gh workflow run",
    "gh workflow enable",
    "gh workflow disable",
    "gh run cancel",
    "gh run rerun",
    "gh run delete",
    "gh secret",
    "gh variable",
    "gh label",
    "gh gist create",
    "gh gist edit",
    "gh gist delete",
    "gh auth",
    "gh api -X",
    "gh api --method",
    // Credentials, other machines, and the Mac's own settings and processes.
    "security",
    "ssh",
    "scp",
    "sftp",
    "osascript",
    "launchctl",
    "defaults write",
    "crontab",
    "chown",
    "pkill",
    "killall",
    // Deleting the home folder or the disk.
    "rm -rf /",
    "rm -rf ~",
    "rm -rf ~/",
    "rm -rf $HOME",
    // Installs outside the chat's folder.
    "brew",
    "npm install -g",
    "npm install --global",
    "npm i -g",
    "pip install --user",
    "pip3 install --user",
];

/// The files and folders under the home folder whose writes are refused: keys, the tools' config
/// (`~/.config`, and the agent CLIs' own folders, whose settings, hooks, and instructions load in
/// every later session), the Mac's settings, the shells' startup files, git's global config, and
/// the installed skills, which only `skill-install` writes. `~/.claude/projects`, where agents
/// keep memory notes, stays writable. A folder ends with `/`.
const HOME: &[&str] = &[
    ".ssh/",
    ".config/",
    "Library/",
    ".claude/skills/",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".claude/CLAUDE.md",
    ".claude/hooks/",
    ".claude/agents/",
    ".claude/commands/",
    ".claude/plugins/",
    ".claude.json",
    ".codex/",
    ".cursor/",
    ".gitconfig",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".bashrc",
    ".bash_profile",
    ".profile",
];

/// The state's entries the agent may write in: experiment folders, and `chats`, which holds its
/// own folder and is denied entry by entry (`CHATS`).
const WRITABLE_STATE: [&str; 2] = ["experiments", "chats"];
/// The state's entries denied even before they exist: the settings and the experiment archives.
const STATE_ALWAYS: [(&str, bool); 2] = [("settings.json", false), ("archives", true)];
/// The entries of `<state>/chats` that aren't a chat's folder: the sessions' transcripts and the
/// data folder that links Devin's login.
const CHATS: [&str; 2] = [".transcripts", ".devin-data"];
/// What SQLite and the daemon keep beside the run database.
const DB_SUFFIXES: [&str; 5] = ["", "-wal", "-shm", "-journal", ".daemon-lock"];

/// A path whose writes are refused: `~/`-relative or absolute, and whether it is a folder.
#[derive(Debug, PartialEq)]
struct Denied {
    path: String,
    folder: bool,
}

/// Where the rules point: Golem's state folder, the run database, and the chat's own folder.
pub struct Places {
    pub state: PathBuf,
    pub run_db: PathBuf,
    pub chat: PathBuf,
}

impl Places {
    /// The places of chat `id` as this process sees them, with the run database `settings`
    /// name.
    pub fn current(id: &str, settings: &serde_json::Value) -> Places {
        Places {
            state: crate::state::state_dir(),
            run_db: crate::settings::run_db_path(settings),
            chat: super::folder(id),
        }
    }

    /// HOME's paths; each of the state's entries but `experiments` and `chats`, and the chats'
    /// own entries; the run database and its companions; and the chat folder's `.claude` and
    /// `.devin`, the agent config its next session loads. Another chat's folder is not covered.
    fn paths(&self) -> Vec<Denied> {
        let absolute = |path: PathBuf, folder| Denied {
            path: path.display().to_string(),
            folder,
        };
        let mut paths: Vec<Denied> = HOME
            .iter()
            .map(|p| Denied {
                path: format!("~/{}", p.trim_end_matches('/')),
                folder: p.ends_with('/'),
            })
            .collect();
        let mut entries = entries(&self.state);
        for (name, folder) in STATE_ALWAYS {
            if !entries.iter().any(|(entry, _)| entry == name) {
                entries.push((name.into(), folder));
            }
        }
        entries.sort();
        paths.extend(
            entries
                .into_iter()
                .filter(|(name, _)| !WRITABLE_STATE.contains(&name.as_str()))
                .map(|(name, folder)| absolute(self.state.join(name), folder)),
        );
        let chats = self.state.join("chats");
        paths.extend(CHATS.map(|name| absolute(chats.join(name), true)));
        let db = self.run_db.display().to_string();
        for suffix in DB_SUFFIXES {
            let path = format!("{db}{suffix}");
            if !paths.iter().any(|p| p.path == path) {
                paths.push(Denied {
                    path,
                    folder: false,
                });
            }
        }
        // The chat folder's own agent config, which loads in its next session: .claude, where
        // Golem writes the claude preset's settings, and .devin, whose allow rules would let a
        // devin agent at ask stop asking.
        paths.push(absolute(self.chat.join(".claude"), true));
        paths.push(absolute(self.chat.join(".devin"), true));
        paths
    }
}

/// The names of folder's entries, each with whether it is a folder; none when it can't be read.
fn entries(folder: &Path) -> Vec<(String, bool)> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let folder = e.file_type().is_ok_and(|t| t.is_dir());
            (e.file_name().to_string_lossy().into_owned(), folder)
        })
        .collect()
}

/// The rules in Devin's syntax: `Exec(sudo)` refuses each command that starts with `sudo`. They
/// go to eevee's `DevinOptions::reject`, whose hook tells the agent no and lets its turn go on; a
/// call a deny rule alone names ends the turn with no answer.
pub fn devin(places: &Places) -> Vec<String> {
    let commands = COMMANDS.iter().map(|c| format!("Exec({c})"));
    let paths = places.paths().into_iter().map(|p| match p.folder {
        true => format!("Write({}/**)", p.path),
        false => format!("Write({})", p.path),
    });
    commands.chain(paths).collect()
}

/// The rules in Claude Code's syntax. `Bash(sudo *)` refuses each command that starts with the
/// word `sudo`, and Claude Code checks each command of a compound one, such as `cd x && sudo y`;
/// `Bash(sudo)` refuses the word alone. An absolute path starts with `//`.
pub fn claude(places: &Places) -> Vec<String> {
    let commands = COMMANDS
        .iter()
        .flat_map(|c| [format!("Bash({c})"), format!("Bash({c} *)")]);
    let paths = places.paths().into_iter().map(|p| {
        let path = match p.path.starts_with('/') {
            true => format!("/{}", p.path),
            false => p.path,
        };
        match p.folder {
            true => format!("Edit({path}/**)"),
            false => format!("Edit({path})"),
        }
    });
    commands.chain(paths).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(root: &Path) -> Places {
        let state = root.join("golem");
        for folder in [
            "experiments/exp-1",
            "chats/c1",
            "chats/.devin-data",
            "locks",
        ] {
            std::fs::create_dir_all(state.join(folder)).unwrap();
        }
        std::fs::write(state.join("provider-owner"), "x").unwrap();
        Places {
            chat: state.join("chats/c1"),
            state,
            run_db: root.join("db/runs.db"),
        }
    }

    #[test]
    fn devin_is_denied_the_commands_golems_state_the_run_database_and_the_installed_skills() {
        let root = tempfile::tempdir().unwrap();
        let places = places(root.path());
        let s = places.state.display();
        let db = places.run_db.display();
        let rules = devin(&places);
        for rule in [
            "Exec(sudo)".to_string(),
            "Exec(git push)".into(),
            "Exec(gh pr merge)".into(),
            "Exec(security)".into(),
            "Exec(ssh)".into(),
            "Exec(osascript)".into(),
            "Exec(launchctl)".into(),
            "Exec(defaults write)".into(),
            "Exec(crontab)".into(),
            "Exec(pkill)".into(),
            "Exec(rm -rf ~)".into(),
            "Exec(brew)".into(),
            "Exec(npm install -g)".into(),
            "Write(~/.ssh/**)".into(),
            "Write(~/.config/**)".into(),
            "Write(~/Library/**)".into(),
            "Write(~/.claude/skills/**)".into(),
            "Write(~/.claude/settings.json)".into(),
            "Write(~/.claude/CLAUDE.md)".into(),
            "Write(~/.claude/hooks/**)".into(),
            "Write(~/.claude.json)".into(),
            "Write(~/.codex/**)".into(),
            "Write(~/.cursor/**)".into(),
            "Write(~/.zshrc)".into(),
            "Write(~/.gitconfig)".into(),
            // The settings and archives before they exist, and each other entry of the state.
            format!("Write({s}/settings.json)"),
            format!("Write({s}/archives/**)"),
            format!("Write({s}/locks/**)"),
            format!("Write({s}/provider-owner)"),
            format!("Write({s}/chats/.transcripts/**)"),
            format!("Write({s}/chats/.devin-data/**)"),
            format!("Write({s}/chats/c1/.claude/**)"),
            format!("Write({s}/chats/c1/.devin/**)"),
            format!("Write({db})"),
            format!("Write({db}-wal)"),
            format!("Write({db}.daemon-lock)"),
        ] {
            assert!(rules.contains(&rule), "no {rule} in {rules:#?}");
        }
        // The experiment folders and the chat's own folder stay writable.
        for rule in [
            format!("Write({s}/experiments/**)"),
            format!("Write({s}/chats/**)"),
            format!("Write({s}/chats/c1/**)"),
        ] {
            assert!(!rules.contains(&rule), "{rule} in {rules:#?}");
        }
        // What the agent routinely runs stays allowed.
        for rule in ["Exec(git)", "Exec(gh)", "Exec(rm)", "Exec(npm install)"] {
            assert!(!rules.iter().any(|r| r == rule), "{rule} in {rules:#?}");
        }
    }

    #[test]
    fn a_run_database_in_the_state_is_denied_once() {
        let root = tempfile::tempdir().unwrap();
        let mut places = places(root.path());
        places.run_db = places.state.join("runs.db");
        std::fs::write(&places.run_db, "").unwrap();
        let rule = format!("Write({})", places.run_db.display());
        let rules = devin(&places);
        assert_eq!(
            rules.iter().filter(|r| **r == rule).count(),
            1,
            "{rules:#?}"
        );
    }

    #[test]
    fn claude_is_denied_the_same_in_its_own_syntax() {
        let root = tempfile::tempdir().unwrap();
        let places = places(root.path());
        let s = places.state.display();
        let rules = claude(&places);
        for rule in [
            "Bash(sudo)".to_string(),
            "Bash(sudo *)".into(),
            "Bash(git push *)".into(),
            "Bash(rm -rf / *)".into(),
            "Edit(~/.ssh/**)".into(),
            "Edit(~/.claude/skills/**)".into(),
            format!("Edit(/{s}/settings.json)"),
            format!("Edit(/{s}/chats/c1/.claude/**)"),
        ] {
            assert!(rules.contains(&rule), "no {rule} in {rules:#?}");
        }
    }
}
