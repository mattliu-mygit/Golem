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
use serde_json::Value;

use crate::failure::{Failure, Result};

#[derive(Parser, Debug)]
#[command(
    name = "golem",
    about = "Golem: hill-climb agent skills with experiments, as a Prompting Time plugin",
    after_help = "Exit codes: 1 for an error, 2 for a configuration error."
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
        #[command(flatten)]
        confirm: confirm::Flags,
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
    /// Set how a finished experiment's result is compared: a plan's compare block as one JSON argument
    ExperimentCompare {
        #[arg(long = "item", value_name = "EXPERIMENT_ID")]
        item: String,
        compare: String,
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
        #[command(flatten)]
        confirm: confirm::Flags,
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
        #[command(flatten)]
        confirm: confirm::Flags,
    },
    /// Every chat with the hill-climb agent, newest first
    Chats,
    /// Create a chat with the hill-climb agent, in the harness the chat_harness setting names
    ChatNew,
    /// A chat's messages, tool calls, approvals, and questions, its queue, and the experiments
    /// its agent created
    ChatRead {
        #[arg(long = "item", value_name = "CHAT_ID")]
        item: String,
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
        #[command(flatten)]
        confirm: confirm::Flags,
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
        #[command(flatten)]
        confirm: confirm::Flags,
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
        #[command(flatten)]
        confirm: confirm::Flags,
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
    state::write_atomic(
        &state::state_dir().join("runs-changed"),
        &(now_iso() + "\n"),
    )
}

fn run(action: Action) -> Result<()> {
    let settings = settings::load()?;
    settings::apply(&settings);
    let run_db = settings::run_db_path(&settings);
    match action {
        Action::Status => print_json(&status::status(jiff::Timestamp::now())?),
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
        Action::ExperimentStart {
            item,
            revision,
            confirm,
        } => {
            if let Some(found) = experiments::actions::start(&run_db, &item, revision, &confirm)? {
                print_json(&found);
            }
        }
        Action::ExperimentStatus { item } => {
            print_json(&experiments::actions::status(&run_db, &item)?)
        }
        Action::ExperimentResults { item } => {
            print_json(&experiments::actions::results(&run_db, &item)?)
        }
        Action::ExperimentCompare { item, compare } => print_json(
            &experiments::actions::set_compare(&run_db, &item, &compare)?,
        ),
        Action::ExperimentViewAdd { item, view } => {
            print_json(&experiments::views::add(&run_db, &item, &view)?)
        }
        Action::ExperimentViewRemove { item, view } => {
            print_json(&experiments::views::remove(&run_db, &item, &view)?)
        }
        Action::ExperimentCancel { item } => {
            print_json(&experiments::actions::cancel(&run_db, &item)?)
        }
        Action::ExperimentResume { item, confirm } => {
            if let Some(found) = experiments::actions::resume(&run_db, &item, &confirm)? {
                print_json(&found);
            }
        }
        Action::SkillInstall {
            item,
            arm,
            name,
            label,
            confirm,
        } => {
            if let Some(found) =
                experiments::install::install(&run_db, &item, &arm, &name, &label, &confirm)?
            {
                print_json(&found);
            }
        }
        Action::Chats => print_json(&chat::actions::list(&run_db)?),
        Action::ChatNew => print_json(&chat::actions::new_chat(&run_db, &settings)?),
        Action::ChatRead { item } => print_json(&chat::actions::read(&run_db, &item)?),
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
            confirm,
        } => {
            let (option, guide) = (option.as_deref(), guide.as_deref());
            let answered =
                chat::actions::approve(&run_db, &item, &request, option, guide, answer, &confirm)?;
            if let Some(chat) = answered {
                print_json(&chat);
            }
        }
        Action::ChatCancel { item } => print_json(&chat::actions::cancel(&run_db, &item)?),
        Action::ChatDelete { item, confirm } => chat::actions::delete(&run_db, &item, &confirm)?,
        Action::Daemon => {
            telemetry::init(&settings);
            let code = daemon::run(&run_db)?;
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
        Action::SignIn {
            item,
            device_auth,
            confirm,
        } => {
            let text = signin::sign_in_request(&item, device_auth)?;
            let what = format!("sign in to {}", providers::title(&item));
            if confirm::confirmed("sign-in", &text, &confirm, &what)? {
                print_json(&signin::sign_in(&item, device_auth)?);
            }
        }
        Action::SignInCode { item, code } => print_json(&signin::send_code(&item, &code)?),
        Action::SignInCancel { item } => print_json(&signin::cancel(&item)?),
        Action::SetGithubToken => eprintln!("{}", github_token::set_from_stdin()?),
        Action::GithubTokenStatus => println!("{}", github_token::status()?),
        Action::GetSettings => print_json(&settings),
        Action::SaveSettings { changes } => print_json(&settings::save(&changes)?),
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
    let cli = Cli::parse();
    state::migrate_legacy_state_dir();
    match run(cli.action) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            if !matches!(failure, failure::Failure::Silent(_)) {
                eprintln!("{failure}");
            }
            ExitCode::from(failure.exit_code() as u8)
        }
    }
}
