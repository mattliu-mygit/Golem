//! A client for the Agent Client Protocol (ACP) over a child's stdin and stdout: JSON-RPC 2.0,
//! one JSON object per line. The chat host (`host`) drives it; this file frames, sends, and reads
//! messages, and parses the parts of them a chat records.
//!
//! The messages, as `devin acp` sent them on 2026-12-08 (→ client to agent, ← agent to client):
//!
//! ```text
//! → initialize {protocolVersion: 1, clientCapabilities: {}}  ← {agentCapabilities: {loadSession}}
//! → session/new {cwd, mcpServers: []}                         ← {sessionId, modes}
//! → session/load {sessionId, cwd, mcpServers: []}             ← null, after replaying the
//!                                                               history as session/update
//! → session/prompt {sessionId, prompt: [{type: "text", text}]} ← {stopReason: "end_turn"}
//! ← session/update {sessionId, update: {sessionUpdate: "agent_message_chunk" | "tool_call" |
//!                   "tool_call_update", ...}}                   (notifications)
//! ← session/request_permission {toolCall, options: [{optionId, name, kind}]}   (a request)
//! → {outcome: {outcome: "selected", optionId}} or {outcome: {outcome: "cancelled"}}
//! → session/cancel {sessionId}                                  (a notification)
//! ```
//!
//! Every other notification, such as Devin's `_cognition.ai/*`, is ignored, and every other
//! request the agent makes, such as `fs/read_text_file`, gets a JSON-RPC error: the client
//! declares no capabilities.
//!
//! Cursor's `agent acp` adds, from Cursor's docs and not checked live:
//!
//! ```text
//! ← session/new or session/load fails while Cursor isn't signed in; initialize's authMethods
//!   lists cursor_login
//! → authenticate {methodId: "cursor_login"}, then the session/new or session/load again
//! ← cursor/ask_question (a request: a multiple-choice question for the user)
//! ← cursor/create_plan (a request: a plan the user approves or rejects)
//! ← cursor/update_todos, cursor/task, cursor/generate_image (notifications, ignored)
//! ```
//!
//! The two requests must be answered. Their params and answers are guesses (`question`, `plan`,
//! and `cursor_answer`), and the host logs any params field they don't read.

use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const PROTOCOL_VERSION: i64 = 1;
/// JSON-RPC's "method not found".
const METHOD_NOT_FOUND: i64 = -32601;
/// How long `call` waits for one message before checking its deadline again.
const POLL: Duration = Duration::from_millis(250);

/// One message from the agent.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// The answer to one of the client's requests: its result, or its error's message.
    Response {
        id: Value,
        outcome: Result<Value, String>,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

/// One line from the agent, or None when it isn't a JSON-RPC message.
pub fn parse_line(line: &str) -> Option<Incoming> {
    let message: Value = serde_json::from_str(line).ok()?;
    let object = message.as_object()?;
    let id = object.get("id").filter(|id| !id.is_null()).cloned();
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    match (object.get("method").and_then(Value::as_str), id) {
        (Some(method), Some(id)) => Some(Incoming::Request {
            id,
            method: method.to_string(),
            params,
        }),
        (Some(method), None) => Some(Incoming::Notification {
            method: method.to_string(),
            params,
        }),
        (None, Some(id)) => {
            let outcome = match object.get("error") {
                Some(error) => Err(error["message"]
                    .as_str()
                    .map_or_else(|| error.to_string(), str::to_string)),
                None => Ok(object.get("result").cloned().unwrap_or(Value::Null)),
            };
            Some(Incoming::Response { id, outcome })
        }
        (None, None) => None,
    }
}

/// A tool call's fields as `tool_call` or `tool_call_update` sent them; an update sends only
/// what changed.
#[derive(Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
}

/// What a `session/update` says, as far as a chat records it.
#[derive(Debug, PartialEq)]
pub enum Update {
    AgentText(String),
    ToolCall(ToolCall),
    ToolProgress(ToolCall),
    /// Anything else: the user's own message replayed, plans, mode changes, images.
    Other,
}

/// The update a `session/update` notification's params carry.
pub fn update(params: &Value) -> Update {
    let update = &params["update"];
    let text = |key: &str| update[key].as_str().map(str::to_string);
    let tool = || {
        Some(ToolCall {
            id: text("toolCallId")?,
            title: text("title"),
            kind: text("kind"),
            status: text("status"),
        })
    };
    match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk") => {
            let content = &update["content"];
            match (content["type"].as_str(), content["text"].as_str()) {
                (Some("text"), Some(chunk)) => Update::AgentText(chunk.to_string()),
                _ => Update::Other,
            }
        }
        Some("tool_call") => tool().map_or(Update::Other, Update::ToolCall),
        Some("tool_call_update") => tool().map_or(Update::Other, Update::ToolProgress),
        _ => Update::Other,
    }
}

#[derive(Debug, PartialEq)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once`, or `reject_always`.
    pub kind: String,
}

/// A request the user answers in the page, with one of its options: a
/// `session/request_permission` request (what the agent wants to do), a Cursor question, or a
/// Cursor plan.
#[derive(Debug, PartialEq)]
pub struct Permission {
    /// The tool call's title, the question, or the plan's name; empty when the request names
    /// none.
    pub title: String,
    /// The tool call the request is about, whose earlier `tool_call` update may carry the title.
    pub tool_call_id: Option<String>,
    pub options: Vec<PermissionOption>,
    /// A plan's text, in Markdown, or the questions after a question request's first.
    pub text: Option<String>,
}

pub fn permission(params: &Value) -> Permission {
    let options = params["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let option_id = option["optionId"].as_str()?;
            Some(PermissionOption {
                option_id: option_id.to_string(),
                name: option["name"].as_str().unwrap_or(option_id).to_string(),
                kind: option["kind"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect();
    Permission {
        title: params["toolCall"]["title"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        tool_call_id: params["toolCall"]["toolCallId"]
            .as_str()
            .map(str::to_string),
        options,
        text: None,
    }
}

/// Cursor's login, which `authenticate` names.
pub const CURSOR_LOGIN: &str = "cursor_login";
pub const ASK_QUESTION: &str = "cursor/ask_question";
pub const CREATE_PLAN: &str = "cursor/create_plan";

/// The item kind of a request the user answers in the page, by the request's method.
pub fn asked_kind(method: &str) -> Option<&'static str> {
    match method {
        "session/request_permission" => Some("permission"),
        ASK_QUESTION => Some("question"),
        CREATE_PLAN => Some("plan"),
        _ => None,
    }
}

/// The login method to `authenticate` with when opening a session fails for want of one: Cursor's,
/// when initialize's result lists it.
pub fn login_method(initialized: &Value) -> Option<&'static str> {
    let listed = [
        &initialized["authMethods"],
        &initialized["agentCapabilities"]["authMethods"],
    ];
    listed
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .any(|method| method["id"] == CURSOR_LOGIN || method["methodId"] == CURSOR_LOGIN)
        .then_some(CURSOR_LOGIN)
}

/// Whether an error opening a session says the agent wants a login, as ACP's auth_required
/// ("Authentication required") does.
pub fn needs_login(error: &str) -> bool {
    let lower = error.to_lowercase();
    ["auth", "login", "logged in", "sign in"]
        .iter()
        .any(|words| lower.contains(words))
}

/// The keys of `object` that aren't `known`, as `prefix.key`.
fn unknown_keys(object: &Value, known: &[&str], prefix: &str) -> Vec<String> {
    object
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, _)| key)
        .filter(|key| !known.contains(&key.as_str()))
        .map(|key| format!("{prefix}{key}"))
        .collect()
}

/// The first text among `object`'s `keys`.
fn first_text(object: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| object[*key].as_str())
        .map(str::to_string)
}

const QUESTION_KEYS: [&str; 7] = [
    "sessionId",
    "toolCallId",
    "title",
    "questions",
    "question",
    "prompt",
    "options",
];
const QUESTION_ITEM_KEYS: [&str; 7] = [
    "id",
    "prompt",
    "question",
    "title",
    "options",
    "allowMultiple",
    "allow_multiple",
];

/// A `cursor/ask_question` request, and the params fields it didn't read. Guessed shape:
/// `{toolCallId, title, questions: [{id, prompt, options: [{id, label}], allowMultiple}]}`, or one
/// question's fields at the top. The page answers the first question with one option; later
/// questions show in `text`, for the user to answer in their next message.
pub fn question(params: &Value) -> (Permission, Vec<String>) {
    let questions: Vec<&Value> = match params["questions"].as_array() {
        Some(list) => list.iter().collect(),
        None => vec![params],
    };
    let first = questions.first().copied().unwrap_or(&Value::Null);
    let options = first["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let option_id = first_text(option, &["id", "optionId", "value"])?;
            Some(PermissionOption {
                name: first_text(option, &["label", "name", "title"])
                    .unwrap_or_else(|| option_id.clone()),
                option_id,
                kind: String::new(),
            })
        })
        .collect();
    let title = first_text(first, &["prompt", "question", "title"])
        .or_else(|| first_text(params, &["title"]))
        .unwrap_or_default();
    let later: Vec<String> = questions
        .iter()
        .skip(1)
        .filter_map(|asked| first_text(asked, &["prompt", "question", "title"]))
        .map(|asked| format!("- {asked}"))
        .collect();
    let text = (!later.is_empty()).then(|| {
        format!(
            "Only the first question can be answered here; answer these in your next message:\n\n{}",
            later.join("\n")
        )
    });
    let mut unknown = unknown_keys(params, &QUESTION_KEYS, "");
    if params["questions"].is_array() {
        unknown.extend(unknown_keys(first, &QUESTION_ITEM_KEYS, "questions[0]."));
    }
    let asked = Permission {
        title,
        tool_call_id: first_text(params, &["toolCallId"]),
        options,
        text,
    };
    (asked, unknown)
}

const PLAN_KEYS: [&str; 9] = [
    "sessionId",
    "toolCallId",
    "name",
    "title",
    "overview",
    "plan",
    "content",
    "text",
    "todos",
];

/// A `cursor/create_plan` request, and the params fields it didn't read. Guessed shape:
/// `{toolCallId, name, overview, plan (Markdown), todos: [{content}]}`. It offers Approve and
/// Reject.
pub fn plan(params: &Value) -> (Permission, Vec<String>) {
    let mut parts: Vec<String> = ["overview", "plan", "content", "text"]
        .iter()
        .filter_map(|key| params[*key].as_str())
        .filter(|part| !part.trim().is_empty())
        .map(str::to_string)
        .collect();
    let todos: Vec<String> = params["todos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|todo| {
            todo.as_str()
                .map(str::to_string)
                .or_else(|| first_text(todo, &["content", "title", "text"]))
        })
        .map(|todo| format!("- {todo}"))
        .collect();
    if !todos.is_empty() {
        parts.push(todos.join("\n"));
    }
    let option = |option_id: &str, name: &str, kind: &str| PermissionOption {
        option_id: option_id.into(),
        name: name.into(),
        kind: kind.into(),
    };
    let asked = Permission {
        title: first_text(params, &["name", "title"]).unwrap_or_default(),
        tool_call_id: first_text(params, &["toolCallId"]),
        options: vec![
            option("approve", "Approve", "allow_once"),
            option("reject", "Reject", "reject_once"),
        ],
        text: (!parts.is_empty()).then(|| parts.join("\n\n")),
    };
    (asked, unknown_keys(params, &PLAN_KEYS, ""))
}

/// The answer to a request the user answered in the page, of item kind `kind` (permission,
/// question, or plan) with request params `params`: the option chosen, or none when the turn's
/// cancel left it unanswered.
pub fn answer(kind: &str, params: &Value, option_id: Option<&str>) -> Value {
    match (kind, option_id) {
        (_, None) => cancelled(),
        ("permission", Some(option_id)) => selected(option_id),
        (_, Some(option_id)) => cursor_answer(kind, params, option_id),
    }
}

/// The answer to a Cursor question or plan the user answered. A guess, unverified against
/// Cursor, in ACP's outcome style: a question's `{"outcome": {"outcome": "answered", "answers":
/// [{"questionId", "selectedOptionIds": [option]}]}}`, naming the first question, and a plan's
/// `{"outcome": {"outcome": "accepted"}}` or `{"outcome": {"outcome": "rejected"}}`. If Cursor
/// wants another shape, this is the one place to change.
fn cursor_answer(kind: &str, params: &Value, option_id: &str) -> Value {
    if kind == "plan" {
        let outcome = if option_id == "approve" {
            "accepted"
        } else {
            "rejected"
        };
        return json!({"outcome": {"outcome": outcome}});
    }
    let question_id = params["questions"][0]["id"]
        .as_str()
        .or_else(|| params["id"].as_str());
    json!({"outcome": {"outcome": "answered",
                       "answers": [{"questionId": question_id, "selectedOptionIds": [option_id]}]}})
}

/// A request ID as text: a string as it is, a number in decimal.
pub fn request_key(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_string)
}

/// The answer to a permission request the user answered with `option_id`.
pub fn selected(option_id: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option_id}})
}

/// The answer to a permission request the turn's cancel left unanswered.
pub fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

/// What `Client::recv` found.
pub enum Recv {
    Message(Incoming),
    /// Nothing arrived in time.
    Idle,
    /// The agent closed its stdout: it exited.
    Closed,
}

/// The client side of one agent's connection.
pub struct Client {
    writer: Box<dyn Write + Send>,
    incoming: Receiver<Incoming>,
    next_id: i64,
}

impl Client {
    /// A client that writes to `writer` and reads `reader`, on a thread of its own, until it ends.
    pub fn new(
        writer: impl Write + Send + 'static,
        reader: impl BufRead + Send + 'static,
    ) -> Client {
        let (sender, incoming) = mpsc::channel();
        std::thread::spawn(move || {
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if let Some(message) = parse_line(&line)
                    && sender.send(message).is_err()
                {
                    break;
                }
            }
        });
        Client {
            writer: Box::new(writer),
            incoming,
            next_id: 1,
        }
    }

    fn send(&mut self, message: Value) -> std::io::Result<()> {
        let mut line = message.to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        self.writer.flush()
    }

    /// Sends a request; its ID, which its response names.
    pub fn request(&mut self, method: &str, params: Value) -> std::io::Result<i64> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        Ok(id)
    }

    pub fn notify(&mut self, method: &str, params: Value) -> std::io::Result<()> {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    pub fn respond(&mut self, id: &Value, result: Value) -> std::io::Result<()> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    /// Answers a request the client doesn't offer with JSON-RPC's "method not found".
    pub fn refuse(&mut self, id: &Value, method: &str) -> std::io::Result<()> {
        let message = format!("Monopole's chat doesn't offer {method}");
        self.send(json!({"jsonrpc": "2.0", "id": id,
                         "error": {"code": METHOD_NOT_FOUND, "message": message}}))
    }

    /// The next message, waiting at most `wait`.
    pub fn recv(&self, wait: Duration) -> Recv {
        match self.incoming.recv_timeout(wait) {
            Ok(message) => Recv::Message(message),
            Err(RecvTimeoutError::Timeout) => Recv::Idle,
            Err(RecvTimeoutError::Disconnected) => Recv::Closed,
        }
    }

    /// Sends a request and waits at most `timeout` for its result. Notifications that arrive
    /// meanwhile, such as the history session/load replays, are dropped, and the agent's own
    /// requests are refused.
    pub fn call(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self
            .request(method, params)
            .map_err(|error| format!("couldn't send {method}: {error}"))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!(
                    "{method} got no answer within {} s",
                    timeout.as_secs()
                ));
            }
            match self.recv(left.min(POLL)) {
                Recv::Message(Incoming::Response {
                    id: answered,
                    outcome,
                }) if answered.as_i64() == Some(id) => {
                    return outcome.map_err(|error| format!("{method} failed: {error}"));
                }
                Recv::Message(Incoming::Request { id, method, .. }) => {
                    let _ = self.refuse(&id, &method);
                }
                Recv::Message(_) | Recv::Idle => {}
                Recv::Closed => {
                    return Err(format!("the harness exited before answering {method}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn lines_parse_as_requests_notifications_and_responses() {
        assert_eq!(
            parse_line(
                r#"{"jsonrpc":"2.0","id":7,"method":"fs/read_text_file","params":{"path":"/x"}}"#
            ),
            Some(Incoming::Request {
                id: json!(7),
                method: "fs/read_text_file".into(),
                params: json!({"path": "/x"}),
            })
        );
        assert_eq!(
            parse_line(r#"{"jsonrpc":"2.0","method":"_cognition.ai/ping"}"#),
            Some(Incoming::Notification {
                method: "_cognition.ai/ping".into(),
                params: Value::Null,
            })
        );
        assert_eq!(
            parse_line(r#"{"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}"#),
            Some(Incoming::Response {
                id: json!(1),
                outcome: Ok(json!({"stopReason": "end_turn"})),
            })
        );
        assert_eq!(
            parse_line(r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"boom"}}"#),
            Some(Incoming::Response {
                id: json!(2),
                outcome: Err("boom".into()),
            })
        );
        assert_eq!(
            parse_line(r#"{"jsonrpc":"2.0","id":3,"result":null}"#),
            Some(Incoming::Response {
                id: json!(3),
                outcome: Ok(Value::Null),
            })
        );
        assert_eq!(parse_line("Starting Devin..."), None);
        assert_eq!(parse_line(r#"{"jsonrpc":"2.0"}"#), None);
        assert_eq!(parse_line("[1]"), None);
    }

    #[test]
    fn updates_parse_agent_text_and_tool_calls_and_ignore_the_rest() {
        let params = |update: Value| json!({"sessionId": "s", "update": update});
        assert_eq!(
            update(&params(json!({"sessionUpdate": "agent_message_chunk",
                                   "content": {"type": "text", "text": "Hello "}}))),
            Update::AgentText("Hello ".into())
        );
        assert_eq!(
            update(&params(
                json!({"sessionUpdate": "tool_call", "toolCallId": "c1",
                                   "title": "Read split.json", "kind": "read",
                                   "status": "pending"})
            )),
            Update::ToolCall(ToolCall {
                id: "c1".into(),
                title: Some("Read split.json".into()),
                kind: Some("read".into()),
                status: Some("pending".into()),
            })
        );
        assert_eq!(
            update(&params(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1",
                                   "status": "completed"})
            )),
            Update::ToolProgress(ToolCall {
                id: "c1".into(),
                title: None,
                kind: None,
                status: Some("completed".into()),
            })
        );
        for other in [
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "image"}}),
            json!({"sessionUpdate": "user_message_chunk",
                   "content": {"type": "text", "text": "hi"}}),
            json!({"sessionUpdate": "tool_call", "title": "no id"}),
            json!({"sessionUpdate": "plan", "entries": []}),
        ] {
            assert_eq!(update(&params(other.clone())), Update::Other, "{other}");
        }
    }

    #[test]
    fn a_permission_request_parses_its_title_and_options() {
        let found = permission(&json!({
            "sessionId": "s",
            "toolCall": {"toolCallId": "c2", "title": "Run gh api"},
            "options": [
                {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "reject", "kind": "reject_once"},
                {"name": "no id"},
            ],
        }));
        assert_eq!(found.title, "Run gh api");
        assert_eq!(
            found.options,
            [
                PermissionOption {
                    option_id: "allow".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                },
                PermissionOption {
                    option_id: "reject".into(),
                    name: "reject".into(),
                    kind: "reject_once".into(),
                },
            ]
        );
        let bare = permission(&json!({"toolCall": {"toolCallId": "c9"}}));
        assert_eq!(
            (bare.title.as_str(), bare.tool_call_id.as_deref()),
            ("", Some("c9"))
        );
        assert_eq!(permission(&json!({})).title, "");
        assert_eq!(request_key(&json!(101)), "101");
        assert_eq!(request_key(&json!("r-1")), "r-1");
        assert_eq!(selected("allow")["outcome"]["optionId"], "allow");
        assert_eq!(cancelled()["outcome"]["outcome"], "cancelled");
    }

    #[test]
    fn a_cursor_question_offers_its_first_questions_options_and_logs_what_it_doesnt_read() {
        let params = json!({
            "sessionId": "s", "toolCallId": "t1", "urgency": "high",
            "questions": [
                {"id": "q1", "prompt": "Which split?", "hint": "x",
                 "options": [{"id": "dev", "label": "Dev"}, {"id": "test"}, {"label": "no id"}]},
                {"id": "q2", "prompt": "How many judges?"},
            ],
        });
        let (asked, unknown) = question(&params);
        assert_eq!(asked.title, "Which split?");
        assert_eq!(asked.tool_call_id.as_deref(), Some("t1"));
        assert_eq!(
            asked.options,
            [
                PermissionOption {
                    option_id: "dev".into(),
                    name: "Dev".into(),
                    kind: String::new(),
                },
                PermissionOption {
                    option_id: "test".into(),
                    name: "test".into(),
                    kind: String::new(),
                },
            ]
        );
        assert!(asked.text.unwrap().ends_with("- How many judges?"));
        assert_eq!(unknown, ["urgency", "questions[0].hint"]);
        assert_eq!(
            answer("question", &params, Some("dev")),
            json!({"outcome": {"outcome": "answered",
                               "answers": [{"questionId": "q1", "selectedOptionIds": ["dev"]}]}})
        );
        assert_eq!(answer("question", &params, None), cancelled());
        // One question's fields at the top read the same.
        let (flat, unknown) =
            question(&json!({"question": "Go on?", "options": [{"optionId": "yes"}]}));
        assert_eq!(
            (flat.title.as_str(), flat.options.len(), flat.text),
            ("Go on?", 1, None)
        );
        assert!(unknown.is_empty());
    }

    #[test]
    fn a_cursor_plan_offers_approve_and_reject_and_answers_accepted_or_rejected() {
        let params = json!({"name": "Hill climb", "overview": "Two arms.",
                            "plan": "1. Draft\n2. Judge", "todos": [{"content": "Build data"}],
                            "extra": 1});
        let (asked, unknown) = plan(&params);
        assert_eq!(asked.title, "Hill climb");
        assert_eq!(
            asked.text.as_deref(),
            Some("Two arms.\n\n1. Draft\n2. Judge\n\n- Build data")
        );
        let offered: Vec<&str> = asked
            .options
            .iter()
            .map(|option| option.option_id.as_str())
            .collect();
        assert_eq!(offered, ["approve", "reject"]);
        assert_eq!(unknown, ["extra"]);
        assert_eq!(
            answer("plan", &params, Some("approve")),
            json!({"outcome": {"outcome": "accepted"}})
        );
        assert_eq!(
            answer("plan", &params, Some("reject")),
            json!({"outcome": {"outcome": "rejected"}})
        );
        assert_eq!(
            answer("permission", &params, Some("allow")),
            selected("allow")
        );
    }

    #[test]
    fn only_an_agent_listing_cursor_login_is_signed_in_when_it_asks() {
        let cursor = json!({"authMethods": [{"id": "cursor_login", "name": "Cursor"}]});
        assert_eq!(login_method(&cursor), Some(CURSOR_LOGIN));
        assert_eq!(
            login_method(&json!({"agentCapabilities": {"authMethods": [{"id": "cursor_login"}]}})),
            Some(CURSOR_LOGIN)
        );
        assert_eq!(login_method(&json!({"authMethods": []})), None);
        assert_eq!(
            login_method(&json!({"authMethods": [{"id": "devin"}]})),
            None
        );
        assert!(needs_login("session/new failed: Authentication required"));
        assert!(!needs_login("session/new failed: no such session"));
    }

    /// A writer whose bytes the test reads afterwards.
    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl Write for Written {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Written {
        fn messages(&self) -> Vec<Value> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    #[test]
    fn a_call_skips_notifications_refuses_requests_and_returns_its_result() {
        let agent = [
            r#"{"jsonrpc":"2.0","method":"_cognition.ai/hello","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"fs/read_text_file","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":99,"result":"not ours"}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{"agentCapabilities":{"loadSession":true}}}"#,
        ]
        .join("\n");
        let written = Written::default();
        let mut client = Client::new(written.clone(), Cursor::new(agent.into_bytes()));
        let params = json!({"protocolVersion": PROTOCOL_VERSION, "clientCapabilities": {}});
        let result = client
            .call("initialize", params.clone(), Duration::from_secs(5))
            .unwrap();
        assert_eq!(result["agentCapabilities"]["loadSession"], true);
        let sent = written.messages();
        assert_eq!(
            sent[0],
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params})
        );
        assert_eq!(sent[1]["id"], 9);
        assert_eq!(sent[1]["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(sent.len(), 2);
        // The agent's stdout ended: the next call fails at once.
        let error = client
            .call("session/new", json!({}), Duration::from_secs(5))
            .unwrap_err();
        assert_eq!(error, "the harness exited before answering session/new");
    }

    #[test]
    fn a_call_reports_the_agents_error() {
        let agent =
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"no such session"}}"#;
        let mut client = Client::new(Written::default(), Cursor::new(agent.as_bytes().to_vec()));
        let error = client
            .call("session/load", json!({}), Duration::from_secs(5))
            .unwrap_err();
        assert_eq!(error, "session/load failed: no such session");
    }
}
