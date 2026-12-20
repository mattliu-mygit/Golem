//! The daemon's side of a chat: a thread per claimed chat, which runs the chat's harness through
//! an eevee session and relays between its agent and the run database.
//!
//! ```text
//! start: an eevee session (`Session::resume` of the chat's ACP session, else `Session::start`)
//!        of the harness in <state>/chats/<id>/ with GOLEM_CHAT_ID set; a new session's first
//!        prompt carries the hill-climb skill before the user's text (the spec's system prompt)
//! turn:  waiting → running; `Session::turn`; its events become items; an approval, or a
//!        question, becomes a waiting permission, plan, or question item and the chat
//!        needs_you, until chat-approve saves the answer and the thread passes it on
//!        (`Turn::respond`); cancelling (chat-cancel or chat-steer) interrupts the turn, which
//!        answers waiting requests cancelled; the turn's end: idle, or waiting again with the
//!        front queued message as the next turn, which runs at once
//! delete: deleting (chat-delete) cancels a turn as cancelling does; once it ends, the session
//!        stops and the chat's rows and folders are deleted
//! ```
//!
//! eevee speaks ACP with the harness, answers what the client doesn't offer, and stops an agent
//! that doesn't end its turn within 30 s of a cancel. The session stays up between turns and
//! stops after IDLE_LIMIT without one, or with the daemon; the next turn starts it again and
//! loads the session. A harness that exits, an agent that stops answering, or a daemon that stops
//! ends the turn with an error item; a harness that exited between turns is started again for
//! the next one.
//!
//! The agent works with its own tools, login, and the daemon's environment (without Devin
//! Desktop's ACP_BACKEND and WINDSURF_EXT_HOST_PID, as Whooper runs Devin), passed as the spec's
//! `additions.env` over eevee's minimal environment: it is the user's agent, which builds
//! datasets with `gh` and its own tools. A read-only GitHub token stored with `set-github-token`
//! goes in as `GH_TOKEN`, so its `gh` reads with that token rather than the user's login; without
//! one, the daemon warns once per start, and one it can't read stops the chat's start. It runs at the level `Harness::level` gives the
//! `chat_level` setting, read as the harness starts: at `full`, the default, nothing asks and
//! Golem's deny list (`super::deny`) is all that stops it; at `ask` it asks in the chat before
//! what its mode needs permission for. `GOLEM_CHAT_ASKS` tells the Golem it runs whether the
//! harness asks first (`Harness::asks_first`), so a confirmed action refuses an agent that
//! doesn't (`confirm::confirmed`). eevee keeps each session's transcript in
//! `<state>/chats/.transcripts/<id>/`, deleted with the chat.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use eevee::error::{Error, Kind};
use eevee::events::{ApprovalKind, ApprovalOption, EndReason, Event, StepStatus, ToolKind};
use eevee::session::{Answer, Session, Turn};
use eevee::spec::{
    Additions, Agent, DevinOptions, Level, Login, Placement, Profile, RunSpec, Settings,
};
use serde_json::{Value, json};

use super::deny::{self, Places};
use super::harness::{self, Harness};
use super::{Chat, ChatStore, finish_delete, folder, transcripts};
use crate::db::StoreError;

/// What a new session's first prompt carries before the user's text.
const SKILL: &str = include_str!("../../../../skills/hill-climb/SKILL.md");
/// How to write a chart in a reply, after the skill. A copy of solid-ditto's `AGENT_GUIDE`
/// (`solid-ditto/viz`), which the page's chat draws with; copy it again when the page moves to
/// a solid-ditto whose view format changed.
const VIEW_GUIDE: &str = include_str!("view_guide.md");
const POLL: Duration = Duration::from_millis(250);
/// How long a harness stays up without a turn; the next turn starts it again and loads the
/// session.
const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);
/// The daemon's variables the harness doesn't get.
const WITHHELD: [&str; 3] = ["ACP_BACKEND", "WINDSURF_EXT_HOST_PID", "HOME"];
/// What a Cursor question asks past its first, which the page can't answer.
const LATER_QUESTIONS: &str =
    "Only the first question can be answered here; answer these in your next message:";

/// Why a turn ended so that the harness must stop: the error item's text.
struct Halt(String);

impl From<String> for Halt {
    fn from(text: String) -> Self {
        Halt(text)
    }
}

impl From<StoreError> for Halt {
    fn from(error: StoreError) -> Self {
        Halt(error.to_string())
    }
}

/// An eevee message as an item's sentence: capitalized, with a full stop.
fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Records a notice in the chat; a failure to record it never stops the chat.
fn note(store: &ChatStore, id: &str, text: &str) {
    if let Err(error) = store.add_item(id, "error", &json!({"text": text})) {
        eprintln!("golem daemon: chat {id}: {error}");
    }
}

/// The data folder the chats' Devin runs with: `<state>/chats/.devin-data`, holding a link to the
/// user's Devin login so the agent signs in as the user.
fn devin_data() -> Result<PathBuf, String> {
    let data = crate::state::state_dir().join("chats").join(".devin-data");
    let login = data.join("devin").join("credentials.toml");
    let user_data = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or("HOME isn't set, so Golem can't find Devin's login")?;
    let source = user_data.join("devin").join("credentials.toml");
    std::fs::create_dir_all(login.parent().expect("the login has a folder"))
        .map_err(|error| format!("Couldn't create {}: {error}", data.display()))?;
    if std::fs::read_link(&login).ok().as_deref() != Some(source.as_path()) {
        let _ = std::fs::remove_file(&login);
        std::os::unix::fs::symlink(&source, &login).map_err(|error| {
            format!(
                "Couldn't link Devin's login into {}: {error}",
                data.display()
            )
        })?;
    }
    Ok(data)
}

/// What a new session's first prompt opens with: the skill and the chart guide.
fn preamble() -> String {
    let golem = std::env::current_exe()
        .map_or_else(|_| "bin/golem".into(), |path| path.display().to_string());
    format!(
        "You are the agent in the chat on Golem's Hill climbs page, and the user writes to \
         you there. Follow the skill below. Run `golem` as {golem}; the experiments you \
         create from this chat show beside it.\n\n{SKILL}\n\n# Showing charts\n\nThe \
         chat draws the charts you write in your replies compact, and Maximize opens one \
         drawn full.\n\n{VIEW_GUIDE}"
    )
}

/// The variables the harness runs with on top of eevee's minimal environment: the daemon's,
/// without Devin Desktop's and HOME (eevee's own), then the harness's own, Devin's data folder
/// for the devin preset, the stored read-only GitHub token as `GH_TOKEN` (`crate::github_token`),
/// the chat's ID, and whether the harness asks before each command.
fn harness_env(
    harness: &Harness,
    id: &str,
    level: Level,
) -> Result<BTreeMap<String, String>, String> {
    let mut env: BTreeMap<String, String> = eevee::env::process_env()
        .into_iter()
        .filter(|(key, _)| !WITHHELD.contains(&key.as_str()))
        .collect();
    env.extend(harness.env.clone());
    if harness.name == "devin" {
        // Devin keeps its sessions in its data folder, which Devin Desktop lists as recents; a
        // data folder of the chats' own keeps them out of that list, with only the login linked.
        env.insert("XDG_DATA_HOME".into(), devin_data()?.display().to_string());
    }
    match crate::github_token::stored() {
        Ok(Some(token)) => {
            env.insert("GH_TOKEN".into(), token);
        }
        Ok(None) => warn_github_login(),
        // A token stored but unreadable, such as in a locked Keychain, stops the chat rather
        // than giving its agent the user's login, which can write.
        Err(error) => return Err(format!("Couldn't read the chat's GitHub token: {error}")),
    }
    env.insert("GOLEM_CHAT_ID".into(), id.into());
    let asks = if harness.asks_first(level) { "1" } else { "0" };
    env.insert(crate::confirm::CHAT_ASKS.into(), asks.into());
    Ok(env)
}

/// The eevee spec a chat's session runs: its harness at the level `chat_level` gives it, with the
/// user's settings and Golem's deny list, in the chat's folder, with no turn timeout.
fn spec(harness: &Harness, id: &str) -> Result<RunSpec, String> {
    let workdir = folder(id);
    std::fs::create_dir_all(&workdir)
        .map_err(|error| format!("Couldn't create {}: {error}", workdir.display()))?;
    let settings = crate::settings::load().map_err(|error| error.to_string())?;
    let level = harness.level(harness::chosen_level(&settings)?);
    let places = Places::current(id, &settings);
    let agent = match harness.agent() {
        Agent::Devin { model, options } => Agent::Devin {
            model,
            options: DevinOptions {
                reject: deny::devin(&places),
                ..options
            },
        },
        agent => agent,
    };
    if harness.name == "claude" {
        claude_settings(&workdir, level, &places)?;
    }
    if level == Level::Full {
        warn_full();
    }
    Ok(RunSpec {
        agent,
        profile: Profile {
            level,
            settings: Settings::User,
            folders: Vec::new(),
            network: true,
            web: true,
            effort: None,
            keep_session: true,
        },
        workdir,
        placement: Placement::Local,
        login: Login::Stored,
        additions: Additions {
            env: harness_env(harness, id, level)?,
            ..Additions::default()
        },
        system_prompt: Some(preamble()),
        answer_schema: None,
        resume: None,
        // A turn too long to have a deadline: a chat's turn runs until it ends or is cancelled.
        timeout: Duration::MAX,
        transcript_dir: transcripts(id),
        // The user's own setting, chat_level, chose full on this Mac.
        allow_full_locally: level == Level::Full,
        parent_env: None,
        before: Vec::new(),
        services: Vec::new(),
        after: Vec::new(),
    })
}

/// Writes the claude preset's mode and deny list where its adapter reads them, the chat folder's
/// `.claude/settings.local.json`: eevee runs the adapter as a custom ACP command, which it can't
/// set a mode or rules for. The adapter starts a new session in the settings' `defaultMode`
/// (bypassPermissions at full, default, which asks, at ask) and a loaded one in the mode it last
/// ran in; Claude Code adds the deny rules to the user's own.
fn claude_settings(workdir: &std::path::Path, level: Level, places: &Places) -> Result<(), String> {
    let mode = match level {
        Level::Full => "bypassPermissions",
        _ => "default",
    };
    let settings = json!({"permissions": {"defaultMode": mode, "deny": deny::claude(places)}});
    let path = workdir.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(path.parent().expect("the settings have a folder"))
        .and_then(|()| {
            std::fs::write(
                &path,
                serde_json::to_string_pretty(&settings).expect("JSON") + "\n",
            )
        })
        .map_err(|error| format!("Couldn't write {}: {error}", path.display()))
}

/// Says on the daemon's error output, once per daemon start, that a chat runs at full, as its
/// first harness at full starts.
fn warn_full() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        eprintln!(
            "golem daemon: warning: the chat's agent runs at full, where nothing asks, with \
             Golem's deny list (Devin in bypass mode, Claude in bypassPermissions mode); set \
             chat_level = \"ask\" to be asked instead"
        )
    });
}

/// Says on the daemon's error output, once per daemon start, that no read-only GitHub token is
/// stored, so the chat's agent's `gh` can write as the user. The chat still runs, since its agent
/// builds datasets with `gh`.
fn warn_github_login() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        eprintln!(
            "golem daemon: warning: no read-only GitHub token is stored, so the chat's agent \
             uses your full GitHub login, which can write; store one with `golem \
             set-github-token`"
        )
    });
}

/// Why the harness couldn't start or open a session, for the chat.
fn start_failure(harness: &Harness, error: &Error) -> String {
    match error.kind {
        Kind::CliMissing => format!(
            "Couldn't start the {} harness ({}): {}",
            harness.name,
            harness.command.join(" "),
            error.message
        ),
        _ => sentence(&error.message),
    }
}

/// Starts the chat's harness and opens its session: the chat's own when the agent loads it,
/// else a new one, which the chat keeps, with a note that the earlier messages are gone.
///
/// Any failure to resume starts a new session, as Golem's own ACP client did when
/// `session/load` failed or the agent couldn't load sessions, except a harness that isn't
/// installed (`CliMissing`), which can't start one either. A refusal of the spec itself refuses
/// the new session the same way, so its error is the turn's and no note is written: the note
/// goes in only once a new session is open.
fn start(store: &ChatStore, chat: &Chat) -> Result<Session, String> {
    let id = &chat.chat_id;
    let harness = Harness::from_setting(&chat.harness)?;
    let spec = spec(&harness, id)?;
    let mut unloaded = None;
    if let Some(session) = &chat.acp_session_id {
        match Session::resume(&spec, session) {
            Ok(resumed) => return Ok(resumed),
            Err(error) if error.kind == Kind::CliMissing => {
                return Err(start_failure(&harness, &error));
            }
            Err(error) => unloaded = Some(error),
        }
    }
    let session = Session::start(&spec).map_err(|error| start_failure(&harness, &error))?;
    store
        .set_session(id, session.id())
        .map_err(|error| error.to_string())?;
    if let Some(error) = unloaded {
        note(store, id, &unloaded_note(&error.message));
    }
    Ok(session)
}

/// The note for a chat whose session didn't load because of `why`.
fn unloaded_note(why: &str) -> String {
    let why = sentence(why);
    format!(
        "{}, so this message starts a new session without the earlier messages.",
        why.trim_end_matches(['.', '!', '?'])
    )
}

/// A tool kind as the page names it.
fn tool_kind(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Search => "search",
        ToolKind::Execute => "execute",
        ToolKind::Fetch => "fetch",
        ToolKind::Think => "think",
        _ => "other",
    }
}

/// A tool step's status as the page names it (ACP's).
fn tool_status(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Pending => "pending",
        StepStatus::Running => "in_progress",
        StepStatus::Completed => "completed",
        StepStatus::Failed => "failed",
    }
}

fn approval_kind(kind: ApprovalKind) -> &'static str {
    match kind {
        ApprovalKind::AllowOnce => "allow_once",
        ApprovalKind::AllowAlways => "allow_always",
        ApprovalKind::RejectOnce => "reject_once",
        ApprovalKind::RejectAlways => "reject_always",
    }
}

/// A request waiting for the user's answer: its item's seq, its request ID, and its item's kind
/// (permission, question, or plan).
struct Pending {
    seq: i64,
    request: String,
    kind: &'static str,
}

/// Writes one turn's events as items: each agent message into one item, each tool call into one
/// item that its updates rewrite, and each request the user answers into a waiting item.
struct Relay<'a> {
    store: &'a ChatStore,
    id: &'a str,
    /// The message being written: its ID, its item, and its text so far.
    text: Option<(String, i64, String)>,
    /// Each tool call's item and fields, by tool call ID.
    tools: HashMap<String, (i64, Value)>,
    /// The requests waiting for the user's answer.
    pending: Vec<Pending>,
}

impl Relay<'_> {
    /// Writes `event`; the turn's end, how it ended and why, for TurnEnded.
    fn event(&mut self, event: Event) -> Result<Option<(EndReason, Option<String>)>, StoreError> {
        match event {
            Event::MessageDelta { message_id, text } => match &mut self.text {
                Some((open, seq, held)) if *open == message_id => {
                    held.push_str(&text);
                    self.store.set_item(self.id, *seq, &json!({"text": held}))?;
                }
                _ => {
                    let seq = self
                        .store
                        .add_item(self.id, "agent", &json!({"text": text}))?;
                    self.text = Some((message_id, seq, text));
                }
            },
            Event::Message { message_id, text } => match self.text.take() {
                Some((open, seq, held)) if open == message_id => {
                    if held != text {
                        self.store.set_item(self.id, seq, &json!({"text": text}))?;
                    }
                }
                _ if !text.is_empty() => {
                    self.store
                        .add_item(self.id, "agent", &json!({"text": text}))?;
                }
                _ => {}
            },
            Event::ToolStep {
                step_id,
                kind,
                title,
                status,
                ..
            } => {
                self.text = None;
                let fields = [
                    ("title", title),
                    ("tool_kind", tool_kind(kind).to_string()),
                    ("status", tool_status(status).to_string()),
                ];
                if let Some((seq, item)) = self.tools.get_mut(&step_id) {
                    let before = item.clone();
                    for (field, value) in fields {
                        item[field] = json!(value);
                    }
                    if *item != before {
                        self.store.set_item(self.id, *seq, item)?;
                    }
                } else {
                    let mut item = json!({"tool_call_id": step_id});
                    for (field, value) in fields {
                        item[field] = json!(value);
                    }
                    let seq = self.store.add_item(self.id, "tool", &item)?;
                    self.tools.insert(step_id, (seq, item));
                }
            }
            Event::ApprovalRequested {
                request_id,
                title,
                options,
                plan,
                ..
            } => {
                let kind = if plan.is_some() { "plan" } else { "permission" };
                let options: Vec<Value> = options
                    .iter()
                    .map(
                        |ApprovalOption {
                             option_id,
                             label,
                             kind,
                         }| {
                            json!({"option_id": option_id, "name": label,
                               "kind": approval_kind(*kind)})
                        },
                    )
                    .collect();
                let mut item = json!({"request_id": request_id, "title": title,
                                      "options": options, "status": "waiting"});
                if let Some(plan) = plan.filter(|plan| !plan.is_empty()) {
                    item["text"] = json!(plan);
                }
                self.ask(kind, request_id, &item)?;
            }
            Event::QuestionAsked {
                request_id,
                questions,
            } => {
                let first = questions.first();
                let title = first
                    .map(|question| question.question.clone())
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| "The agent asks you a question".into());
                let options: Vec<Value> = first
                    .into_iter()
                    .flat_map(|question| &question.options)
                    .map(|option| {
                        json!({"option_id": option.option_id, "name": option.label, "kind": ""})
                    })
                    .collect();
                let mut item = json!({"request_id": request_id, "title": title,
                                      "options": options, "status": "waiting"});
                let later: Vec<String> = questions
                    .iter()
                    .skip(1)
                    .filter(|asked| !asked.question.is_empty())
                    .map(|asked| format!("- {}", asked.question))
                    .collect();
                if !later.is_empty() {
                    item["text"] = json!(format!("{LATER_QUESTIONS}\n\n{}", later.join("\n")));
                }
                self.ask("question", request_id, &item)?;
            }
            Event::Raw { value, .. }
                if value["method"] == "cursor/ask_question" && !value["id"].is_null() =>
            {
                note(
                    self.store,
                    self.id,
                    "The agent asked a question whose options Golem couldn't read, so Golem \
                     declined it.",
                );
            }
            Event::TurnEnded { reason, error } => return Ok(Some((reason, error))),
            _ => {}
        }
        Ok(None)
    }

    /// Adds a request's waiting item of kind `kind`; the chat needs the user.
    fn ask(&mut self, kind: &'static str, request: String, item: &Value) -> Result<(), StoreError> {
        self.text = None;
        let seq = self.store.add_item(self.id, kind, item)?;
        self.pending.push(Pending { seq, request, kind });
        self.store.move_status(self.id, "running", "needs_you")?;
        Ok(())
    }
}

/// The error item a turn's end means: none for a turn that ended or was cancelled, a Halt when
/// the harness must stop (it exited, or eevee stopped it).
fn ended(
    reason: EndReason,
    error: Option<String>,
    waited: Result<EndReason, Error>,
) -> Result<Option<String>, Halt> {
    match (waited, reason, error) {
        (Err(error), _, _) => Err(Halt(sentence(&error.message))),
        (Ok(_), EndReason::Interrupted, Some(error)) => Err(Halt(sentence(&error))),
        (Ok(_), EndReason::Failed, error) => Ok(Some(sentence(
            error.as_deref().unwrap_or("the agent's turn failed"),
        ))),
        _ => Ok(None),
    }
}

/// Relays the running `turn` to its end; a Halt when the harness must stop.
fn relay(store: &ChatStore, id: &str, turn: &Turn, stop: &AtomicBool) -> Result<(), Halt> {
    let mut relay = Relay {
        store,
        id,
        text: None,
        tools: HashMap::new(),
        pending: Vec::new(),
    };
    let mut cancelled = false;
    let mut polled = Instant::now();
    loop {
        match turn.events().recv_timeout(POLL) {
            Ok(event) => {
                if let Some((reason, error)) = relay.event(event)? {
                    let error = ended(reason, error, turn.wait())?;
                    store.end_turn(id, error.as_deref())?;
                    return Ok(());
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Halt(
                    ended(EndReason::Failed, None, turn.wait())?
                        .unwrap_or_else(|| "The agent's turn ended without an end.".into()),
                ));
            }
        }
        if polled.elapsed() < POLL {
            continue;
        }
        polled = Instant::now();
        if stop.load(Ordering::SeqCst) {
            return Err(Halt(
                "Golem stopped during this turn, so it stopped.".into(),
            ));
        }
        let mut answered = Vec::new();
        for (index, asked) in relay.pending.iter().enumerate() {
            if let Some(item) = store.item(id, asked.seq)?
                && item["status"] == "answered"
            {
                answered.push((
                    index,
                    item["answer"].as_str().unwrap_or_default().to_string(),
                ));
            }
        }
        for (index, option) in answered.into_iter().rev() {
            let asked = relay.pending.remove(index);
            let answer = match asked.kind {
                "question" => Answer::Text(vec![option]),
                _ => Answer::Option(option),
            };
            if let Err(error) = turn.respond(&asked.request, answer) {
                eprintln!("golem daemon: chat {id}: {}", error.message);
            }
        }
        let status = store.get(id)?.map(|chat| chat.status).unwrap_or_default();
        if status == "needs_you" && relay.pending.is_empty() {
            store.move_status(id, "needs_you", "running")?;
        }
        if matches!(status.as_str(), "cancelling" | "deleting") && !cancelled {
            // eevee answers the waiting requests cancelled.
            let _ = turn.interrupt();
            relay.pending.clear();
            store.cancel_permissions(id)?;
            cancelled = true;
        }
    }
}

/// Starts the harness if it isn't running, then runs the waiting turn, its newest user item the
/// message.
fn run_turn(
    store: &ChatStore,
    chat: &Chat,
    agent: &mut Option<Session>,
    stop: &AtomicBool,
) -> Result<(), Halt> {
    let id = &chat.chat_id;
    let fresh = agent.is_none();
    if fresh {
        *agent = Some(start(store, chat)?);
    }
    let Some(text) = store.last_user_text(id)? else {
        store.end_turn(id, None)?;
        return Ok(());
    };
    if !store.move_status(id, "waiting", "running")? {
        // Cancelled before the turn started.
        return Ok(());
    }
    let session = agent.as_ref().expect("started above");
    let turn = match session.turn(&text) {
        Ok(turn) => turn,
        // The harness exited since the last turn: start it again, loading the session.
        Err(error) if !fresh && error.kind == Kind::Failed => {
            *agent = None;
            let chat = store.get(id)?.unwrap_or_else(|| chat.clone());
            agent
                .insert(start(store, &chat)?)
                .turn(&text)
                .map_err(|error| Halt(sentence(&error.message)))?
        }
        Err(error) => return Err(Halt(sentence(&error.message))),
    };
    relay(store, id, &turn, stop)
}

/// Hosts chat `id`, which this daemon claimed as `claim`: runs each turn the chat waits for,
/// until the harness has had no turn for IDLE_LIMIT, `stop`, or chat-delete; then stops the
/// harness, deletes a chat being deleted, and releases the claim.
pub fn serve(store: &ChatStore, id: &str, claim: &str, stop: &AtomicBool) {
    let mut agent: Option<Session> = None;
    let mut active = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let chat = match store.get(id) {
            Ok(Some(chat)) if chat.claim.as_deref() == Some(claim) => chat,
            Ok(_) => break,
            Err(error) => {
                eprintln!("golem daemon: chat {id}: {error}");
                break;
            }
        };
        if chat.status == "deleting" {
            break;
        }
        if chat.status == "waiting" {
            if let Err(Halt(error)) = run_turn(store, &chat, &mut agent, stop) {
                eprintln!("golem daemon: chat {id}: {error}");
                agent = None;
                if let Err(error) = store.end_turn(id, Some(&error)) {
                    eprintln!("golem daemon: chat {id}: {error}");
                }
            }
            active = Instant::now();
        } else if chat.status == "idle" && active.elapsed() > IDLE_LIMIT {
            break;
        }
        std::thread::sleep(POLL);
    }
    drop(agent);
    // The harness has stopped, so nothing runs in the folder of a chat being deleted.
    match finish_delete(store, id) {
        Ok(true) => eprintln!("golem daemon: deleted {id}"),
        Ok(false) => {}
        Err(error) => eprintln!("golem daemon: chat {id}: {error}"),
    }
    if let Err(error) = store.release(id, claim) {
        eprintln!("golem daemon: chat {id}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_failed_turn_or_a_stopped_agent_is_an_error() {
        let ok = |reason| Ok(reason);
        assert!(matches!(
            ended(EndReason::Completed, None, ok(EndReason::Completed)),
            Ok(None)
        ));
        assert!(matches!(
            ended(EndReason::Interrupted, None, ok(EndReason::Interrupted)),
            Ok(None)
        ));
        assert!(matches!(
            ended(
                EndReason::Failed,
                Some("the agent stopped its turn: max_tokens".into()),
                ok(EndReason::Failed)
            ),
            Ok(Some(text)) if text == "The agent stopped its turn: max_tokens."
        ));
        let stopped = ended(
            EndReason::Interrupted,
            Some(
                "python3 didn't end its turn within 30 s of the cancel, so eevee stopped it".into(),
            ),
            ok(EndReason::Interrupted),
        );
        assert!(matches!(stopped, Err(Halt(text)) if text.starts_with("Python3 didn't end")));
        let exited = ended(
            EndReason::Failed,
            Some("python3 exited during the turn: boom".into()),
            Err(Error::new(
                Kind::Failed,
                "python3 exited during the turn: boom".into(),
            )),
        );
        assert!(
            matches!(exited, Err(Halt(text)) if text == "Python3 exited during the turn: boom.")
        );
    }

    #[test]
    fn the_unloaded_note_says_why_once() {
        assert_eq!(
            unloaded_note("python3 couldn't load the session s: session/load failed: gone"),
            "Python3 couldn't load the session s: session/load failed: gone, so this message \
             starts a new session without the earlier messages."
        );
    }

    #[test]
    fn the_skill_and_view_guide_are_embedded() {
        assert!(SKILL.starts_with("---\nname: hill-climb\n"));
        assert!(!VIEW_GUIDE.trim().is_empty());
        let preamble = preamble();
        assert!(preamble.contains(SKILL) && preamble.contains(VIEW_GUIDE));
    }
}
