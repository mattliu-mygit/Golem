//! The daemon's side of a chat: a thread per claimed chat, which runs the chat's harness and
//! relays between its agent and the run database.
//!
//! ```text
//! start: the harness in <state>/chats/<id>/ with GOLEM_CHAT_ID set; initialize; session/load
//!        of the chat's ACP session when the agent can load one, else session/new, after
//!        authenticate when the agent asks for Cursor's login
//! turn:  waiting → running; session/prompt (a new session's first prompt carries the hill-climb
//!        skill before the user's text); updates become items; a permission request, or Cursor's
//!        cursor/ask_question or cursor/create_plan, becomes a waiting permission, question, or
//!        plan item and the chat needs_you, until chat-approve saves the answer and the thread
//!        passes it on; cancelling (chat-cancel or chat-steer) sends session/cancel and answers
//!        waiting requests cancelled; the prompt's answer: idle, or
//!        waiting again with the front queued message as the next turn, which runs at once
//! delete: deleting (chat-delete) cancels a turn as cancelling does; once it ends, the harness
//!        stops and the chat's rows and folder are deleted
//! ```
//!
//! The harness stays up between turns and stops after IDLE_LIMIT without one, or with the
//! daemon; the next turn starts it again and loads the session. A harness that exits, an agent
//! that stops answering, or a daemon that stops ends the turn with an error item.
//!
//! The agent works with its own tools, login, and the daemon's environment (without Devin
//! Desktop's ACP_BACKEND and WINDSURF_EXT_HOST_PID, as Whooper runs Devin): it is the user's
//! agent, which builds datasets with `gh` and its own tools, and it asks in the chat before what its
//! mode needs permission for.

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::acp::{self, Client, Incoming, Recv, Update};
use super::harness::Harness;
use super::{Chat, ChatStore, finish_delete, folder};
use crate::runs::store::StoreError;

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
/// How long initialize, session/new, and session/load may take: npx may download the adapter
/// first.
const SETUP_TIMEOUT: Duration = Duration::from_secs(180);
/// How long the agent may take to end its turn after session/cancel.
const CANCEL_GRACE: Duration = Duration::from_secs(30);
/// How much of the harness's stderr an error item quotes, at most.
const STDERR_KEPT: usize = 2000;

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

/// A running harness and its ACP session; dropping it stops the harness.
struct Agent {
    child: Child,
    client: Client,
    stderr: Arc<Mutex<String>>,
    session_id: String,
    /// Created by session/new and not prompted yet, so its first prompt carries the skill.
    fresh: bool,
}

impl Agent {
    /// `what`, with the end of what the harness wrote to stderr.
    fn failure(&self, what: &str) -> String {
        let kept = self.stderr.lock().unwrap_or_else(|e| e.into_inner());
        match kept.trim() {
            "" => what.to_string(),
            tail => format!("{what}: {tail}"),
        }
    }
}

impl Drop for Agent {
    /// Stops the harness and what it started: TERM to its process group, KILL after 2 s.
    fn drop(&mut self) {
        let group = self.child.id() as i32;
        // SAFETY: signals the process group this harness leads; it is unreaped until the wait
        // below, so the ID can't name another group.
        unsafe { libc::killpg(group, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(2);
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() > deadline {
                // SAFETY: as above.
                unsafe { libc::killpg(group, libc::SIGKILL) };
                let _ = self.child.wait();
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Keeps the last STDERR_KEPT bytes the harness writes to stderr.
fn keep_stderr(pipe: Option<ChildStderr>) -> Arc<Mutex<String>> {
    let kept = Arc::new(Mutex::new(String::new()));
    if let Some(mut pipe) = pipe {
        let kept = kept.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            while let Ok(read) = pipe.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                let mut text = kept.lock().unwrap_or_else(|e| e.into_inner());
                text.push_str(&String::from_utf8_lossy(&buffer[..read]));
                if text.len() > STDERR_KEPT {
                    let from = (text.len() - STDERR_KEPT..text.len())
                        .find(|index| text.is_char_boundary(*index))
                        .unwrap_or(text.len());
                    text.drain(..from);
                }
            }
        });
    }
    kept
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

/// Starts the chat's harness and opens its session: the chat's own when the agent loads it,
/// else a new one, which the chat keeps.
fn start(store: &ChatStore, chat: &Chat) -> Result<Agent, String> {
    let id = &chat.chat_id;
    let harness = Harness::from_setting(&chat.harness)?;
    let cwd = folder(id);
    std::fs::create_dir_all(&cwd)
        .map_err(|error| format!("Couldn't create {}: {error}", cwd.display()))?;
    let mut command = Command::new(&harness.command[0]);
    if harness.name == "devin" {
        // Devin keeps its sessions in its data folder, which Devin Desktop lists as recents; a
        // data folder of the chats' own keeps them out of that list, with only the login linked.
        command.env("XDG_DATA_HOME", devin_data()?);
    }
    let mut child = command
        .args(&harness.command[1..])
        .env_remove("ACP_BACKEND")
        .env_remove("WINDSURF_EXT_HOST_PID")
        .envs(&harness.env)
        .env("GOLEM_CHAT_ID", id)
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| {
            format!(
                "Couldn't start the {} harness ({}): {error}",
                harness.name,
                harness.command.join(" ")
            )
        })?;
    let stderr = keep_stderr(child.stderr.take());
    let stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut agent = Agent {
        child,
        client: Client::new(stdin, BufReader::new(stdout)),
        stderr,
        session_id: String::new(),
        fresh: false,
    };
    let cwd = cwd.display().to_string();
    let hello = json!({"protocolVersion": acp::PROTOCOL_VERSION, "clientCapabilities": {}});
    let initialized = agent
        .client
        .call("initialize", hello, SETUP_TIMEOUT)
        .map_err(|error| agent.failure(&error))?;
    let loads = initialized["agentCapabilities"]["loadSession"] == json!(true);
    let login = acp::login_method(&initialized);
    if let Some(session) = &chat.acp_session_id {
        if loads {
            let request = json!({"sessionId": session, "cwd": cwd, "mcpServers": []});
            match open(&mut agent, login, "session/load", request) {
                Ok(_) => {
                    agent.session_id = session.clone();
                    return Ok(agent);
                }
                Err(error) => note(
                    store,
                    id,
                    &format!(
                        "The agent couldn't load this chat's session ({error}), so this message \
                         starts a new session without the earlier messages."
                    ),
                ),
            }
        } else {
            note(
                store,
                id,
                "The harness can't load an earlier session, so this message starts a new \
                 session without the earlier messages.",
            );
        }
    }
    let created = open(
        &mut agent,
        login,
        "session/new",
        json!({"cwd": cwd, "mcpServers": []}),
    )
    .map_err(|error| agent.failure(&error))?;
    let Some(session) = created["sessionId"].as_str() else {
        return Err(agent.failure("session/new answered without a sessionId"));
    };
    store
        .set_session(id, session)
        .map_err(|error| error.to_string())?;
    agent.session_id = session.to_string();
    agent.fresh = true;
    Ok(agent)
}

/// Opens a session with session/new or session/load. When that fails because the agent wants a
/// login and it offers `login` (Cursor's), signs in with `authenticate` and asks once more; an
/// agent already signed in never gets `authenticate`.
fn open(
    agent: &mut Agent,
    login: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    match (
        agent.client.call(method, params.clone(), SETUP_TIMEOUT),
        login,
    ) {
        (Err(error), Some(login)) if acp::needs_login(&error) => {
            agent
                .client
                .call("authenticate", json!({"methodId": login}), SETUP_TIMEOUT)
                .map_err(|failed| format!("{error}; authenticate with {login}: {failed}"))?;
            agent.client.call(method, params, SETUP_TIMEOUT)
        }
        (other, _) => other,
    }
}

/// The prompt's content blocks: a new session's first prompt opens with the skill.
fn prompt(agent: &mut Agent, text: &str) -> Vec<Value> {
    let mut blocks = Vec::new();
    if std::mem::take(&mut agent.fresh) {
        let golem = std::env::current_exe()
            .map_or_else(|_| "bin/golem".into(), |path| path.display().to_string());
        let preamble = format!(
            "You are the agent in the chat on Golem's Hill climbs page, and the user writes to \
             you there. Follow the skill below. Run `golem` as {golem}; the experiments you \
             create from this chat show beside it.\n\n{SKILL}\n\n# Showing charts\n\nThe \
             chat draws the charts you write in your replies compact, and Maximize opens one \
             drawn full.\n\n{VIEW_GUIDE}"
        );
        blocks.push(json!({"type": "text", "text": preamble}));
    }
    blocks.push(json!({"type": "text", "text": text}));
    blocks
}

/// The error a turn's stop reason means; none for a turn that ended or was cancelled.
fn stop_problem(result: &Value) -> Option<String> {
    match result["stopReason"].as_str() {
        None | Some("end_turn" | "cancelled") => None,
        Some(reason) => Some(format!("The agent stopped its turn: {reason}.")),
    }
}

/// Writes one turn's updates as items: consecutive agent text into one item, and each tool call
/// into one item that its updates rewrite.
struct Relay<'a> {
    store: &'a ChatStore,
    id: &'a str,
    /// The agent item text goes to, and its text so far.
    text: Option<(i64, String)>,
    /// Each tool call's item and fields, by tool call ID.
    tools: HashMap<String, (i64, Value)>,
}

impl Relay<'_> {
    fn update(&mut self, params: &Value) -> Result<(), StoreError> {
        match acp::update(params) {
            Update::AgentText(chunk) => {
                if let Some((seq, text)) = &mut self.text {
                    text.push_str(&chunk);
                    self.store.set_item(self.id, *seq, &json!({"text": text}))?;
                } else {
                    let seq = self
                        .store
                        .add_item(self.id, "agent", &json!({"text": chunk}))?;
                    self.text = Some((seq, chunk));
                }
            }
            Update::ToolCall(call) | Update::ToolProgress(call) => {
                self.text = None;
                if let Some((seq, item)) = self.tools.get_mut(&call.id) {
                    let changed = [
                        ("title", call.title),
                        ("tool_kind", call.kind),
                        ("status", call.status),
                    ];
                    for (field, value) in changed {
                        if let Some(value) = value {
                            item[field] = json!(value);
                        }
                    }
                    self.store.set_item(self.id, *seq, item)?;
                } else {
                    let item = json!({
                        "tool_call_id": call.id,
                        "title": call.title.unwrap_or_else(|| "Tool call".into()),
                        "tool_kind": call.kind.unwrap_or_else(|| "other".into()),
                        "status": call.status.unwrap_or_else(|| "pending".into()),
                    });
                    let seq = self.store.add_item(self.id, "tool", &item)?;
                    self.tools.insert(call.id, (seq, item));
                }
            }
            Update::Other => {}
        }
        Ok(())
    }
}

/// A request waiting for the user's answer: its item's seq, the request's ID, its item's kind
/// (permission, question, or plan), and its params, which a Cursor question's answer names.
struct Pending {
    seq: i64,
    request: Value,
    kind: &'static str,
    params: Value,
}

/// The item for a request of item kind `kind` the user answers in the page: its title, the
/// options it offers, and a plan's text. None for a Cursor question without options Golem
/// could read, which nobody could answer. Logs the params fields a Cursor request carries that
/// Golem doesn't read, since their shapes are guesses (`acp`).
fn asked_item(
    store: &ChatStore,
    id: &str,
    kind: &str,
    method: &str,
    request: &Value,
    params: &Value,
) -> Option<Value> {
    let (asked, unknown) = match kind {
        "question" => acp::question(params),
        "plan" => acp::plan(params),
        _ => (acp::permission(params), Vec::new()),
    };
    if !unknown.is_empty() {
        eprintln!(
            "golem daemon: chat {id}: {method} sent fields Golem doesn't read: {}",
            unknown.join(", ")
        );
    }
    if kind == "question" && asked.options.is_empty() {
        return None;
    }
    let fallback = match kind {
        "question" => "The agent asks you a question",
        "plan" => "The agent proposes a plan",
        _ => "The agent asks for permission",
    };
    // Devin's request may name only the tool call; its title came with the call.
    let title = Some(asked.title.clone())
        .filter(|title| !title.is_empty())
        .or_else(|| {
            let call = asked.tool_call_id.as_deref()?;
            store.items(id).ok()?.iter().rev().find_map(|item| {
                (item["kind"] == "tool" && item["tool_call_id"] == call)
                    .then(|| item["title"].as_str().map(str::to_string))
                    .flatten()
            })
        })
        .unwrap_or_else(|| fallback.into());
    let options: Vec<Value> = asked
        .options
        .iter()
        .map(|option| {
            json!({"option_id": option.option_id, "name": option.name, "kind": option.kind})
        })
        .collect();
    let mut item = json!({"request_id": acp::request_key(request), "title": title,
                          "options": options, "status": "waiting"});
    if let Some(text) = asked.text {
        item["text"] = json!(text);
    }
    Some(item)
}

/// Runs the chat's waiting turn to its end, its newest user item the message; a Halt when the
/// harness must stop.
fn turn(store: &ChatStore, id: &str, agent: &mut Agent, stop: &AtomicBool) -> Result<(), Halt> {
    let Some(text) = store.last_user_text(id)? else {
        store.end_turn(id, None)?;
        return Ok(());
    };
    if !store.move_status(id, "waiting", "running")? {
        // Cancelled before the turn started.
        return Ok(());
    }
    let blocks = prompt(agent, &text);
    let request = json!({"sessionId": agent.session_id, "prompt": blocks});
    let prompt_id = agent
        .client
        .request("session/prompt", request)
        .map_err(|error| agent.failure(&format!("Couldn't send the message: {error}")))?;
    let mut relay = Relay {
        store,
        id,
        text: None,
        tools: HashMap::new(),
    };
    // The requests waiting for the user's answer.
    let mut pending: Vec<Pending> = Vec::new();
    let mut cancelled: Option<Instant> = None;
    let mut polled = Instant::now();
    loop {
        match agent.client.recv(POLL) {
            Recv::Message(Incoming::Notification { method, params })
                if method == "session/update" =>
            {
                relay.update(&params)?;
            }
            Recv::Message(Incoming::Request {
                id: request,
                method,
                params,
            }) => match acp::asked_kind(&method) {
                None => {
                    let _ = agent.client.refuse(&request, &method);
                }
                Some(kind) if cancelled.is_some() => {
                    let _ = agent
                        .client
                        .respond(&request, acp::answer(kind, &params, None));
                }
                Some(kind) => {
                    relay.text = None;
                    match asked_item(store, id, kind, &method, &request, &params) {
                        Some(item) => {
                            let seq = store.add_item(id, kind, &item)?;
                            pending.push(Pending {
                                seq,
                                request,
                                kind,
                                params,
                            });
                            store.move_status(id, "running", "needs_you")?;
                        }
                        None => {
                            let _ = agent.client.refuse(&request, &method);
                            note(
                                store,
                                id,
                                "The agent asked a question whose options Golem couldn't \
                                 read, so Golem declined it.",
                            );
                        }
                    }
                }
            },
            Recv::Message(Incoming::Response {
                id: answered,
                outcome,
            }) if answered.as_i64() == Some(prompt_id) => {
                let error = match outcome {
                    Ok(result) => stop_problem(&result),
                    Err(error) => Some(format!("The agent's turn failed: {error}")),
                };
                store.end_turn(id, error.as_deref())?;
                return Ok(());
            }
            Recv::Message(_) | Recv::Idle => {}
            Recv::Closed => return Err(Halt(agent.failure("The harness exited during the turn"))),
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
        for (index, asked) in pending.iter().enumerate() {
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
            let asked = pending.remove(index);
            let reply = acp::answer(asked.kind, &asked.params, Some(&option));
            let _ = agent.client.respond(&asked.request, reply);
        }
        let status = store.get(id)?.map(|chat| chat.status).unwrap_or_default();
        if status == "needs_you" && pending.is_empty() {
            store.move_status(id, "needs_you", "running")?;
        }
        if matches!(status.as_str(), "cancelling" | "deleting") && cancelled.is_none() {
            let _ = agent
                .client
                .notify("session/cancel", json!({"sessionId": agent.session_id}));
            for asked in pending.drain(..) {
                let reply = acp::answer(asked.kind, &asked.params, None);
                let _ = agent.client.respond(&asked.request, reply);
            }
            store.cancel_permissions(id)?;
            cancelled = Some(Instant::now());
        }
        if cancelled.is_some_and(|at| at.elapsed() > CANCEL_GRACE) {
            return Err(Halt(format!(
                "The agent didn't stop within {} s of the cancel, so Golem stopped its harness.",
                CANCEL_GRACE.as_secs()
            )));
        }
    }
}

/// Answers what the agent sent between turns; false when the harness exited.
fn drain(agent: &mut Agent) -> bool {
    loop {
        match agent.client.recv(Duration::ZERO) {
            Recv::Message(Incoming::Request { id, method, .. }) => {
                let _ = agent.client.refuse(&id, &method);
            }
            Recv::Message(_) => {}
            Recv::Idle => return true,
            Recv::Closed => return false,
        }
    }
}

/// Starts the harness if it isn't running, then runs the waiting turn.
fn run_turn(
    store: &ChatStore,
    chat: &Chat,
    agent: &mut Option<Agent>,
    stop: &AtomicBool,
) -> Result<(), Halt> {
    let running = match agent.take() {
        Some(running) => running,
        None => start(store, chat)?,
    };
    let running = agent.insert(running);
    turn(store, &chat.chat_id, running, stop)
}

/// Hosts chat `id`, which this daemon claimed as `claim`: runs each turn the chat waits for,
/// until the harness has had no turn for IDLE_LIMIT, `stop`, or chat-delete; then stops the
/// harness, deletes a chat being deleted, and releases the claim.
pub fn serve(store: &ChatStore, id: &str, claim: &str, stop: &AtomicBool) {
    let mut agent: Option<Agent> = None;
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
        if !agent.as_mut().is_none_or(drain) {
            agent = None;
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
    fn only_an_unusual_stop_reason_is_an_error() {
        assert_eq!(stop_problem(&json!({"stopReason": "end_turn"})), None);
        assert_eq!(stop_problem(&json!({"stopReason": "cancelled"})), None);
        assert_eq!(stop_problem(&json!(null)), None);
        assert_eq!(
            stop_problem(&json!({"stopReason": "max_tokens"})),
            Some("The agent stopped its turn: max_tokens.".into())
        );
    }

    #[test]
    fn the_skill_is_embedded() {
        assert!(SKILL.contains("# Hill-climb a skill with Golem"));
        assert!(VIEW_GUIDE.contains("```ditto-view"));
    }
}
