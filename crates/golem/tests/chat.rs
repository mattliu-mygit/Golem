//! The chat end to end, through the binary and the daemon, which runs eevee-chat's host: the
//! agents are eevee's stand-ins (`eevee::fake`) on the daemon's `PATH` (`acp-agent` as `devin`
//! and, with `--cursor`, Cursor's `agent`; `claude-session` as `claude`; `codex-app-server` as
//! `codex`), each logging what it saw to `agent-log.jsonl` in the chat's folder. A message
//! streams the agent's reply and tool steps; an approval waits for the answer Prompting Time
//! confirmed (`chat-approve --print`, then `--expect`); after a daemon restart, the next message
//! resumes the chat's session.
//! A message sent during a turn waits in the queue, where it can be edited or removed, and runs
//! once the turn ends; a steer stops the running turn and runs its message next; a stop holds the
//! queue and denies what the agent waits on. The agent calls Golem's tools through `golem mcp`,
//! and the experiment it creates links to the chat. Also the levels and deny lists each agent
//! gets, the chat's GitHub token, chat-delete, which keeps the chat's experiments and has the
//! daemon stop a running turn first, and the daemon's restart in place.

mod common;

use eevee_os::spawn::Spawn;
use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant};

use common::Plugin;
use prompting_time_plugin::confirm::TEST_CONFIRM_VAR;
use serde_json::{Value, json};

/// The stand-in for macOS's `security` every daemon here finds first, so no chat reads the user's
/// Keychain.
const FAKE_SECURITY: &str = include_str!("fixtures/fake-security");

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

/// The `python3` on this process's `PATH`, which runs the stand-ins.
fn python() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|folder| folder.join("python3"))
        .find(|candidate| candidate.is_file())
        .expect("python3 on PATH")
}

impl World {
    /// A run database and `settings`, and the stand-in agents.
    fn new(settings: Value) -> World {
        let plugin = Plugin::new();
        plugin.write_settings(&settings);
        let stand_ins = eevee::fake::stand_ins(&plugin.folder.path().join("stand-ins")).unwrap();
        let bin = plugin.folder.path().join("bin");
        stand_ins.install(&bin, &python()).unwrap();
        common::fake_bin(plugin.folder.path(), &[("security", FAKE_SECURITY)]);
        World {
            plugin,
            daemons: RefCell::default(),
        }
    }

    /// Devin, asking before what its mode needs permission for.
    fn asking() -> World {
        World::new(json!({"chat_level": "ask"}))
    }

    fn daemon_log(&self) -> PathBuf {
        self.plugin.folder.path().join("daemon.log")
    }

    fn log_text(&self) -> String {
        std::fs::read_to_string(self.daemon_log()).unwrap_or_default()
    }

    /// The stand-ins first, then the system's tools.
    fn path(&self) -> String {
        format!("{}/bin:/usr/bin:/bin", self.plugin.folder.path().display())
    }

    /// Starts a daemon in Devin Desktop's environment, which the agent must not inherit, with a
    /// variable of the daemon's own, which it must.
    fn daemon(&self) -> Child {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.daemon_log())
            .unwrap();
        let path = self.path();
        let env = [
            ("ACP_BACKEND", "windsurf"),
            ("GOLEM_TEST_PASSTHROUGH", "1"),
            ("PATH", path.as_str()),
        ];
        let child = self
            .plugin
            .command(&["daemon"], &env)
            .stderr(log)
            .spawn_locked()
            .unwrap();
        self.daemons.borrow_mut().push(child.id());
        child
    }

    fn new_chat(&self) -> String {
        let created = self.plugin.run(&["chat-new"]).json();
        assert_eq!(created["chat"]["status"], "idle");
        assert_eq!(created["chat"]["items"], json!([]));
        created["chat_id"].as_str().unwrap().to_string()
    }

    fn read(&self, id: &str) -> Value {
        self.plugin.run(&["chat-read", "--item", id]).json()
    }

    fn send(&self, id: &str, text: &str) -> Value {
        self.plugin.run(&["chat-send", "--item", id, text]).json()
    }

    fn act(&self, args: &[&str]) -> Value {
        self.plugin.run(args).json()
    }

    /// The chat once its status is `status`.
    fn wait_for(&self, id: &str, status: &str) -> Value {
        self.wait_until(id, status, |chat| chat["chat"]["status"] == status)
    }

    /// The chat once its `n`th turn has ended and it is idle.
    fn ended(&self, id: &str, n: usize) -> Value {
        self.wait_until(id, &format!("turn {n}'s end"), |chat| {
            chat["chat"]["status"] == "idle" && kinds(chat, "ended").len() == n
        })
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
                "timed out waiting for {what}: {chat:#}\ndaemon: {}",
                self.log_text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// `chat-approve`'s confirmation of `answer` to the waiting `request`: its saved text and
    /// fingerprint.
    fn print_answer(&self, id: &str, request: &str, answer: &[&str]) -> (String, String) {
        let mut args = vec!["chat-approve", "--item", id, "--request", request];
        args.extend(answer);
        args.push("--print");
        let fingerprint = self.plugin.run(&args).fingerprint();
        let saved = self.plugin.state().join("chat-approve-request.json");
        (std::fs::read_to_string(saved).unwrap(), fingerprint)
    }

    /// Answers the waiting `request` with `answer`, as Prompting Time does once the user
    /// confirmed it.
    fn answer(&self, id: &str, request: &str, answer: &[&str]) -> Value {
        let (_, fingerprint) = self.print_answer(id, request, answer);
        let mut args = vec!["chat-approve", "--item", id, "--request", request];
        args.extend(answer);
        args.extend(["--expect", &fingerprint]);
        self.plugin.run(&args).json()
    }

    /// The chat's working folder, the agent's workdir.
    fn folder(&self, id: &str) -> PathBuf {
        self.plugin.state().join("chat-work").join(id)
    }

    /// What the stand-in agent logged in the chat's folder.
    fn agent_log(&self, id: &str) -> Vec<Value> {
        let path = self.folder(id).join("agent-log.jsonl");
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn events(&self, id: &str, event: &str) -> Vec<Value> {
        self.agent_log(id)
            .into_iter()
            .filter(|entry| entry["event"] == event)
            .collect()
    }

    /// The text of each prompt the stand-in ACP agent got, its last block only.
    fn prompt_texts(&self, id: &str) -> Vec<String> {
        self.events(id, "prompt")
            .iter()
            .map(|entry| {
                let blocks = entry["prompt"].as_array().unwrap();
                blocks.last().unwrap()["text"].as_str().unwrap().to_string()
            })
            .collect()
    }
}

fn stop(mut child: Child) {
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let _ = child.wait();
}

/// The chat's items of `kind`.
fn kinds(chat: &Value, kind: &str) -> Vec<Value> {
    (chat["chat"]["items"].as_array().unwrap().iter())
        .filter(|item| item["kind"] == kind)
        .cloned()
        .collect()
}

/// The chat's items as `kind: text`: a message's text, a step's or approval's title and status,
/// a note's text, and an end's reason.
fn said(chat: &Value) -> Vec<String> {
    (chat["chat"]["items"].as_array().unwrap().iter())
        .map(|item| {
            let field = |key: &str| item[key].as_str().unwrap_or_default().to_string();
            let kind = field("kind");
            let text = match kind.as_str() {
                "user" | "assistant" | "note" => field("text"),
                "step" | "approval" => format!("{} ({})", field("title"), field("status")),
                "ended" => field("reason"),
                _ => item.to_string(),
            };
            format!("{kind}: {text}")
        })
        .collect()
}

/// The id of the approval the chat waits on.
fn waiting(chat: &Value) -> String {
    let found = kinds(chat, "approval")
        .into_iter()
        .find(|item| item["status"] == "waiting");
    found.unwrap_or_else(|| panic!("nothing waits: {chat:#}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The queued messages' texts, front first.
fn queued_texts(chat: &Value) -> Vec<String> {
    (chat["chat"]["queue"].as_array().unwrap().iter())
        .map(|message| message["text"].as_str().unwrap().to_string())
        .collect()
}

/// The id of the queued message `text`.
fn queue_id(chat: &Value, text: &str) -> String {
    (chat["chat"]["queue"].as_array().unwrap().iter())
        .find(|message| message["text"] == text)
        .and_then(|message| message["id"].as_str())
        .unwrap_or_else(|| panic!("no queued {text}: {chat}"))
        .to_string()
}

/// The words a stand-in Devin started with after `--config`: its config, with the run's rules.
fn devin_config(started: &Value) -> Value {
    let argv: Vec<String> = serde_json::from_value(started["argv"].clone()).unwrap();
    let at = argv.iter().position(|word| word == "--config").unwrap();
    serde_json::from_str(&std::fs::read_to_string(&argv[at + 1]).unwrap()).unwrap()
}

#[test]
fn a_chat_streams_the_agents_reply_waits_for_a_confirmed_answer_and_survives_a_restart() {
    let world = World::asking();
    let daemon = world.daemon();
    let id = world.new_chat();
    let sent = world.send(&id, "Hello agent");
    assert_eq!(said(&sent), ["user: Hello agent"]);
    let done = world.ended(&id, 1);
    assert_eq!(
        said(&done),
        [
            "user: Hello agent",
            "assistant: Hello world.",
            "step: Read notes.txt (completed)",
            "assistant: Done.",
            "ended: completed",
        ]
    );
    assert_eq!(done["harness"], "devin");

    // The agent ran in the chat's folder with the daemon's environment, without Devin Desktop's
    // variable, and its first prompt carries the skill before the user's text.
    let started = &world.events(&id, "started")[0];
    assert!(
        started["cwd"]
            .as_str()
            .unwrap()
            .ends_with(&format!("chat-work/{id}")),
        "{started}"
    );
    assert_eq!(started["env"]["ACP_BACKEND"], Value::Null);
    assert_eq!(started["env"]["GOLEM_TEST_PASSTHROUGH"], "1");
    let blocks = world.events(&id, "prompt")[0]["prompt"].clone();
    let blocks = blocks.as_array().unwrap();
    assert!(
        blocks[0]["text"]
            .as_str()
            .unwrap()
            .contains("# Hill-climb a skill with Golem")
    );
    assert_eq!(blocks.last().unwrap()["text"], "Hello agent");
    // Golem's tools are the session's one MCP server.
    let new = &world.events(&id, "new")[0];
    assert_eq!(new["params"]["mcpServers"][0]["name"], "golem");

    // The agent asks; the answer waits for Prompting Time's confirmation, and goes on once given.
    world.send(&id, "approve it");
    let asked = world.wait_for(&id, "needs_you");
    let request = waiting(&asked);
    assert_eq!(
        said(&asked).last().unwrap(),
        "approval: Run make build (waiting)"
    );
    world.answer(&id, &request, &["--option", "allow"]);
    let answered = world.ended(&id, 2);
    assert_eq!(
        said(&answered)[5..],
        [
            "user: approve it",
            // The stand-in never says the call finished, so it keeps the last status it said.
            "step: Run make build (pending)",
            "approval: Run make build (answered)",
            "assistant: Chose allow.",
            "ended: completed",
        ]
    );
    stop(daemon);

    // A new daemon loads the chat's session again, its replay not shown.
    let daemon = world.daemon();
    world.send(&id, "Still there?");
    let after = world.ended(&id, 3);
    let loads = world.events(&id, "load");
    assert_eq!(loads.len(), 1);
    assert_eq!(loads[0]["params"]["sessionId"], "session-1");
    assert!(
        !said(&after).contains(&"assistant: (an old reply, replayed)".to_string()),
        "{after:#}"
    );
    assert_eq!(
        world.prompt_texts(&id).last().map(String::as_str),
        Some("Still there?")
    );
    assert_eq!(world.events(&id, "started").len(), 2);
    stop(daemon);
}

#[test]
fn an_answer_runs_only_as_confirmed_and_guidance_steers_the_turn() {
    let world = World::asking();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "approve it");
    let request = waiting(&world.wait_for(&id, "needs_you"));

    // The text Prompting Time shows names the chat, what the agent asks, and the answer.
    let (text, fingerprint) = world.print_answer(&id, &request, &["--option", "allow"]);
    let shown: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(shown["context"], "Golem's Hill climbs chat");
    assert_eq!(shown["agent_asks"], "Run make build");
    assert_eq!(shown["answer"], "Allow once");
    use sha2::Digest;
    assert_eq!(
        fingerprint,
        hex::encode(sha2::Sha256::digest(text.as_bytes()))
    );
    // Without --print or --expect nothing runs; another answer than the one confirmed exits 13.
    let bare = &[
        "chat-approve",
        "--item",
        &id,
        "--request",
        &request,
        "--option",
        "allow",
    ];
    assert_eq!(world.plugin.run(bare).code, 1);
    // The chat's agent can't confirm its own answer from its shell.
    let confirmed = [
        "chat-approve",
        "--item",
        &id,
        "--request",
        &request,
        "--option",
        "allow",
        "--expect",
        &fingerprint,
    ];
    let by_agent = world
        .plugin
        .run_with(&confirmed, &[("EEVEE_CHAT_AGENT", id.as_str())]);
    assert_eq!(by_agent.code, 1, "{}", by_agent.err);
    assert!(
        by_agent.err.contains("an agent started this"),
        "{}",
        by_agent.err
    );
    let other = world.plugin.run(&[
        "chat-approve",
        "--item",
        &id,
        "--request",
        &request,
        "--option",
        "reject",
        "--expect",
        &fingerprint,
    ]);
    assert_eq!(other.code, 13, "{}", other.err);
    let wrong = world.plugin.run(&[
        "chat-approve",
        "--item",
        &id,
        "--request",
        &request,
        "--option",
        "always",
        "--print",
    ]);
    assert_eq!(wrong.code, 1);
    assert!(
        wrong.err.contains("always isn't one of allow, reject"),
        "{}",
        wrong.err
    );
    assert_eq!(world.read(&id)["chat"]["status"], "needs_you");

    // Guidance goes with the option that rejects the call once, and runs next as the user's.
    let allow_guided = world.plugin.run(&[
        "chat-approve",
        "--item",
        &id,
        "--request",
        &request,
        "--option",
        "allow",
        "--guide",
        "x",
        "--print",
    ]);
    assert_eq!(allow_guided.code, 1, "{}", allow_guided.out);
    world.answer(
        &id,
        &request,
        &["--option", "reject", "--guide", "Run make test instead"],
    );
    let guided = world.ended(&id, 2);
    assert_eq!(
        said(&guided).last().unwrap(),
        "ended: completed",
        "{guided:#}"
    );
    let prompts = world.prompt_texts(&id);
    assert!(
        prompts[1].contains("My guidance: Run make test instead"),
        "{prompts:?}"
    );
    stop(daemon);
}

#[test]
fn a_message_the_daemon_hasnt_run_can_be_stopped_and_an_empty_one_is_refused() {
    let world = World::new(json!({}));
    let id = world.new_chat();
    let empty = world.plugin.run(&["chat-send", "--item", &id, "  "]);
    assert_eq!(empty.code, 1);
    assert!(
        empty.err.contains("a message needs some text"),
        "{}",
        empty.err
    );
    assert_eq!(
        world.send(&id, "-v is a flag-looking message")["chat"]["status"],
        "waiting"
    );
    let stopped = world.act(&["chat-cancel", "--item", &id]);
    assert_eq!(stopped["chat"]["status"], "idle");
    assert_eq!(
        said(&stopped)[1],
        "note: Stopped before the agent read this message."
    );
    for missing in ["chat-00000000", "chat-none"] {
        let read = world.plugin.run(&["chat-read", "--item", missing]);
        assert_eq!(
            (read.code, read.err.trim()),
            (1, format!("There is no chat {missing}.").as_str())
        );
    }
    let listed = world.act(&["chats"]);
    assert_eq!(listed["chats"][0]["title"], "-v is a flag-looking message");
    assert_eq!(listed["chats"][0]["harness"], "devin");
}

#[test]
fn a_message_sent_during_a_turn_is_queued_and_runs_after_the_turn_ends() {
    let world = World::asking();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "approve it");
    let request = waiting(&world.wait_for(&id, "needs_you"));
    world.send(&id, "Second");
    let queued = world.send(&id, "Third");
    assert_eq!(queued_texts(&queued), ["Second", "Third"]);
    let (second, third) = (queue_id(&queued, "Second"), queue_id(&queued, "Third"));

    // A queued message can be edited or removed.
    world.act(&[
        "chat-queue-edit",
        "--item",
        &id,
        "--queue",
        &third,
        "Third, edited",
    ]);
    let removed = world.act(&["chat-queue-remove", "--item", &id, "--queue", &second]);
    assert_eq!(queued_texts(&removed), ["Third, edited"]);

    // The turn ends: the queued message becomes the next turn.
    world.answer(&id, &request, &["--option", "allow"]);
    let next = world.ended(&id, 2);
    assert!(queued_texts(&next).is_empty());
    assert_eq!(world.prompt_texts(&id), ["approve it", "Third, edited"]);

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
    stop(daemon);
}

#[test]
fn chat_read_pages_a_chat_by_seq_newest_last() {
    let world = World::asking();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "First");
    world.ended(&id, 1);
    world.send(&id, "Second");
    let whole = world.ended(&id, 2);
    stop(daemon);
    let items = whole["chat"]["items"].as_array().unwrap();
    let total = items.len();
    assert!(total >= 4, "{whole}");
    assert!(whole["chat"].get("first_seq").is_none(), "{whole}");
    let window = |args: &[&str]| {
        let read = world.act(&[&["chat-read", "--item", &id], args].concat());
        let first = read["chat"]["first_seq"].as_u64().unwrap() as usize;
        let shown = read["chat"]["items"].as_array().unwrap().clone();
        assert_eq!(shown, items[first..first + shown.len()], "{read}");
        assert_eq!(read["chat"]["total"], total, "{read}");
        assert_eq!(read["experiments"], whole["experiments"]);
        // The title is the first message, though the window may not hold it.
        assert_eq!(read["title"], "First");
        let flags = (&read["chat"]["has_older"], &read["chat"]["has_newer"]);
        (first, shown.len(), flags.0.clone(), flags.1.clone())
    };
    let (t, yes, no) = (total, json!(true), json!(false));
    // The newest 2, then the 2 before them, as the page reads older items.
    assert_eq!(
        window(&["--limit", "2"]),
        (t - 2, 2, yes.clone(), no.clone())
    );
    let before = (t - 2).to_string();
    let older = window(&["--limit", "2", "--before", &before]);
    assert_eq!(older, (t - 4, 2, json!(t > 4), yes.clone()));
    // --after gives the items added after a seq; --before alone takes the default limit.
    assert_eq!(
        window(&["--after", "0", "--limit", "1"]),
        (1, 1, yes.clone(), json!(t > 2))
    );
    assert_eq!(window(&["--before", "1"]), (0, 1, no.clone(), yes));
    // Both at once, or a limit of 0, are refused.
    for args in [&["--before", "2", "--after", "0"][..], &["--limit", "0"]] {
        let refused = world
            .plugin
            .run(&[&["chat-read", "--item", &id], args].concat());
        assert_eq!(refused.code, 1, "{}", refused.err);
    }
}

#[test]
fn a_steer_stops_the_running_turn_and_runs_the_steered_message_next() {
    let world = World::new(json!({}));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Take it slow");
    world.wait_for(&id, "running");
    world.send(&id, "First in line");
    let queued = world.send(&id, "Steer me");
    let steer = queue_id(&queued, "Steer me");
    let steered = world.act(&["chat-steer", "--item", &id, "--queue", &steer]);
    assert_eq!(steered["chat"]["status"], "stopping");
    assert_eq!(queued_texts(&steered), ["Steer me", "First in line"]);

    // The daemon stops the held turn, then runs the steered message, then the one left.
    world.ended(&id, 3);
    assert_eq!(world.events(&id, "cancel").len(), 1);
    assert_eq!(
        world.prompt_texts(&id),
        ["Take it slow", "Steer me", "First in line"]
    );

    // Steering new text on an idle chat runs it at once; without text or a queued message,
    // nothing is steered.
    let now = world.act(&["chat-steer", "--item", &id, "Right away"]);
    assert_eq!(now["chat"]["status"], "waiting");
    assert_ne!(world.plugin.run(&["chat-steer", "--item", &id]).code, 0);
    world.ended(&id, 4);
    stop(daemon);
}

#[test]
fn stop_holds_the_queue_until_resumed_and_denies_what_the_agent_waits_on() {
    let world = World::asking();
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Take it slow");
    world.wait_for(&id, "running");
    world.send(&id, "Later");
    world.act(&["chat-cancel", "--item", &id]);
    let stopped = world.ended(&id, 1);
    assert_eq!(queued_texts(&stopped), ["Later"]);
    assert_eq!(stopped["chat"]["queue_held"], true);
    assert_eq!(said(&stopped)[1..], ["ended: interrupted"]);
    let resumed = world.act(&["chat-queue-resume", "--item", &id]);
    assert_eq!(resumed["chat"]["queue_held"], false);
    assert_eq!(resumed["chat"]["status"], "waiting");
    world.ended(&id, 2);

    // A stop while the agent asks answers the request cancelled.
    world.send(&id, "approve it");
    world.wait_for(&id, "needs_you");
    assert_eq!(
        world.act(&["chat-cancel", "--item", &id])["chat"]["status"],
        "stopping"
    );
    let denied = world.ended(&id, 3);
    assert_eq!(
        kinds(&denied, "approval")[0]["status"],
        "cancelled",
        "{denied:#}"
    );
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

#[test]
fn the_agent_creates_an_experiment_with_golems_tool_and_it_links_to_the_chat() {
    let world = World::new(json!({}));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(
        &id,
        r#"mcp golem experiment_new {"question": "Does more thinking help?"}"#,
    );
    let done = world.ended(&id, 1);
    let called = &world.events(&id, "mcp")[0];
    assert_eq!(
        called["tools"],
        json!([
            "experiment_new",
            "experiment_plan",
            "experiment_status",
            "experiment_results",
            "experiment_view_add",
            "experiment_view_remove",
            "propose"
        ])
    );
    let text = called["called"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let made: Value = serde_json::from_str(text).unwrap();
    assert_eq!(done["experiments"], json!([made["experiment_id"]]));
    assert_eq!(made["plan"]["question"], "Does more thinking help?");
    // Experiments made outside the chat link to none.
    world.act(&["experiment-new", "--question", "q"]);
    assert_eq!(world.read(&id)["experiments"].as_array().unwrap().len(), 1);
    stop(daemon);
}

#[test]
fn a_devin_chat_runs_in_bypass_mode_with_golems_deny_list_by_default_and_warns_once() {
    let world = World::new(json!({}));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello");
    world.ended(&id, 1);
    let started = &world.events(&id, "started")[0];
    let config = devin_config(started);
    let deny: Vec<String> = serde_json::from_value(config["permissions"]["deny"].clone()).unwrap();
    let state = world.plugin.state().display().to_string();
    for rule in [
        "Exec(sudo)".to_string(),
        "Exec(git push)".into(),
        "Exec(security)".into(),
        "Write(~/.ssh/**)".into(),
        "Write(~/.claude/skills/**)".into(),
        format!("Write({state}/settings.toml)"),
        format!("Write({state}/chats/**)"),
        format!("Write({}.daemon-lock)", world.plugin.db().display()),
        format!("Write({}.chat-host)", world.plugin.db().display()),
    ] {
        assert!(deny.contains(&rule), "no {rule} in {deny:#?}");
    }
    // The agent's file tools write its experiments' folders and its own working folder, but
    // not the folder's own agent config.
    assert!(
        !deny.iter().any(|rule| rule.contains("/experiments")),
        "{deny:#?}"
    );
    let work = format!("{state}/chat-work");
    assert!(!deny.contains(&format!("Write({work}/**)")), "{deny:#?}");
    assert!(
        deny.contains(&format!("Write({work}/{id}/.devin/**)")),
        "{deny:#?}"
    );
    let allow: Vec<String> =
        serde_json::from_value(config["permissions"]["allow"].clone()).unwrap();
    assert!(allow.contains(&"mcp__golem__*".to_string()), "{allow:#?}");
    let modes: Vec<Value> = (world.events(&id, "mode").iter())
        .map(|entry| entry["params"]["modeId"].clone())
        .collect();
    assert_eq!(modes, [json!("bypass")]);
    // A second chat starts a second session at full; the warning says it once.
    let other = world.new_chat();
    world.send(&other, "Hello");
    world.ended(&other, 1);
    stop(daemon);
    let log = world.log_text();
    assert_eq!(log.matches("runs at full").count(), 1, "{log}");
    assert!(log.contains("chat_level = \"ask\""), "{log}");
    // Without a stored GitHub token the agent keeps the user's gh login, and the daemon says so
    // once; on a system without the Keychain, that none can be stored.
    assert_eq!(started["env"]["GH_TOKEN"], Value::Null);
    let warning = if cfg!(target_os = "macos") {
        "full GitHub login"
    } else {
        "no Keychain"
    };
    assert_eq!(log.matches(warning).count(), 1, "{log}");
}

#[test]
fn a_claude_chat_runs_at_full_with_the_deny_list_and_a_codex_chat_at_auto_both_at_high_effort() {
    let world = World::new(json!({"chat_harness": "claude"}));
    let daemon = world.daemon();
    let claude = world.new_chat();
    world.act(&["save-settings", r#"{"chat_harness": "codex"}"#]);
    let codex = world.new_chat();
    assert_eq!(world.read(&claude)["harness"], "claude");
    assert_eq!(world.read(&codex)["harness"], "codex");
    world.send(&claude, "Hello");
    world.send(&codex, "Hello");
    world.ended(&claude, 1);
    // Codex's first input carries the skill, whose words make the stand-in ask to run a
    // command, as it does at every level, which waits for the user's confirmed answer.
    let request = waiting(&world.wait_for(&codex, "needs_you"));
    world.answer(&codex, &request, &["--option", "accept"]);
    world.ended(&codex, 1);
    // Golem's tool runs without asking.
    world.send(
        &codex,
        r#"mcp golem experiment_new {"question": "Does more thinking help?"}"#,
    );
    let done = world.ended(&codex, 2);
    assert_eq!(kinds(&done, "approval").len(), 1, "{done:#}");
    assert_eq!(world.events(&codex, "mcp").len(), 1);
    assert_eq!(done["experiments"].as_array().unwrap().len(), 1, "{done:#}");
    let argv: Vec<String> =
        serde_json::from_value(world.events(&claude, "started")[0]["argv"].clone()).unwrap();
    let state = world.plugin.state().display().to_string();
    for word in [
        "bypassPermissions".to_string(),
        "Bash(sudo *)".into(),
        format!("Edit(/{state}/chats/**)"),
        "mcp__golem".into(),
    ] {
        assert!(argv.contains(&word), "no {word} in {argv:?}");
    }
    let work = format!("Edit(/{state}/chat-work/**)");
    assert!(!argv.contains(&work), "{work} in {argv:?}");
    let env = &world.events(&claude, "started")[0]["env"];
    assert_eq!(env["CLAUDE_CODE_EFFORT_LEVEL"], "high");
    let log = world.agent_log(&codex);
    let start = (log.iter())
        .find(|entry| entry["message"]["method"] == "thread/start")
        .unwrap_or_else(|| panic!("{log:#?}"));
    // At the default chat_level, full, Codex runs at auto: its sandbox, with the network on,
    // and Golem's server approved.
    assert_eq!(start["message"]["params"]["approvalPolicy"], "on-request");
    assert_eq!(start["message"]["params"]["sandbox"], "workspace-write");
    assert_eq!(
        start["message"]["params"]["config"]["mcp_servers.golem"]["default_tools_approval_mode"],
        "approve",
        "{start}"
    );
    let argv = &world.events(&codex, "started")[0]["argv"];
    let network = json!("sandbox_workspace_write.network_access=true");
    assert!(argv.as_array().unwrap().contains(&network), "{argv}");
    let turn = (log.iter())
        .find(|entry| entry["message"]["method"] == "turn/start")
        .unwrap();
    assert_eq!(turn["message"]["params"]["effort"], "high", "{turn}");
    let servers = (log.iter())
        .find(|entry| entry["event"] == "mcp_servers")
        .unwrap();
    assert_eq!(
        servers["servers"]["golem"]["args"],
        json!(["mcp"]),
        "{servers}"
    );
    stop(daemon);
}

#[test]
#[cfg(target_os = "macos")]
fn a_stored_github_token_reaches_the_agent_as_gh_token_and_one_the_keychain_wont_give_fails_the_turn()
 {
    let world = World::new(json!({}));
    let path = world.path();
    let stored = world.plugin.run_input(
        &["set-github-token"],
        &[("PATH", &path)],
        "github_pat_reader123\n",
    );
    assert_eq!(stored.code, 0, "stderr: {}", stored.err);
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello");
    world.ended(&id, 1);
    assert_eq!(
        world.events(&id, "started")[0]["env"]["GH_TOKEN"],
        "github_pat_reader123"
    );
    let log = world.log_text();
    assert!(!log.contains("GitHub"), "{log}");
    assert!(!log.contains("github_pat_reader123"), "{log}");

    // A Keychain that won't give the token fails the next session's turn, which starts no agent.
    let keychain = world.plugin.folder.path().join("keychain");
    std::fs::create_dir_all(&keychain).unwrap();
    std::fs::write(keychain.join("locked"), "").unwrap();
    stop(daemon);
    let daemon = world.daemon();
    let other = world.new_chat();
    world.send(&other, "Hello");
    let failed = world.ended(&other, 1);
    let ended = &kinds(&failed, "ended")[0];
    assert_eq!(ended["reason"], "failed");
    assert!(
        ended["error"]
            .as_str()
            .unwrap()
            .contains("Couldn't read the chat's GitHub token"),
        "{failed:#}"
    );
    assert!(world.events(&other, "started").is_empty());
    stop(daemon);
}

/// How many rows of chat `id` each chat table holds.
fn chat_rows(world: &World, id: &str) -> Vec<(&'static str, i64)> {
    let connection = rusqlite::Connection::open(world.plugin.db()).unwrap();
    TABLES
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

const TABLES: [&str; 5] = [
    "chats",
    "chat_items",
    "chat_queue",
    "chat_queue_held",
    "chat_experiments",
];

fn no_rows() -> Vec<(&'static str, i64)> {
    TABLES.into_iter().map(|table| (table, 0)).collect()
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
    let world = World::new(json!({}));
    let id = world.new_chat();
    let folder = world.folder(&id);
    assert!(folder.is_dir());
    // No daemon runs, so the message waits unclaimed, and a second one queues behind it.
    world.send(
        &id,
        "Does more thinking help the judge agree with me on hard cases?",
    );
    world.send(&id, "And on easy ones?");

    // Without --print or --expect, nothing runs.
    assert_eq!(world.plugin.run(&["chat-delete", "--item", &id]).code, 1);
    let (request, fingerprint) = print_delete(&world, &id);
    assert_eq!(
        request["summary"],
        "Delete chat 'Does more thinking help the judge agree with me on hard case…'? \
         Its 2 messages are deleted."
    );
    assert_eq!(request["folder"], folder.display().to_string());

    // A message sent after the preview changes the request: exit 13, and Prompting Time asks again.
    world.send(&id, "One more");
    let stale = world
        .plugin
        .run(&["chat-delete", "--item", &id, "--expect", &fingerprint]);
    assert_eq!(stale.code, 13, "{}", stale.err);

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
    assert_eq!(world.act(&["chats"])["chats"], json!([]));
    let gone = world.plugin.run(&["chat-read", "--item", &id]);
    assert!(
        gone.err.contains(&format!("There is no chat {id}.")),
        "{}",
        gone.err
    );
    assert_eq!(
        world
            .plugin
            .run(&["chat-delete", "--item", &id, "--print"])
            .code,
        1
    );
}

#[test]
fn a_confirmed_action_run_from_a_shell_rather_than_prompting_time_is_refused() {
    let world = World::new(json!({}));
    let id = world.new_chat();
    world.send(&id, "Hello");
    let rows = chat_rows(&world, &id);
    let (_, fingerprint) = print_delete(&world, &id);

    // The harness stands in for Prompting Time with the test variable; an agent's shell, which
    // isn't Prompting Time and carries no EEVEE_CHAT_AGENT, has neither.
    let mut shell = world.plugin.command(
        &["chat-delete", "--item", &id, "--expect", &fingerprint],
        &[],
    );
    shell.env_remove(TEST_CONFIRM_VAR);
    let refused = common::ran(shell.output_locked().unwrap());
    assert_eq!(refused.code, 1, "{}", refused.err);
    assert!(
        refused
            .err
            .contains("only Prompting Time's confirmation runs this; nothing ran"),
        "{}",
        refused.err
    );
    assert_eq!(chat_rows(&world, &id), rows);
    assert!(world.folder(&id).is_dir());
    assert!(
        world
            .plugin
            .state()
            .join("chat-delete-request.json")
            .exists()
    );
}

#[test]
fn deleting_a_chat_during_a_turn_has_the_daemon_stop_the_turn_and_the_agent_and_delete_it() {
    let world = World::new(json!({}));
    let daemon = world.daemon();
    let id = world.new_chat();
    let folder = world.folder(&id);
    let transcripts = world
        .plugin
        .state()
        .join("chats")
        .join(".transcripts")
        .join(&id);
    // An experiment its agent made stays.
    world.send(&id, r#"mcp golem experiment_new {"question": "q"}"#);
    let experiment = world.ended(&id, 1)["experiments"][0].clone();
    world.send(&id, "Take it slow");
    world.wait_until(&id, "the slow turn", |chat| {
        chat["chat"]["status"] == "running" && kinds(chat, "user").len() == 2
    });
    world.send(&id, "Queued behind it");
    assert!(transcripts.is_dir(), "the session keeps its transcript");

    let (request, fingerprint) = print_delete(&world, &id);
    assert_eq!(
        request["summary"],
        "Delete chat 'mcp golem experiment_new {\"question\": \"q\"}'? Its 4 messages are \
         deleted. Its 1 experiment is kept. Golem stops its agent's turn first."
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
    assert_eq!(world.act(&["chats"])["chats"], json!([]));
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
            world.log_text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // The stand-in holds a slow turn until session/cancel, and eevee waits for an agent that
    // ignores it, so a quick delete shows the turn was stopped.
    assert!(
        asked.elapsed() < Duration::from_secs(20),
        "{:?}",
        asked.elapsed()
    );
    let listed = world.act(&["experiments"]);
    assert_eq!(listed["experiments"][0]["experiment_id"], experiment);
    stop(daemon);
}

/// How many times the daemon's log says it started serving.
fn servings(world: &World) -> usize {
    world.log_text().matches("golem daemon: serving ").count()
}

fn wait_for_servings(world: &World, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while servings(world) < count {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for serving #{count}: {}",
            world.log_text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn sigusr1_restarts_the_daemon_in_place_once_no_chat_turn_runs() {
    let world = World::asking();
    let mut daemon = world.daemon();
    wait_for_servings(&world, 1);
    let id = world.new_chat();
    world.send(&id, "approve it");
    let request = waiting(&world.wait_for(&id, "needs_you"));

    // A turn waits on the user, so the restart waits too.
    // SAFETY: signals the daemon this test started.
    unsafe { libc::kill(daemon.id() as i32, libc::SIGUSR1) };
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(servings(&world), 1);
    assert_eq!(world.read(&id)["chat"]["status"], "needs_you");

    // Once the turn ends, the daemon re-executes under the same process ID and serves again.
    world.answer(&id, &request, &["--option", "allow"]);
    world.ended(&id, 1);
    wait_for_servings(&world, 2);
    assert!(
        daemon.try_wait().unwrap().is_none(),
        "the daemon kept its process"
    );
    assert!(world.log_text().contains("golem daemon: restarting"));

    // The restarted daemon hosts the chat's next turn.
    world.send(&id, "Hello again");
    world.ended(&id, 2);
    stop(daemon);
}

#[test]
fn the_chat_history_lists_chats_newest_activity_first_with_golems_ids() {
    let world = World::new(json!({}));
    let first = world.new_chat();
    let second = world.new_chat();
    std::thread::sleep(Duration::from_millis(5));
    world.send(&first, "  \nMake my reviews shorter\nand kinder");
    let page = world.act(&["chat-list"]);
    let ids: Vec<&str> = (page["chats"].as_array().unwrap().iter())
        .map(|chat| chat["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [first.as_str(), second.as_str()], "{page:#}");
    let listed = &page["chats"][0];
    assert_eq!(listed["title"], "Make my reviews shorter");
    assert_eq!(
        (&listed["ai"], &listed["messages"]),
        (&json!("devin"), &json!(1))
    );
    assert_eq!(listed["status"], "waiting");
    // An untitled chat shows what it is for.
    assert_eq!(page["chats"][1]["title"], "Golem's Hill climbs chat");
    assert_eq!(page["next"], Value::Null);
    let found = world.act(&["chat-list", "--query", "REVIEWS"]);
    assert_eq!(found["chats"].as_array().unwrap().len(), 1, "{found:#}");
    let one = world.act(&["chat-list", "--limit", "1"]);
    let cursor = one["next"].as_str().unwrap();
    let rest = world.act(&["chat-list", "--limit", "1", "--before", cursor]);
    assert_eq!(rest["chats"][0]["id"], second.as_str());
    assert_eq!(rest["next"], Value::Null);
    // Claude Code's models are eevee's own list, which no CLI is asked for.
    let models = world.act(&["chat-choices", "claude"]);
    assert_eq!(models["ai"], "claude", "{models:#}");
    assert!(
        !models["families"].as_array().unwrap().is_empty(),
        "{models:#}"
    );
    assert_eq!(world.plugin.run(&["chat-choices", "gpt"]).code, 1);
    // Codex's list is read from its stand-in and kept in the cache folder, outside the state
    // folder.
    let path = world.path();
    let models = world
        .plugin
        .run_with(&["chat-choices", "codex"], &[("PATH", &path)])
        .json();
    assert_eq!(models["ai"], "codex", "{models:#}");
    let folder = world.plugin.folder.path();
    assert!(folder.join("cache/golem/chat-choices/codex.json").is_file());
    assert!(!folder.join("state/golem/chat-choices").exists());
    // chat-read takes --chat as another name for --item.
    let read = world.act(&["chat-read", "--chat", &first]);
    assert_eq!(read["chat_id"], first.as_str());
    assert_eq!(read["choice"], json!({"ai": "devin"}));
    assert_eq!(read["level"], "full");
}

#[test]
fn a_chosen_model_and_context_budget_run_from_the_chats_next_message() {
    let world = World::new(json!({}));
    let daemon = world.daemon();
    let id = world.new_chat();
    world.send(&id, "Hello");
    world.ended(&id, 1);
    let choice = json!({"ai": "devin", "model": "swe-2-high", "context_budget": 300_000});
    let chosen = world.act(&["chat-choose", "--item", &id, &choice.to_string()]);
    assert_eq!(chosen["choice"], choice);
    for (refused, why) in [
        (json!({"ai": "claude"}), "new chat"),
        (
            json!({"ai": "devin", "context_budget": 1_000}),
            "context_budget",
        ),
        (json!({"ai": "devin", "effort": "high"}), "effort"),
    ] {
        let ran = world
            .plugin
            .run(&["chat-choose", "--item", &id, &refused.to_string()]);
        assert_eq!(ran.code, 1, "{refused}: {}", ran.err);
        assert!(ran.err.contains(why), "{refused}: {}", ran.err);
    }
    world.send(&id, "Again");
    world.ended(&id, 2);
    let started = world.events(&id, "started");
    assert_eq!(started.len(), 2, "{started:#?}");
    let argv: Vec<String> = serde_json::from_value(started[1]["argv"].clone()).unwrap();
    assert!(argv.contains(&"--model=swe-2-high".to_string()), "{argv:?}");
    let config = devin_config(&started[1]);
    assert_eq!(
        config["agent"]["compaction_threshold_tokens"], 300_000,
        "{config:#}"
    );
    // The resumed session keeps its deny list.
    let deny = config["permissions"]["deny"].as_array().unwrap();
    assert!(deny.contains(&json!("Exec(sudo)")), "{config:#}");
    stop(daemon);
}

#[test]
fn a_new_chat_starts_on_the_chat_model_and_a_chat_on_default_runs_it() {
    let world = World::new(json!({}));
    let daemon = world.daemon();
    // A chat from before the setting named a model keeps no model: its choice is Devin's
    // Default, which the picker shows, and chat-choose works on it.
    let older = world.new_chat();
    assert_eq!(world.read(&older)["choice"], json!({"ai": "devin"}));
    assert_eq!(world.read(&older)["default_model"], Value::Null);
    world.act(&["save-settings", r#"{"chat_harness_model": "swe-2-high"}"#]);
    // New chats, from New chat or the picker's Devin, start on the setting's model.
    for args in [&["chat-new"][..], &["chat-new", "--ai", "devin"]] {
        let made = world.act(args);
        assert_eq!(
            (&made["choice"], &made["default_model"]),
            (
                &json!({"ai": "devin", "model": "swe-2-high"}),
                &json!("swe-2-high")
            ),
            "{args:?}: {made:#}"
        );
    }
    // The setting is Devin's: a Claude chat runs Claude Code's own default.
    let claude = world.act(&["chat-new", "--ai", "claude"]);
    assert_eq!(
        (&claude["choice"], &claude["default_model"]),
        (&json!({"ai": "claude"}), &Value::Null)
    );
    // The older chat's Default is now the setting's model, which its next session runs.
    assert_eq!(world.read(&older)["default_model"], "swe-2-high");
    world.send(&older, "Hello");
    world.ended(&older, 1);
    let started = world.events(&older, "started");
    let argv: Vec<String> = serde_json::from_value(started[0]["argv"].clone()).unwrap();
    assert!(argv.contains(&"--model=swe-2-high".to_string()), "{argv:?}");
    let choice = json!({"ai": "devin", "model": "swe-2"});
    let chosen = world.act(&["chat-choose", "--item", &older, &choice.to_string()]);
    assert_eq!(chosen["choice"], choice);
    stop(daemon);
}

#[test]
fn chat_level_confirms_going_to_full_and_the_chip_goes_to_ask_from_the_chats_next_message() {
    let world = World::asking();
    let daemon = world.daemon();
    let id = world.new_chat();
    assert_eq!(world.read(&id)["level"], "ask");
    world.send(&id, "Hello");
    world.ended(&id, 1);

    let print = world
        .plugin
        .run(&["chat-level", "--item", &id, "full", "--print"]);
    let fingerprint = print.fingerprint();
    let shown =
        std::fs::read_to_string(world.plugin.state().join("chat-level-request.json")).unwrap();
    assert!(
        shown.contains("applies from the chat's next message"),
        "{shown}"
    );
    let expect = [
        "chat-level",
        "--item",
        &id,
        "full",
        "--expect",
        &fingerprint,
    ];
    let by_agent = world.plugin.run_with(
        &expect,
        &[("EEVEE_CHAT_AGENT", "0123456789abcdef0123456789abcdef")],
    );
    assert_eq!(by_agent.code, 1, "{}", by_agent.err);
    assert!(
        by_agent.err.contains("an agent started this"),
        "{}",
        by_agent.err
    );
    assert_eq!(world.read(&id)["level"], "ask");
    let full = world.act(&expect);
    assert_eq!(full["level"], "full");
    assert_eq!(world.act(&["get-settings"])["chat_level"], "full");
    world.send(&id, "Again");
    world.ended(&id, 2);

    // Saving full in Settings changes new chats only; saving ask, as the chip does without a
    // confirmation, makes every chat at full ask. chat_level from a process a chat's agent
    // started is refused.
    let other = world.new_chat();
    assert_eq!(world.read(&other)["level"], "full");
    world.act(&["save-settings", r#"{"chat_level": "ask"}"#]);
    world.act(&["save-settings", r#"{"chat_level": "full"}"#]);
    assert_eq!(world.read(&other)["level"], "ask");
    assert_eq!(world.read(&id)["level"], "ask");
    world.act(&[
        "chat-level",
        "--item",
        &id,
        "full",
        "--expect",
        &world
            .plugin
            .run(&["chat-level", "--item", &id, "full", "--print"])
            .fingerprint(),
    ]);
    let agent = world.plugin.run_with(
        &["save-settings", r#"{"chat_level": "ask"}"#],
        &[("EEVEE_CHAT_AGENT", "0123456789abcdef0123456789abcdef")],
    );
    assert_eq!(agent.code, 1, "{}", agent.err);
    assert_eq!(world.act(&["get-settings"])["chat_level"], "full");
    world.act(&["save-settings", r#"{"chat_level": "ask"}"#]);
    assert_eq!(world.read(&id)["level"], "ask");
    assert_eq!(world.act(&["get-settings"])["chat_level"], "ask");
    world.send(&id, "Once more");
    world.ended(&id, 3);

    // Each change opened the session again, resuming it, at the chat's new level: bypass only
    // for the second message.
    let started = world.events(&id, "started");
    assert_eq!(started.len(), 3, "{started:#?}");
    let modes: Vec<Value> = (world.events(&id, "mode").iter())
        .map(|entry| entry["params"]["modeId"].clone())
        .collect();
    assert_eq!(modes, [json!("bypass")], "{modes:?}");
    assert_eq!(
        world.events(&id, "load").len(),
        2,
        "{:#?}",
        world.agent_log(&id)
    );
    // A codex chat's level isn't Golem's to change.
    world.act(&["save-settings", r#"{"chat_harness": "codex"}"#]);
    let codex = world.new_chat();
    assert_eq!(world.read(&codex)["level"], Value::Null);
    let refused = world
        .plugin
        .run(&["chat-level", "--item", &codex, "full", "--print"]);
    assert_eq!(refused.code, 1, "{}", refused.err);
    stop(daemon);
}

#[test]
fn a_new_chat_starts_on_every_harness_and_devin_and_claude_keep_chat_level() {
    // The picker's AI, at chat_level's level on devin and claude.
    let world = World::asking();
    for (ai, level) in [
        ("devin", json!("ask")),
        ("claude", json!("ask")),
        ("codex", Value::Null),
    ] {
        let made = world.act(&["chat-new", "--ai", ai]);
        let read = world.read(made["chat_id"].as_str().unwrap());
        assert_eq!(
            (&read["harness"], &read["choice"], &read["level"]),
            (&json!(ai), &json!({"ai": ai}), &level),
            "{read:#}"
        );
    }
    // The harness the settings choose: cursor and a custom command keep no choice or level.
    for (settings, harness) in [
        (json!({"chat_harness": "claude"}), "claude"),
        (json!({"chat_harness": "cursor"}), "cursor"),
        (
            json!({"chat_harness": "custom", "chat_harness_command": ["my-agent", "--acp"]}),
            "custom",
        ),
    ] {
        world.act(&["save-settings", &settings.to_string()]);
        let read = world.read(&world.new_chat());
        let (level, choice) = if harness == "claude" {
            (json!("ask"), json!({"ai": "claude"}))
        } else {
            (Value::Null, Value::Null)
        };
        assert_eq!(
            (
                &read["harness"],
                &read["level"],
                &read["choice"],
                &read["default_model"]
            ),
            (&json!(harness), &level, &choice, &Value::Null),
            "{read:#}"
        );
    }
}
