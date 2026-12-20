//! The chat end to end, through the binary and the daemon: the chat_harness setting chooses a
//! custom command, the stand-in ACP agent `fixtures/fake-acp-harness`; a message streams merged
//! agent text, a tool call, and a permission request the page answers; a cancel stops a turn; and
//! after a daemon restart the next message loads the chat's session again. A message sent during
//! a turn waits in the queue, where it can be edited or removed, and runs once the turn ends; a
//! steer cancels the running turn and runs its message next. A Cursor-like stand-in (`--cursor`)
//! asks for its login, a question, and a plan's approval. Also the chat actions' refusals, the
//! link from an experiment its agent created, and chat-delete, which keeps those experiments and
//! has the daemon stop a running turn first.

mod common;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant};

use common::Plugin;
use serde_json::{Value, json};

const HARNESS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/fake-acp-harness"
);
/// The stand-in for macOS's `security` every daemon here finds first, so no chat reads the user's
/// Keychain.
const FAKE_SECURITY: &str = include_str!("fixtures/fake-security");

struct World {
    plugin: Plugin,
    /// The PATH the daemon runs with, when the test puts stand-in CLIs first.
    path: Option<String>,
    /// Daemons this test started, stopped when it ends even by a failed assertion.
    daemons: RefCell<Vec<u32>>,
}

impl Drop for World {
    fn drop(&mut self) {
        for pid in self.daemons.borrow().iter() {
            // SAFETY: signals a daemon this test started; one already stopped ignores it.
            unsafe { libc::kill(*pid as i32, libc::SIGKILL) };
        }
    }
}

impl World {
    /// A run database and settings whose chat harness is the stand-in agent.
    fn new() -> World {
        World::running(json!(["python3", HARNESS]))
    }

    /// A run database and settings whose chat harness is the custom `command`.
    fn running(command: Value) -> World {
        let plugin = Plugin::new();
        plugin.write_state(
            "settings.json",
            &json!({"chat_harness": "custom", "chat_harness_command": command}),
        );
        World {
            plugin,
            path: None,
            daemons: RefCell::default(),
        }
    }

    /// A run database and `settings`, with stand-ins for devin and npx that run the stand-in
    /// agent first on the daemon's PATH: `devin` with `--devin`, and `npx`, which runs the
    /// claude and codex presets' adapters, plain.
    fn presets(settings: Value) -> World {
        let plugin = Plugin::new();
        plugin.write_state("settings.json", &settings);
        let devin = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo 'devin 3000.11.234 (0a1b2c3)' && exit 0\n\
             exec python3 {HARNESS} --devin \"$@\"\n"
        );
        let npx = format!("#!/bin/sh\nexec python3 {HARNESS}\n");
        let bin = common::fake_bin(plugin.folder.path(), &[("devin", &devin), ("npx", &npx)]);
        let bin = bin.split(':').next().unwrap();
        let path = format!("{bin}:{}", std::env::var("PATH").unwrap_or_default());
        World {
            plugin,
            path: Some(path),
            daemons: RefCell::default(),
        }
    }

    /// The first `started` entry the stand-in agent logged for chat `id`, once the harness has
    /// started.
    fn started(&self, id: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(started) = self.events(id, "started").into_iter().next() {
                return started;
            }
            assert!(
                Instant::now() < deadline,
                "the harness didn't start\ndaemon: {}",
                std::fs::read_to_string(self.daemon_log()).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn daemon_log(&self) -> PathBuf {
        self.plugin.folder.path().join("daemon.log")
    }

    /// Starts a daemon in Devin Desktop's environment, which the harness must not inherit, with
    /// a variable of the daemon's own, which it must.
    fn daemon(&self) -> Child {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.daemon_log())
            .unwrap();
        let path = format!(
            "{}:{}",
            self.keychain_bin(),
            self.path
                .clone()
                .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default())
        );
        let env = [
            ("ACP_BACKEND", "windsurf"),
            ("GOLEM_TEST_PASSTHROUGH", "1"),
            ("PATH", path.as_str()),
        ];
        let child = self
            .plugin
            .command(&["daemon"], &env)
            .stderr(log)
            .spawn()
            .unwrap();
        self.daemons.borrow_mut().push(child.id());
        child
    }

    /// The folder holding the stand-in `security`, which keeps its items in the test's folder.
    fn keychain_bin(&self) -> String {
        let folder = self.plugin.folder.path().join("keychain-bin");
        std::fs::create_dir_all(&folder).unwrap();
        let security = folder.join("security");
        if !security.exists() {
            common::write_executable(&security, FAKE_SECURITY);
        }
        folder.display().to_string()
    }

    fn new_chat(&self) -> String {
        let created = self.plugin.run(&["chat-new"]).json();
        assert_eq!(created["status"], "idle");
        if self.path.is_none() {
            assert_eq!(created["harness"], "custom");
        }
        assert_eq!(created["items"], json!([]));
        created["chat_id"].as_str().unwrap().to_string()
    }

    fn read(&self, id: &str) -> Value {
        self.plugin.run(&["chat-read", "--item", id]).json()
    }

    fn send(&self, id: &str, text: &str) -> Value {
        self.plugin.run(&["chat-send", "--item", id, text]).json()
    }

    /// The chat once its status is `status`.
    fn wait_for(&self, id: &str, status: &str) -> Value {
        self.wait_until(id, status, |chat| chat["status"] == status)
    }

    /// The chat once `ready` holds for it; `what` names that in a timeout.
    fn wait_until(&self, id: &str, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let chat = self.read(id);
            if ready(&chat) {
                return chat;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {chat}\ndaemon: {}",
                std::fs::read_to_string(self.daemon_log()).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn approve(&self, id: &str, option: &str) -> Value {
        self.plugin
            .run(&[
                "chat-approve",
                "--item",
                id,
                "--request",
                "number:101",
                "--option",
                option,
            ])
            .json()
    }

    /// The text of each prompt the stand-in agent got, the user's text only.
    fn prompt_texts(&self, id: &str) -> Vec<String> {
        self.events(id, "prompt")
            .iter()
            .map(|entry| {
                let blocks = entry["prompt"].as_array().unwrap();
                blocks.last().unwrap()["text"].as_str().unwrap().to_string()
            })
            .collect()
    }

    /// What the stand-in agent logged in the chat's folder.
    fn harness_log(&self, id: &str) -> Vec<Value> {
        let path = self
            .plugin
            .state()
            .join("chats")
            .join(id)
            .join("harness.jsonl");
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn events(&self, id: &str, event: &str) -> Vec<Value> {
        self.harness_log(id)
            .into_iter()
            .filter(|entry| entry["event"] == event)
            .collect()
    }
}

fn stop(mut child: Child) {
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let _ = child.wait();
}

/// Each item without its time.
fn items(chat: &Value) -> Vec<Value> {
    chat["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let mut item = item.clone();
            item.as_object_mut().unwrap().remove("at");
            item
        })
        .collect()
}

fn options() -> Value {
    json!([{"option_id": "allow", "name": "Allow once", "kind": "allow_once"},
           {"option_id": "reject", "name": "Reject", "kind": "reject_once"}])
}

#[test]
fn a_chat_streams_the_agents_reply_asks_permission_in_the_page_and_survives_a_restart() {
    let world = World::new();
    let daemon = world.daemon();
    let id = world.new_chat();
    let sent = world.send(&id, "Hello agent");
    assert_eq!(
        items(&sent)[0],
        json!({"seq": 1, "kind": "user", "text": "Hello agent"})
    );

    let asked = world.wait_for(&id, "needs_you");
    assert_eq!(
        items(&asked),
        [
            json!({"seq": 1, "kind": "user", "text": "Hello agent"}),
            json!({"seq": 2, "kind": "agent", "text": "Hello world."}),
            json!({"seq": 3, "kind": "tool", "tool_call_id": "call-1", "title": "Read split.json",
                   "tool_kind": "read", "status": "completed"}),
            json!({"seq": 4, "kind": "permission", "request_id": "number:101", "title": "Run gh api",
                   "options": options(), "status": "waiting"}),
        ]
    );
    let wrong = world.plugin.run(&[
        "chat-approve",
        "--item",
        &id,
        "--request",
        "number:101",
        "--option",
        "always",
    ]);
    assert_eq!(wrong.code, 1);
    assert!(wrong.err.contains("has no option always"), "{}", wrong.err);

    world
        .plugin
        .run(&[
            "chat-approve",
            "--item",
            &id,
            "--request",
            "number:101",
            "--option",
            "allow",
        ])
        .json();
    let done = world.wait_for(&id, "idle");
    let done_items = items(&done);
    assert_eq!(
        done_items[3],
        json!({"seq": 4, "kind": "permission", "request_id": "number:101", "title": "Run gh api",
               "options": options(), "status": "answered", "answer": "allow"})
    );
    assert_eq!(
        done_items[4],
        json!({"seq": 5, "kind": "agent", "text": "Chose allow."})
    );
    assert_eq!(done_items.len(), 5);
    assert_eq!(done["error"], Value::Null);

    // The harness ran in the chat's folder with its ID and the daemon's environment, such as a
    // `gh` token, without Devin Desktop's variable.
    let started = &world.events(&id, "started")[0];
    assert_eq!(started["chat_id"], json!(id));
    assert!(
        started["cwd"]
            .as_str()
            .unwrap()
            .ends_with(&format!("chats/{id}")),
        "{started}"
    );
    assert_eq!(started["acp_backend"], Value::Null);
    assert_eq!(started["passthrough"], json!("1"));
    let new = &world.events(&id, "new")[0];
    assert_eq!(new["params"]["mcpServers"], json!([]));
    // The first prompt carries the skill before the user's text.
    let prompts = world.events(&id, "prompt");
    let blocks = prompts[0]["prompt"].as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    assert!(
        blocks[0]["text"]
            .as_str()
            .unwrap()
            .contains("# Hill-climb a skill with Golem")
    );
    assert_eq!(blocks[1], json!({"type": "text", "text": "Hello agent"}));
    let answers = world.events(&id, "answer");
    assert_eq!(answers[0]["id"], 100);
    assert_eq!(answers[0]["error"]["code"], -32601);
    assert_eq!(
        answers[1]["result"],
        json!({"outcome": {"outcome": "selected", "optionId": "allow"}})
    );

    // A cancel stops a turn the agent holds.
    world.send(&id, "Take it slow");
    world.wait_for(&id, "running");
    world.plugin.run(&["chat-cancel", "--item", &id]).json();
    let cancelled = world.wait_for(&id, "idle");
    assert_eq!(cancelled["error"], Value::Null);
    assert_eq!(world.events(&id, "cancel").len(), 1);
    let prompts = world.events(&id, "prompt");
    assert_eq!(
        prompts[1]["prompt"],
        json!([{"type": "text", "text": "Take it slow"}])
    );
    stop(daemon);

    // A new daemon starts the harness again and loads the session; its replay isn't recorded.
    let daemon = world.daemon();
    world.send(&id, "Still there?");
    world.wait_for(&id, "needs_you");
    let loads = world.events(&id, "load");
    assert_eq!(loads.len(), 1);
    assert_eq!(loads[0]["params"]["sessionId"], "sess-1");
    world
        .plugin
        .run(&[
            "chat-approve",
            "--item",
            &id,
            "--request",
            "number:101",
            "--option",
            "reject",
        ])
        .json();
    let after = world.wait_for(&id, "idle");
    let texts: Vec<&Value> = after["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["text"])
        .collect();
    assert!(
        !texts.contains(&&json!("(an old reply, replayed)")),
        "{after}"
    );
    assert_eq!(texts.last(), Some(&&json!("Chose reject.")));
    let prompts = world.events(&id, "prompt");
    assert_eq!(
        prompts[2]["prompt"],
        json!([{"type": "text", "text": "Still there?"}]),
        "a loaded session gets no skill again"
    );
    assert_eq!(world.events(&id, "started").len(), 2);
    stop(daemon);
}

#[test]
fn a_session_the_agent_forgot_continues_in_a_new_one_with_a_note() {
    a_session_the_agent_cant_load_continues_in_a_new_one_with_a_note(
        "--forget",
        "session/load failed: no such session",
    );
}

#[test]
fn a_session_an_agent_that_cant_load_continues_in_a_new_one_with_a_note() {
    a_session_the_agent_cant_load_continues_in_a_new_one_with_a_note(
        "--no-load",
        "can't load an earlier session",
    );
}

/// A chat whose harness runs with `flag` can't load its session after a daemon restart, for
/// the reason `why`.
fn a_session_the_agent_cant_load_continues_in_a_new_one_with_a_note(flag: &str, why: &str) {
    let world = World::running(json!(["python3", HARNESS, flag]));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello agent");
    world.wait_for(&id, "needs_you");
    world.approve(&id, "allow");
    world.wait_for(&id, "idle");
    stop(daemon);

    // A new daemon can't load the session, so the message opens a new one.
    let daemon = world.daemon();
    world.send(&id, "Still there?");
    let asked = world.wait_for(&id, "needs_you");
    let shown = items(&asked);
    let notes: Vec<&Value> = shown
        .iter()
        .filter(|item| item["kind"] == "error")
        .map(|item| &item["text"])
        .collect();
    assert_eq!(notes.len(), 1, "{flag}: {asked}");
    let note = notes[0].as_str().unwrap();
    assert!(
        note.contains(why)
            && note
                .ends_with(", so this message starts a new session without the earlier messages."),
        "{flag}: {note}"
    );
    assert_eq!(world.events(&id, "new").len(), 2, "{flag}");
    let prompts = world.events(&id, "prompt");
    let blocks = prompts[1]["prompt"].as_array().unwrap();
    assert_eq!(
        blocks.len(),
        2,
        "{flag}: a new session gets the skill again"
    );
    assert_eq!(blocks[1], json!({"type": "text", "text": "Still there?"}));
    world.approve(&id, "allow");
    let done = world.wait_for(&id, "idle");
    assert_eq!(done["error"], Value::Null, "{flag}");
    assert_eq!(
        items(&done).last().unwrap()["text"],
        "Chose allow.",
        "{flag}"
    );
    stop(daemon);
}

#[test]
fn a_cursor_like_agent_signs_in_when_asked_and_gets_its_question_and_plan_answered_in_the_page() {
    let world = World::running(json!(["python3", HARNESS, "--cursor"]));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Plan a hill climb");

    // session/new asked for a login, so the host authenticated once and asked again.
    let asked = world.wait_for(&id, "needs_you");
    let auth = world.events(&id, "authenticate");
    assert_eq!(auth.len(), 1);
    assert_eq!(auth[0]["params"], json!({"methodId": "cursor_login"}));
    assert_eq!(world.events(&id, "new").len(), 2);
    // cursor/update_todos is ignored; the question is an item with its options.
    assert_eq!(
        items(&asked),
        [
            json!({"seq": 1, "kind": "user", "text": "Plan a hill climb"}),
            json!({"seq": 2, "kind": "question", "request_id": "number:201", "title": "Which split?",
                   "options": [{"option_id": "dev", "name": "Dev", "kind": ""},
                               {"option_id": "test", "name": "Test", "kind": ""}],
                   "status": "waiting"}),
        ]
    );
    world
        .plugin
        .run(&[
            "chat-approve",
            "--item",
            &id,
            "--request",
            "number:201",
            "--option",
            "dev",
        ])
        .json();

    // The answer brings the plan, which the page approves.
    let planned = world.wait_until(&id, "the plan", |chat| {
        chat["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "plan" && item["status"] == "waiting")
    });
    assert_eq!(
        items(&planned)[2],
        json!({"seq": 3, "kind": "plan", "request_id": "number:202", "title": "Hill climb",
               "text": "Two arms.\n\n1. Draft\n2. Judge",
               "options": [{"option_id": "approve", "name": "Approve", "kind": "allow_once"},
                           {"option_id": "reject", "name": "Reject", "kind": "reject_once"}],
               "status": "waiting"})
    );
    world
        .plugin
        .run(&[
            "chat-approve",
            "--item",
            &id,
            "--request",
            "number:202",
            "--option",
            "approve",
        ])
        .json();
    let done = world.wait_for(&id, "idle");
    assert_eq!(done["error"], Value::Null);
    assert_eq!(
        items(&done).last().unwrap(),
        &json!({"seq": 4, "kind": "agent", "text": "Plan accepted."})
    );
    let answers = world.events(&id, "answer");
    let result = |request: i64| {
        answers
            .iter()
            .find(|answer| answer["id"] == request)
            .map(|answer| answer["result"].clone())
    };
    assert_eq!(
        result(201),
        Some(json!({"outcome": {"outcome": "answered",
                                "answers": [{"questionId": "q1", "selectedOptionIds": ["dev"]}]}}))
    );
    assert_eq!(
        result(202),
        Some(json!({"outcome": {"outcome": "accepted"}}))
    );
    stop(daemon);
}

#[test]
fn a_message_the_daemon_hasnt_sent_can_be_cancelled_and_an_empty_one_is_refused() {
    let world = World::new();
    let id = world.new_chat();
    let empty = world.plugin.run(&["chat-send", "--item", &id, "  "]);
    assert_eq!(
        (empty.code, empty.err.trim()),
        (1, "The message is empty; nothing was sent.")
    );
    assert_eq!(
        world.send(&id, "-v is a flag-looking message")["status"],
        "waiting"
    );
    let cancelled = world.plugin.run(&["chat-cancel", "--item", &id]).json();
    assert_eq!(cancelled["status"], "idle");
    assert_eq!(
        items(&cancelled)[1],
        json!({"seq": 2, "kind": "error", "text": "Cancelled before the agent read this message."})
    );
    let missing = world.plugin.run(&["chat-read", "--item", "chat-none"]);
    assert_eq!(
        (missing.code, missing.err.trim()),
        (1, "There is no chat chat-none.")
    );
    let listed = world.plugin.run(&["chats"]).json();
    assert_eq!(listed["chats"][0]["title"], "-v is a flag-looking message");
    assert_eq!(listed["chats"][0]["harness"], "custom");
}

/// Each queued item's text, front first.
fn queued_texts(chat: &Value) -> Vec<&str> {
    chat["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "queued")
        .map(|item| item["text"].as_str().unwrap())
        .collect()
}

/// The queue ID of the queued item with `text`.
fn queue_id(chat: &Value, text: &str) -> String {
    chat["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "queued" && item["text"] == text)
        .and_then(|item| item["queue_id"].as_str())
        .unwrap_or_else(|| panic!("no queued {text}: {chat}"))
        .to_string()
}

#[test]
fn a_message_sent_during_a_turn_is_queued_and_runs_after_the_turn_ends() {
    let world = World::new();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello agent");
    world.wait_for(&id, "needs_you");
    world.send(&id, "Second");
    let queued = world.send(&id, "Third");
    assert_eq!(
        (&queued["status"], &queued["queue"]),
        (&json!("needs_you"), &json!(2))
    );
    let second = queue_id(&queued, "Second");
    let third = queue_id(&queued, "Third");
    assert_ne!(second, third);
    let shown = items(&queued);
    assert_eq!(shown.len(), 6);
    assert_eq!(
        shown[4],
        json!({"seq": 5, "kind": "queued", "status": "queued", "queue_id": &second,
               "text": "Second"})
    );
    assert_eq!(shown[5]["seq"], 6);

    // A queued message can be edited or removed.
    world
        .plugin
        .run(&[
            "chat-queue-edit",
            "--item",
            &id,
            "--queue",
            &third,
            "Third, edited",
        ])
        .json();
    let removed = world
        .plugin
        .run(&["chat-queue-remove", "--item", &id, "--queue", &second])
        .json();
    assert_eq!(removed["queue"], 1);
    assert_eq!(queued_texts(&removed), ["Third, edited"]);

    // The turn ends: the queued message becomes the next turn, which asks permission again.
    world.approve(&id, "allow");
    let next = world.wait_until(&id, "the queued turn", |chat| {
        chat["queue"] == 0 && chat["status"] == "needs_you"
    });
    let next_items = items(&next);
    assert_eq!(
        next_items[4],
        json!({"seq": 5, "kind": "agent", "text": "Chose allow."})
    );
    assert_eq!(
        next_items[5],
        json!({"seq": 6, "kind": "user", "text": "Third, edited"})
    );
    assert_eq!(world.prompt_texts(&id), ["Hello agent", "Third, edited"]);

    // A message already sent or removed can't be edited or removed.
    for late in [
        world
            .plugin
            .run(&["chat-queue-edit", "--item", &id, "--queue", &third, "late"]),
        world
            .plugin
            .run(&["chat-queue-remove", "--item", &id, "--queue", &second]),
    ] {
        assert_eq!(late.code, 1);
        assert!(late.err.contains("it was sent or removed"), "{}", late.err);
    }
    world.approve(&id, "allow");
    assert_eq!(world.wait_for(&id, "idle")["queue"], 0);
    stop(daemon);
}

#[test]
fn a_steer_cancels_the_running_turn_and_runs_the_steered_message_next() {
    let world = World::new();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Take it slow");
    world.wait_for(&id, "running");
    world.send(&id, "First in line");
    let queued = world.send(&id, "Steer me");
    let steer = queue_id(&queued, "Steer me");
    let steered = world
        .plugin
        .run(&["chat-steer", "--item", &id, "--queue", &steer])
        .json();
    assert_eq!(steered["status"], "cancelling");
    assert_eq!(queued_texts(&steered), ["Steer me", "First in line"]);

    // The daemon cancels the held turn, then sends the steered message, which asks permission.
    let next = world.wait_for(&id, "needs_you");
    assert_eq!(world.events(&id, "cancel").len(), 1);
    assert_eq!(world.prompt_texts(&id), ["Take it slow", "Steer me"]);
    assert_eq!(next["error"], Value::Null);
    assert_eq!(queued_texts(&next), ["First in line"]);
    assert_eq!(
        items(&next)[1],
        json!({"seq": 2, "kind": "user", "text": "Steer me"})
    );

    // Steering new text while the agent asks permission answers the request cancelled.
    let now = world
        .plugin
        .run(&["chat-steer", "--item", &id, "Now this"])
        .json();
    assert_eq!(now["status"], "cancelling");
    assert_eq!(queued_texts(&now), ["Now this", "First in line"]);
    let after = world.wait_for(&id, "needs_you");
    assert_eq!(
        world.prompt_texts(&id),
        ["Take it slow", "Steer me", "Now this"]
    );
    let permissions: Vec<&Value> = after["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "permission")
        .map(|item| &item["status"])
        .collect();
    assert_eq!(permissions, [&json!("cancelled"), &json!("waiting")]);
    assert!(
        world
            .events(&id, "answer")
            .iter()
            .any(|answer| answer["id"] == 101
                && answer["result"] == json!({"outcome": {"outcome": "cancelled"}})),
        "{:?}",
        world.events(&id, "answer")
    );

    // That turn ends: the message left in the queue runs.
    world.approve(&id, "allow");
    world.wait_until(&id, "the last queued turn", |chat| {
        chat["queue"] == 0 && chat["status"] == "needs_you"
    });
    assert_eq!(
        world.prompt_texts(&id).last().map(String::as_str),
        Some("First in line")
    );
    world.approve(&id, "reject");
    world.wait_for(&id, "idle");
    stop(daemon);
}

#[test]
fn a_steer_to_an_idle_chat_sends_at_once_and_a_waiting_chat_queues_another_message() {
    let world = World::new();
    let id = world.new_chat();
    let steered = world
        .plugin
        .run(&["chat-steer", "--item", &id, "Right away"])
        .json();
    assert_eq!(
        (&steered["status"], &steered["queue"]),
        (&json!("waiting"), &json!(0))
    );
    assert_eq!(
        items(&steered),
        [json!({"seq": 1, "kind": "user", "text": "Right away"})]
    );
    let queued = world
        .plugin
        .run(&["chat-send", "--item", &id, "Another"])
        .json();
    assert_eq!(queued["queue"], 1);
    let neither = world.plugin.run(&["chat-steer", "--item", &id]);
    assert_ne!(neither.code, 0);
}

#[test]
fn an_experiment_created_from_a_chat_links_to_it() {
    let world = World::new();
    let id = world.new_chat();
    let created = world
        .plugin
        .run_with(
            &["experiment-new", "--question", "q"],
            &[("GOLEM_CHAT_ID", id.as_str())],
        )
        .json();
    let other = world
        .plugin
        .run_with(&["experiment-new"], &[("GOLEM_CHAT_ID", "chat-none")])
        .json();
    assert_eq!(
        world.read(&id)["experiments"],
        json!([created["experiment_id"]])
    );
    assert_ne!(other["experiment_id"], created["experiment_id"]);
}

/// The deny rules in the config the devin stand-in was started with.
fn devin_deny(started: &Value) -> Vec<String> {
    serde_json::from_value(started["config"]["permissions"]["deny"].clone()).unwrap()
}

/// The mode each session/set_mode asked for.
fn modes_set(world: &World, id: &str) -> Vec<String> {
    world
        .events(id, "set_mode")
        .iter()
        .map(|entry| entry["mode"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_devin_chat_runs_in_bypass_mode_with_golems_deny_list_by_default_and_warns_once() {
    let world = World::presets(json!({}));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello");
    let chat = world.wait_for(&id, "needs_you");
    assert_eq!(chat["harness"], "devin");
    let started = world.started(&id);
    assert_eq!(started["asks"], "0");
    let state = world.plugin.state().display().to_string();
    let deny = devin_deny(&started);
    for rule in [
        "Exec(sudo)".to_string(),
        "Exec(git push)".into(),
        "Exec(security)".into(),
        "Write(~/.ssh/**)".into(),
        "Write(~/.claude/skills/**)".into(),
        format!("Write({state}/settings.json)"),
        format!("Write({state}/chats/.devin-data/**)"),
        format!("Write({}.daemon-lock)", world.plugin.db().display()),
    ] {
        assert!(deny.contains(&rule), "no {rule} in {deny:#?}");
    }
    assert!(
        !deny.iter().any(|rule| rule.contains("/experiments")),
        "{deny:#?}"
    );
    // Devin gets them as eevee's reject rules, whose hook refuses a call and lets the turn go on,
    // where a deny rule alone would end the turn.
    let hooks = started["config"]["hooks"]["PreToolUse"].as_array().unwrap();
    let hook = (hooks.iter())
        .filter_map(|hook| hook["hooks"][0]["command"].as_str())
        .find(|command| command.starts_with("exec perl -e "))
        .unwrap_or_else(|| panic!("no reject hook in {hooks:?}"));
    for rule in ["'Exec(pkill)'", "'Write(~/.ssh/**)'"] {
        assert!(hook.contains(rule), "no {rule} in {hook}");
    }
    assert_eq!(modes_set(&world, &id), ["bypass"]);
    // A second chat starts a second harness at full; the warning says it once.
    let other = world.new_chat();
    world.send(&other, "Hello");
    world.wait_for(&other, "needs_you");
    stop(daemon);
    let log = std::fs::read_to_string(world.daemon_log()).unwrap();
    assert_eq!(log.matches("runs at full").count(), 1, "{log}");
    assert!(log.contains("chat_level = \"ask\""), "{log}");
    // Without a stored GitHub token the agent keeps the user's gh login, and the daemon says so
    // once.
    assert_eq!(started["gh_token"], Value::Null);
    assert_eq!(log.matches("full GitHub login").count(), 1, "{log}");
    assert!(log.contains("golem set-github-token"), "{log}");
}

#[test]
fn a_stored_github_token_reaches_the_harness_as_gh_token_and_the_daemon_doesnt_warn() {
    let world = World::new();
    let path = format!(
        "{}:{}",
        world.keychain_bin(),
        std::env::var("PATH").unwrap_or_default()
    );
    let stored = world.plugin.run_input(
        &["set-github-token"],
        &[("PATH", &path)],
        "github_pat_reader123\n",
    );
    assert_eq!(stored.code, 0, "stderr: {}", stored.err);
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello");
    world.wait_for(&id, "needs_you");
    assert_eq!(world.started(&id)["gh_token"], "github_pat_reader123");
    stop(daemon);
    let log = std::fs::read_to_string(world.daemon_log()).unwrap();
    assert!(!log.contains("GitHub"), "{log}");
    assert!(!log.contains("github_pat_reader123"), "{log}");
}

#[test]
fn a_github_token_the_keychain_wont_give_stops_the_chats_start() {
    let world = World::new();
    let keychain = world.plugin.folder.path().join("keychain");
    std::fs::create_dir_all(&keychain).unwrap();
    std::fs::write(keychain.join("locked"), "").unwrap();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello");
    let chat = world.wait_for(&id, "idle");
    stop(daemon);
    let errors: Vec<Value> = items(&chat)
        .into_iter()
        .filter(|item| item["kind"] == "error")
        .collect();
    assert!(
        errors.iter().any(|item| item["text"]
            .as_str()
            .unwrap()
            .contains("Couldn't read the chat's GitHub token")),
        "{errors:#?}"
    );
    assert!(world.events(&id, "started").is_empty());
}

#[test]
fn at_chat_level_ask_a_devin_chat_asks_and_keeps_the_deny_list() {
    let world = World::presets(json!({"chat_level": "ask"}));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello");
    let chat = world.wait_for(&id, "needs_you");
    let started = world.started(&id);
    assert_eq!(started["asks"], "1");
    assert!(devin_deny(&started).contains(&"Exec(sudo)".to_string()));
    assert_eq!(modes_set(&world, &id), ["accept-edits"]);
    let asked = items(&chat);
    assert!(
        asked
            .iter()
            .any(|item| item["kind"] == "permission" && item["status"] == "waiting"),
        "{asked:#?}"
    );
    world.approve(&id, "allow");
    world.wait_for(&id, "idle");
    stop(daemon);
    let log = std::fs::read_to_string(world.daemon_log()).unwrap();
    assert!(!log.contains("runs at full"), "{log}");
}

#[test]
fn a_claude_chat_runs_in_bypass_permissions_with_the_deny_list_and_a_codex_chat_at_auto() {
    let world = World::presets(json!({"chat_harness": "claude"}));
    let daemon = world.daemon();
    let claude = world.new_chat();
    world
        .plugin
        .run(&["save-settings", r#"{"chat_harness": "codex"}"#])
        .json();
    let codex = world.new_chat();
    world.send(&claude, "Hello");
    world.send(&codex, "Hello");
    world.wait_for(&claude, "needs_you");
    world.wait_for(&codex, "needs_you");
    let started = world.started(&claude);
    assert_eq!(started["asks"], "0");
    let settings = &started["claude_settings"]["permissions"];
    assert_eq!(settings["defaultMode"], "bypassPermissions");
    let deny: Vec<String> = serde_json::from_value(settings["deny"].clone()).unwrap();
    let state = world.plugin.state().display().to_string();
    for rule in [
        "Bash(sudo *)".to_string(),
        "Bash(git push *)".into(),
        "Edit(~/.claude/skills/**)".into(),
        format!("Edit(/{state}/chats/{claude}/.claude/**)"),
    ] {
        assert!(deny.contains(&rule), "no {rule} in {deny:#?}");
    }
    // Codex has no rules by name, so it runs in its adapter's own mode, its sandbox.
    let started = world.started(&codex);
    assert_eq!(started["asks"], "0");
    assert_eq!(started["claude_settings"], Value::Null);
    // At ask, the claude chat's next harness has Claude's default mode, which asks, for a new
    // session; a loaded one keeps the mode it last ran in, so the agent still can't confirm.
    world.approve(&claude, "allow");
    world.wait_for(&claude, "idle");
    world
        .plugin
        .run(&["save-settings", r#"{"chat_level": "ask"}"#])
        .json();
    stop(daemon);
    let daemon = world.daemon();
    world.send(&claude, "Again");
    world.wait_for(&claude, "needs_you");
    let restarted = world.events(&claude, "started");
    let last = restarted.last().unwrap();
    assert_eq!(last["asks"], "0");
    assert_eq!(
        last["claude_settings"]["permissions"]["defaultMode"],
        "default"
    );
    stop(daemon);
}

#[test]
fn a_chat_keeps_the_harness_it_was_created_with() {
    let world = World::new();
    let custom = world.new_chat();
    let saved = world
        .plugin
        .run(&["save-settings", r#"{"chat_harness": "claude"}"#])
        .json();
    assert_eq!(saved["chat_harness"], "claude");
    let claude = world.plugin.run(&["chat-new"]).json();
    assert_eq!(claude["harness"], "claude");
    assert_eq!(world.read(&custom)["harness"], "custom");
}

#[test]
fn stop_holds_the_queue_until_resume() {
    let world = World::new();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Take it slow");
    world.wait_for(&id, "running");
    world.send(&id, "Later");
    world.plugin.run(&["chat-cancel", "--item", &id]);
    let stopped = world.wait_for(&id, "idle");
    assert_eq!(
        (&stopped["queue"], &stopped["queue_held"]),
        (&json!(1), &json!(true))
    );
    let resumed = world
        .plugin
        .run(&["chat-queue-resume", "--item", &id])
        .json();
    assert_eq!(
        (&resumed["queue"], &resumed["queue_held"]),
        (&json!(0), &json!(false))
    );
    assert_eq!(resumed["status"], "waiting");
    stop(daemon);
}

#[test]
fn stop_while_the_agent_asks_permission_declines_the_request_and_ends_the_turn() {
    let world = World::new();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Check the dates");
    world.wait_for(&id, "needs_you");
    let stopping = world.plugin.run(&["chat-cancel", "--item", &id]).json();
    assert_eq!(stopping["status"], "cancelling");
    let stopped = world.wait_for(&id, "idle");
    let permissions: Vec<Value> = items(&stopped)
        .into_iter()
        .filter(|item| item["kind"] == "permission")
        .map(|item| item["status"].clone())
        .collect();
    assert_eq!(permissions, [json!("cancelled")]);
    assert!(
        world
            .events(&id, "answer")
            .iter()
            .any(|answer| answer["id"] == 101
                && answer["result"] == json!({"outcome": {"outcome": "cancelled"}})),
        "{:?}",
        world.events(&id, "answer")
    );
    stop(daemon);
}

/// How many rows of chat `id` each chat table holds.
fn chat_rows(world: &World, id: &str) -> Vec<(&'static str, i64)> {
    let connection = rusqlite::Connection::open(world.plugin.db()).unwrap();
    [
        "chats",
        "chat_items",
        "chat_queue",
        "chat_queue_held",
        "chat_experiments",
    ]
    .into_iter()
    .map(|table| {
        let count = connection
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE chat_id = ?"),
                [id],
                |row| row.get(0),
            )
            .unwrap();
        (table, count)
    })
    .collect()
}

fn no_rows() -> Vec<(&'static str, i64)> {
    [
        "chats",
        "chat_items",
        "chat_queue",
        "chat_queue_held",
        "chat_experiments",
    ]
    .into_iter()
    .map(|table| (table, 0))
    .collect()
}

/// chat-delete's confirmation: the saved request and its fingerprint.
fn print_delete(world: &World, id: &str) -> (Value, String) {
    let printed = world.plugin.run(&["chat-delete", "--item", id, "--print"]);
    let fingerprint = printed.fingerprint();
    let saved = std::fs::read_to_string(world.plugin.state().join("chat-delete-request.json"));
    (serde_json::from_str(&saved.unwrap()).unwrap(), fingerprint)
}

#[test]
fn deleting_an_idle_chat_confirms_first_removes_its_rows_and_folder_and_keeps_its_experiments() {
    let world = World::new();
    let id = world.new_chat();
    let folder = world.plugin.state().join("chats").join(&id);
    assert!(folder.is_dir());
    let created = world
        .plugin
        .run_with(
            &["experiment-new", "--question", "Does more thinking help?"],
            &[("GOLEM_CHAT_ID", id.as_str())],
        )
        .json();
    let experiment = created["experiment_id"].as_str().unwrap();
    // No daemon runs, so the message waits unclaimed, and a second one queues behind it.
    world.send(
        &id,
        "Does more thinking help the judge agree with me on hard cases?",
    );
    world.send(&id, "And on easy ones?");

    // Without --print or --expect, nothing runs.
    assert_eq!(world.plugin.run(&["chat-delete", "--item", &id]).code, 2);
    let (request, fingerprint) = print_delete(&world, &id);
    assert_eq!(
        request["summary"],
        "Delete chat 'Does more thinking help the judge agree with me on hard case…'? \
         Its 2 messages are deleted. Its 1 experiment is kept."
    );
    assert_eq!(request["experiments_kept"], json!([experiment]));
    assert_eq!(request["folder"], folder.display().to_string());
    assert_eq!(world.read(&id)["status"], "waiting");

    // A message sent after the preview changes the request: exit 13, and Prompting Time asks again.
    world.send(&id, "One more");
    let stale = world
        .plugin
        .run(&["chat-delete", "--item", &id, "--expect", &fingerprint]);
    assert_eq!(stale.code, 13, "{}", stale.err);
    assert_eq!(world.read(&id)["queue"], 2);

    let (request, fingerprint) = print_delete(&world, &id);
    assert!(
        request["summary"]
            .as_str()
            .unwrap()
            .contains("Its 3 messages are deleted."),
        "{request}"
    );
    let done = world
        .plugin
        .run(&["chat-delete", "--item", &id, "--expect", &fingerprint]);
    assert_eq!(
        (done.code, done.out.trim()),
        (0, format!("Deleted {id}.").as_str()),
        "{}",
        done.err
    );
    assert_eq!(chat_rows(&world, &id), no_rows());
    assert!(!folder.exists());
    assert_eq!(world.plugin.run(&["chats"]).json()["chats"], json!([]));
    let gone = world.plugin.run(&["chat-read", "--item", &id]);
    assert!(
        gone.err.contains(&format!("There is no chat {id}.")),
        "{}",
        gone.err
    );
    let again = world.plugin.run(&["chat-delete", "--item", &id, "--print"]);
    assert_eq!(again.code, 1);

    // The experiment stays, and opens with no chat to link to.
    let listed = world.plugin.run(&["experiments"]).json();
    assert_eq!(listed["experiments"][0]["experiment_id"], experiment);
    let status = world
        .plugin
        .run(&["experiment-status", "--item", experiment])
        .json();
    assert_eq!(status["experiment_id"], experiment);
}

#[test]
fn deleting_a_chat_during_a_turn_has_the_daemon_cancel_the_turn_stop_the_harness_and_delete_it() {
    let world = World::new();
    let daemon = world.daemon();
    let id = world.new_chat();
    let folder = world.plugin.state().join("chats").join(&id);
    let transcripts = world
        .plugin
        .state()
        .join("chats")
        .join(".transcripts")
        .join(&id);
    world.send(&id, "Take it slow");
    world.wait_for(&id, "running");
    world.send(&id, "Queued behind it");
    assert!(transcripts.is_dir(), "the session keeps its transcript");
    let started = world.events(&id, "started");
    assert_eq!(started.len(), 1);

    let (request, fingerprint) = print_delete(&world, &id);
    assert_eq!(
        request["summary"],
        "Delete chat 'Take it slow'? Its 2 messages are deleted. Golem stops its agent's turn first."
    );
    let asked = Instant::now();
    let done = world
        .plugin
        .run(&["chat-delete", "--item", &id, "--expect", &fingerprint]);
    assert_eq!(done.code, 0, "{}", done.err);
    assert!(
        done.out.contains("Golem's daemon stops its agent"),
        "{}",
        done.out
    );
    // Gone for the page at once, while the daemon stops the agent.
    assert_eq!(world.plugin.run(&["chats"]).json()["chats"], json!([]));
    assert_ne!(world.plugin.run(&["chat-read", "--item", &id]).code, 0);
    assert_ne!(
        world.plugin.run(&["chat-send", "--item", &id, "more"]).code,
        0
    );

    let deadline = Instant::now() + Duration::from_secs(60);
    while folder.exists() || transcripts.exists() || chat_rows(&world, &id) != no_rows() {
        assert!(
            Instant::now() < deadline,
            "the chat wasn't deleted: {:?}\ndaemon: {}",
            chat_rows(&world, &id),
            std::fs::read_to_string(world.daemon_log()).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // The stand-in holds a slow turn until session/cancel, and the daemon waits 30 s for an agent
    // that ignores it, so a quicker delete shows the turn was cancelled.
    assert!(
        asked.elapsed() < Duration::from_secs(20),
        "{:?}",
        asked.elapsed()
    );
    let log = std::fs::read_to_string(world.daemon_log()).unwrap();
    assert!(
        log.contains(&format!("golem daemon: deleted {id}")),
        "{log}"
    );
    stop(daemon);
}

/// How many times the daemon's log says it started serving.
fn servings(world: &World) -> usize {
    std::fs::read_to_string(world.daemon_log())
        .unwrap_or_default()
        .matches("golem daemon: serving ")
        .count()
}

fn wait_for_servings(world: &World, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while servings(world) < count {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for serving #{count}: {}",
            std::fs::read_to_string(world.daemon_log()).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn sigusr1_restarts_the_daemon_in_place_once_no_chat_turn_runs() {
    let world = World::new();
    let mut daemon = world.daemon();
    wait_for_servings(&world, 1);
    let id = world.new_chat();
    world.send(&id, "Hello agent");
    world.wait_for(&id, "needs_you");

    // A turn waits on the user, so the restart waits too.
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(daemon.id() as i32, libc::SIGUSR1) };
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(servings(&world), 1);
    assert_eq!(world.read(&id)["status"], "needs_you");

    // Once the turn ends, the daemon re-executes under the same process ID and serves again.
    world.approve(&id, "allow");
    world.wait_for(&id, "idle");
    wait_for_servings(&world, 2);
    assert!(
        daemon.try_wait().unwrap().is_none(),
        "the daemon kept its process"
    );
    let log = std::fs::read_to_string(world.daemon_log()).unwrap();
    assert!(log.contains("golem daemon: restarting"), "{log}");

    // The restarted daemon hosts the chat's next turn.
    world.send(&id, "Hello again");
    world.wait_for(&id, "needs_you");
    stop(daemon);
}
