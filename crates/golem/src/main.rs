//! Golem's single binary: Prompting Time's plugin actions, which print JSON, and the daemon that
//! runs experiments and hosts chats.

mod chat;
mod confirm;
mod daemon;
mod db;
mod experiments;
mod failure;
mod github_token;
#[cfg(test)]
mod page_types;
mod providers;
mod settings;
mod signin;
mod smol;
mod state;
mod status;
mod telemetry;
mod text;

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use golem_eval::canonical_json::{PRINTED, dumps};
use prompting_time_plugin::confirm::Mode;
use serde_json::Value;

use crate::failure::{Failure, Result};

#[derive(Parser, Debug)]
#[command(
    name = "golem",
    about = "Golem: hill-climb agent skills with experiments, as a Prompting Time plugin",
    after_help = "Exit codes: 1 for an error, 2 for a configuration error, 13 when a confirmed \
                  request changed. A confirmed action's last arguments are --print or --expect \
                  <fingerprint>."
)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand, Debug)]
enum Action {
    /// Prompting Time status format 2
    Status,
    /// Every experiment, newest first
    Experiments,
    /// Create an experiment folder (data/ and skills/) and a draft plan
    ExperimentNew {
        /// The question the experiment answers
        #[arg(long)]
        question: Option<String>,
    },
    /// Read an experiment's plan and its problems, or replace it given --revision and the plan
    ExperimentPlan {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
        /// The plan revision read; required with a new plan
        #[arg(long, requires = "plan")]
        revision: Option<i64>,
        /// The new plan as one JSON argument; relative paths resolve under its folder
        #[arg(requires = "revision")]
        plan: Option<String>,
    },
    /// Start a draft experiment whose plan is valid; the daemon runs it
    ExperimentStart {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
        /// The plan revision read
        #[arg(long)]
        revision: i64,
    },
    /// An experiment's plan, progress counts, newest events, and comparison
    ExperimentStatus {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
    },
    /// An experiment's comparison, verdict, accepted arms, most-disagreed items, leaderboard, and
    /// chart views
    ExperimentResults {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
    },
    /// Every call an experiment recorded, with its duration and finish time
    ExperimentCalls {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
    },
    /// Attach a chart view (Ditto's view JSON) to an experiment's result
    ExperimentViewAdd {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
        /// The view as one JSON argument
        view: String,
    },
    /// Remove a view an agent attached to an experiment's result
    ExperimentViewRemove {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
        #[arg(long = "view", value_name = "VIEW_ID")]
        view: String,
    },
    /// Cancel an experiment; the daemon stops its calls
    ExperimentCancel {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
    },
    /// Run a failed or cancelled experiment again, keeping its succeeded calls
    ExperimentResume {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
    },
    /// Install a finished experiment's arm as ~/.claude/skills/<name>/SKILL.md, backing up the
    /// skill's folder first
    SkillInstall {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
        #[arg(long)]
        arm: String,
        /// The skill's folder name under ~/.claude/skills
        #[arg(long)]
        name: String,
        /// Names the backup: ~/.claude/skill-backups/<date>-before-<label>/
        #[arg(long)]
        label: String,
    },
    /// Every chat with the hill-climb agent, newest first
    Chats,
    /// A page of the chats, newest activity first, for the chat's history
    ChatList {
        /// The most chats the page holds, 1 to 200
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// The cursor of the page before, its `next`
        #[arg(long)]
        before: Option<String>,
        /// Only chats whose title holds this, ignoring case
        #[arg(long)]
        query: Option<String>,
    },
    /// Create a chat with the hill-climb agent, in the harness the chat_harness setting names, or
    /// with --ai at its CLI's default model
    ChatNew {
        /// devin, claude, or codex
        #[arg(long)]
        ai: Option<String>,
    },
    /// A chat's messages, tool calls, approvals, and questions, its queue, its choice and level,
    /// and the experiments its agent created; with --limit, --before, or --after, only a window
    /// of its items, oldest first, with first_seq, has_older, has_newer, and total
    ChatRead {
        #[arg(long = "item", visible_alias = "chat", value_name = "CHAT_ID")]
        item: String,
        /// The most items to print, the newest (default 80, at most 500)
        #[arg(long)]
        limit: Option<usize>,
        /// Only items before this seq, an item's place in the chat from 0
        #[arg(long, value_name = "SEQ")]
        before: Option<u64>,
        /// Only items after this seq, the oldest first
        #[arg(long, value_name = "SEQ")]
        after: Option<u64>,
    },
    /// The models and efforts the chat's picker offers for an AI; --refresh reads them from its
    /// CLI now
    ChatChoices {
        /// devin, claude, or codex
        ai: String,
        #[arg(long)]
        refresh: bool,
    },
    /// Choose a chat's model, effort, and context budget, from its next message
    ChatChoose {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
        /// The choice as JSON, such as {"ai": "devin", "model": "swe-2-high"}
        choice: String,
    },
    /// Set the level a chat's agent runs at, full or ask, and chat_level, after Prompting
    /// Time's confirmation
    ChatLevel {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
        #[arg(value_parser = ["full", "ask"])]
        level: String,
    },
    /// Send the agent a message; the daemon runs its turn, or queues it while a turn runs
    ChatSend {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
        /// The message
        #[arg(allow_hyphen_values = true)]
        text: String,
    },
    /// Replace the text of a queued message the daemon hasn't sent
    ChatQueueEdit {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
        #[arg(long, value_name = "QUEUE_ID")]
        queue: String,
        /// The new message
        #[arg(allow_hyphen_values = true)]
        text: String,
    },
    /// Let a queue that Stop held go again
    ChatQueueResume {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
    },
    /// Drop a queued message the daemon hasn't sent
    ChatQueueRemove {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
        #[arg(long, value_name = "QUEUE_ID")]
        queue: String,
    },
    /// Run a queued message, or a new one, next: the daemon cancels the agent's turn, then sends it
    ChatSteer {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
        #[arg(long, value_name = "QUEUE_ID", conflicts_with = "text")]
        queue: Option<String>,
        /// The message, instead of --queue
        #[arg(allow_hyphen_values = true, required_unless_present = "queue")]
        text: Option<String>,
    },
    /// Answer the agent's waiting approval with one of its options, or its question, after
    /// Prompting Time's confirmation
    ChatApprove {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
        #[arg(long, value_name = "REQUEST_ID")]
        request: String,
        /// The approval's option
        #[arg(long, value_name = "OPTION_ID", conflicts_with = "answer")]
        option: Option<String>,
        /// With a reject-once option: what the agent gets as your next message
        #[arg(long = "guide", value_name = "TEXT", requires = "option")]
        guide: Option<String>,
        /// The question's answers, one per question in order
        #[arg(long = "answer", value_name = "TEXT")]
        answer: Vec<String>,
    },
    /// Stop the agent's turn, or drop a message the daemon hasn't sent
    ChatCancel {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
    },
    /// Delete a chat after Prompting Time's confirmation; its experiments stay
    ChatDelete {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
    },
    /// Run experiments and host chats until stopped (Prompting Time's start command, through
    /// bin/golem-run)
    Daemon,
    /// Serve a chat agent's Golem tools over MCP on stdin and stdout, for the chat EEVEE_CHAT_ID
    /// names (the agent's CLI starts it)
    Mcp,
    /// The last provider sign-in check and sign-in
    Providers,
    /// Check every provider's sign-in now
    CheckProviders,
    /// Run a provider CLI's login command
    SignIn {
        #[arg(long, value_parser = signin::PROVIDERS)]
        item: String,
        /// Codex only: sign in with a one-time code entered in any browser
        #[arg(long)]
        device_auth: bool,
    },
    /// Type a pasted code into the waiting sign-in
    SignInCode {
        #[arg(long, value_parser = signin::PROVIDERS)]
        item: String,
        #[arg(long)]
        code: String,
    },
    /// Stop the waiting sign-in
    SignInCancel {
        #[arg(long, value_parser = signin::PROVIDERS)]
        item: String,
    },
    /// Store the chat agent's read-only GitHub token, read from stdin, in the macOS Keychain
    SetGithubToken,
    /// Whether a GitHub token is stored, and whose it is by `gh api user`
    GithubTokenStatus,
    /// The plugin's settings
    GetSettings,
    /// Check and save changed settings
    SaveSettings {
        /// The changed settings as one JSON object
        changes: String,
    },
}

fn print_json(value: &Value) {
    println!("{}", dumps(value, &PRINTED));
}

/// `datetime.now(timezone.utc).isoformat()`: microseconds unless they are zero, and `+00:00`.
pub fn now_iso() -> String {
    let now = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::UTC);
    let format = if now.subsec_nanosecond() / 1000 == 0 {
        "%Y-%m-%dT%H:%M:%S+00:00"
    } else {
        "%Y-%m-%dT%H:%M:%S%.6f+00:00"
    };
    now.strftime(format).to_string()
}

/// Rewrites a file in the state folder, so Prompting Time's watcher tells the page and reads
/// status again.
pub fn notify_runs_changed() -> Result<()> {
    let path = state::state_dir().join("runs-changed");
    Ok(eevee_os::fs::write_atomic(
        &path,
        (now_iso() + "\n").as_bytes(),
        0o600,
    )?)
}

/// The actions `prompting-time-plugin.json` marks `confirm: true`, whose last arguments are
/// `--print` or `--expect <fingerprint>`.
const CONFIRMED: [&str; 7] = [
    "experiment-start",
    "experiment-resume",
    "skill-install",
    "chat-approve",
    "chat-delete",
    "chat-level",
    "sign-in",
];

/// Runs `action`; `mode` is the `--print` or `--expect` a confirmed action was given.
fn run(action: Action, mode: Option<Mode>) -> Result<()> {
    state::find_state_dir()?;
    let mode = || {
        mode.clone().ok_or_else(|| {
            Failure::Other("a confirmed action runs with --print or --expect".into())
        })
    };
    let settings = settings::load()?;
    settings::apply(&settings);
    let run_db = settings::run_db_path(&settings);
    match action {
        Action::Status => {
            let status = status::status(jiff::Timestamp::now())?;
            print_json(&serde_json::to_value(status).expect("a status encodes"));
        }
        Action::Experiments => print_json(&experiments::actions::list(&run_db)?),
        Action::ExperimentNew { question } => print_json(&experiments::actions::new_experiment(
            &run_db,
            question.as_deref(),
        )?),
        Action::ExperimentPlan {
            item,
            revision,
            plan,
        } => print_json(&experiments::actions::plan(
            &run_db,
            &item,
            plan.as_deref().zip(revision),
        )?),
        Action::ExperimentStart { item, revision } => {
            if let Some(found) = experiments::actions::start(&run_db, &item, revision, &mode()?)? {
                print_json(&found);
            }
        }
        Action::ExperimentStatus { item } => {
            print_json(&experiments::actions::status(&run_db, &item)?)
        }
        Action::ExperimentResults { item } => {
            print_json(&experiments::actions::results(&run_db, &item)?)
        }
        Action::ExperimentCalls { item } => {
            print_json(&experiments::actions::calls(&run_db, &item)?)
        }
        Action::ExperimentViewAdd { item, view } => {
            print_json(&experiments::views::add(&run_db, &item, &view)?)
        }
        Action::ExperimentViewRemove { item, view } => {
            print_json(&experiments::views::remove(&run_db, &item, &view)?)
        }
        Action::ExperimentCancel { item } => {
            print_json(&experiments::actions::cancel(&run_db, &item)?)
        }
        Action::ExperimentResume { item } => {
            if let Some(found) = experiments::actions::resume(&run_db, &item, &mode()?)? {
                print_json(&found);
            }
        }
        Action::SkillInstall {
            item,
            arm,
            name,
            label,
        } => {
            if let Some(found) =
                experiments::install::install(&run_db, &item, &arm, &name, &label, &mode()?)?
            {
                print_json(&found);
            }
        }
        Action::Chats => print_json(&chat::actions::list(&run_db)?),
        Action::ChatList {
            limit,
            before,
            query,
        } => print_json(&chat::actions::history(
            &run_db,
            limit,
            before.as_deref(),
            query.as_deref(),
        )?),
        Action::ChatNew { ai } => {
            print_json(&chat::actions::new_chat(&run_db, &settings, ai.as_deref())?)
        }
        Action::ChatChoices { ai, refresh } => print_json(&chat::actions::choices(&ai, refresh)?),
        Action::ChatChoose { item, choice } => {
            print_json(&chat::actions::choose(&run_db, &item, &choice)?)
        }
        Action::ChatLevel { item, level } => {
            if let Some(chat) = chat::actions::set_level(&run_db, &item, &level, &mode()?)? {
                print_json(&chat);
            }
        }
        Action::ChatRead {
            item,
            limit,
            before,
            after,
        } => {
            let window = (limit.is_some() || before.is_some() || after.is_some()).then(|| {
                eevee_chat::store::Window {
                    before,
                    after,
                    limit: limit.unwrap_or(eevee_chat::store::WINDOW_DEFAULT),
                }
            });
            print_json(&chat::actions::read(&run_db, &item, window)?)
        }
        Action::ChatSend { item, text } => print_json(&chat::actions::send(&run_db, &item, &text)?),
        Action::ChatQueueEdit { item, queue, text } => {
            print_json(&chat::actions::queue_edit(&run_db, &item, &queue, &text)?)
        }
        Action::ChatQueueResume { item } => {
            print_json(&chat::actions::queue_resume(&run_db, &item)?)
        }
        Action::ChatQueueRemove { item, queue } => {
            print_json(&chat::actions::queue_remove(&run_db, &item, &queue)?)
        }
        Action::ChatSteer { item, queue, text } => {
            let (queue, text) = (queue.as_deref(), text.as_deref());
            print_json(&chat::actions::steer(&run_db, &item, queue, text)?)
        }
        Action::ChatApprove {
            item,
            request,
            option,
            guide,
            answer,
        } => {
            let (option, guide) = (option.as_deref(), guide.as_deref());
            let answered =
                chat::actions::approve(&run_db, &item, &request, option, guide, answer, &mode()?)?;
            if let Some(chat) = answered {
                print_json(&chat);
            }
        }
        Action::ChatCancel { item } => print_json(&chat::actions::cancel(&run_db, &item)?),
        Action::ChatDelete { item } => chat::actions::delete(&run_db, &item, &mode()?)?,
        Action::Daemon => {
            let code = daemon::run(&run_db, &settings)?;
            if code != 0 {
                return Err(Failure::Silent(code));
            }
        }
        Action::Mcp => chat::tools::serve(&run_db)?,
        Action::Providers => {
            let mut check = providers::last_check();
            if let Some(map) = check.as_object_mut() {
                map.insert("sign_in".into(), providers::current_sign_in());
            }
            print_json(&check);
        }
        Action::CheckProviders => print_json(&providers::check_providers()?),
        Action::SignIn { item, device_auth } => {
            let text = signin::sign_in_request(&item, device_auth)?;
            if confirm::confirmed("sign-in", &text, &mode()?)? {
                print_json(&signin::sign_in(&item, device_auth)?);
            }
        }
        Action::SignInCode { item, code } => print_json(&signin::send_code(&item, &code)?),
        Action::SignInCancel { item } => print_json(&signin::cancel(&item)?),
        Action::SetGithubToken => eprintln!("{}", github_token::set_from_stdin()?),
        Action::GithubTokenStatus => println!("{}", github_token::status()?),
        Action::GetSettings => print_json(&settings),
        Action::SaveSettings { changes } => {
            let parsed: Value = serde_json::from_str(&changes).unwrap_or_default();
            // chat_level decides whether the chat's agent asks, so only the user changes it.
            if parsed.get("chat_level").is_some() && eevee_os::agent::started_by_agent() {
                return Err(failure::refused(
                    "A chat's agent started this; only the user changes chat_level, in Settings \
                     or on the chat's chip.",
                ));
            }
            let saved = settings::save(&changes)?;
            if parsed.get("chat_level").is_some()
                && chat::spec::chosen_level(&saved) == Ok(eevee::spec::Level::Ask)
            {
                chat::actions::tighten_all(&run_db)?;
            }
            print_json(&saved)
        }
    }
    Ok(())
}

/// The nearest `.env` in the binary's folder or one above it, such as the checkout's root above
/// `libexec/`, sets the variables the environment lacks, as Python's `load_dotenv()` did.
fn load_dotenv() {
    let Ok(binary) = std::env::current_exe() else {
        return;
    };
    if let Some(found) = binary
        .ancestors()
        .skip(1)
        .map(|folder| folder.join(".env"))
        .find(|file| file.is_file())
    {
        // python-dotenv skips what it can't parse; a bad file leaves the environment as it is.
        let _ = dotenvy::from_path(found);
    }
}

fn main() -> ExitCode {
    load_dotenv();
    let Ok(mut args) = std::env::args_os()
        .map(std::ffi::OsString::into_string)
        .collect::<std::result::Result<Vec<String>, _>>()
    else {
        eprintln!("golem: an argument isn't UTF-8");
        return ExitCode::from(2);
    };
    let confirm = args
        .get(1)
        .is_some_and(|action| CONFIRMED.contains(&action.as_str()))
        .then(|| prompting_time_plugin::confirm::parse(&mut args));
    let parsed = Cli::try_parse_from(&args);
    // `--help` explains a confirmed action too, though it has no --print or --expect.
    if let Err(error) = &parsed
        && !error.use_stderr()
    {
        error.exit();
    }
    let mode = match confirm.transpose() {
        Ok(mode) => mode,
        Err(refusal) => {
            eprintln!("{refusal}");
            return ExitCode::FAILURE;
        }
    };
    let cli = parsed.unwrap_or_else(|error| error.exit());
    match run(cli.action, mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            if !matches!(failure, failure::Failure::Silent(_)) {
                eprintln!("{failure}");
            }
            ExitCode::from(failure.exit_code() as u8)
        }
    }
}

#[cfg(test)]
mod tests {

    /// The example `.env` parses as `load_dotenv` reads it, with its commented-out variables
    /// turned on too, and sets only variables Golem or its libraries read.
    #[test]
    fn the_example_env_file_parses() {
        let example = include_str!("../../../examples/golem.env.example");
        let all_on: String = example
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(rest)
                    if rest.split_once('=').is_some_and(|(name, _)| {
                        !name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase() || c == '_')
                    }) =>
                {
                    rest
                }
                _ => line,
            })
            .map(|line| format!("{line}\n"))
            .collect();
        let names = |text: &str| -> Vec<String> {
            dotenvy::from_read_iter(text.as_bytes())
                .map(|pair| pair.unwrap().0)
                .collect()
        };
        assert_eq!(
            names(example),
            ["OTEL_EXPORTER_OTLP_ENDPOINT", "OTEL_EXPORTER_OTLP_HEADERS"]
        );
        assert_eq!(
            names(&all_on),
            [
                "GOLEM_RUN_DB",
                "EEVEE_CONFIG",
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "OTEL_EXPORTER_OTLP_HEADERS",
                "OTEL_SERVICE_NAME",
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "OTEL_EXPORTER_OTLP_TRACES_HEADERS",
                "OTEL_EXPORTER_OTLP_TIMEOUT",
            ]
        );
    }

    #[test]
    fn the_confirmed_actions_are_the_ones_the_manifest_marks() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../prompting-time-plugin.json")).unwrap();
        let mut marked: Vec<&str> = (manifest["actions"].as_array().unwrap().iter())
            .filter(|action| action["confirm"] == true)
            .map(|action| action["name"].as_str().unwrap())
            .collect();
        let mut confirmed = super::CONFIRMED.to_vec();
        marked.sort_unstable();
        confirmed.sort_unstable();
        assert_eq!(confirmed, marked);
    }
}
