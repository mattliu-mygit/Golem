//! The chat end to end, through the binary and the daemon: the chat_harness setting chooses a
//! custom command, the stand-in ACP agent `fixtures/fake-acp-harness`; a message streams merged
//! agent text, a tool call, and a permission request the page answers; a cancel stops a turn; and
//! after a daemon restart the next message loads the chat's session again. Also the chat actions'
//! refusals and the link from an experiment its agent created.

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

struct World {
    plugin: Plugin,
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
        let plugin = Plugin::new();
        let harness = json!({"command": ["python3", HARNESS], "env": {"FAKE_ACP": "1"}});
        plugin.write_state("settings.json", &json!({"chat_harness": harness}));
        World {
            plugin,
            daemons: RefCell::default(),
        }
    }

    fn daemon_log(&self) -> PathBuf {
        self.plugin.folder.path().join("daemon.log")
    }

    /// Starts a daemon in Devin Desktop's environment, which the harness must not inherit.
    fn daemon(&self) -> Child {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.daemon_log())
            .unwrap();
        let child = self
            .plugin
            .command(&["daemon"], &[("ACP_BACKEND", "windsurf")])
            .stderr(log)
            .spawn()
            .unwrap();
        self.daemons.borrow_mut().push(child.id());
        child
    }

    fn new_chat(&self) -> String {
        let created = self.plugin.run(&["chat-new"]).json();
        assert_eq!(created["status"], "idle");
        assert_eq!(created["harness"], "custom");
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
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let chat = self.read(id);
            if chat["status"] == status {
                return chat;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {status}: {chat}\ndaemon: {}",
                std::fs::read_to_string(self.daemon_log()).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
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
            json!({"seq": 4, "kind": "permission", "request_id": "101", "title": "Run gh api",
                   "options": options(), "status": "waiting"}),
        ]
    );
    let busy = world
        .plugin
        .run(&["chat-send", "--item", &id, "Are you there?"]);
    assert_eq!(busy.code, 1);
    assert!(
        busy.err.contains(&format!("Chat {id} is needs_you")),
        "{}",
        busy.err
    );
    let wrong = world.plugin.run(&[
        "chat-approve",
        "--item",
        &id,
        "--request",
        "101",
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
            "101",
            "--option",
            "allow",
        ])
        .json();
    let done = world.wait_for(&id, "idle");
    let done_items = items(&done);
    assert_eq!(
        done_items[3],
        json!({"seq": 4, "kind": "permission", "request_id": "101", "title": "Run gh api",
               "options": options(), "status": "answered", "answer": "allow"})
    );
    assert_eq!(
        done_items[4],
        json!({"seq": 5, "kind": "agent", "text": "Chose allow."})
    );
    assert_eq!(done_items.len(), 5);
    assert_eq!(done["error"], Value::Null);

    // The harness ran in the chat's folder with its ID, without Devin Desktop's variable.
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
    assert_eq!(started["fake_acp"], "1");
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
            .contains("# Hill-climb a skill with Monopole")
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
            "101",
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

#[test]
fn an_experiment_created_from_a_chat_links_to_it() {
    let world = World::new();
    let id = world.new_chat();
    let created = world
        .plugin
        .run_with(
            &["experiment-new", "--question", "q"],
            &[("MONOPOLE_CHAT_ID", id.as_str())],
        )
        .json();
    let other = world
        .plugin
        .run_with(&["experiment-new"], &[("MONOPOLE_CHAT_ID", "chat-none")])
        .json();
    assert_eq!(
        world.read(&id)["experiments"],
        json!([created["experiment_id"]])
    );
    assert_ne!(other["experiment_id"], created["experiment_id"]);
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
