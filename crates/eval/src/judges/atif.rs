//! Agent transcripts in ATIF v1.7 (Harbor's Agent Trajectory Interchange Format), the format
//! Devin's `--export` writes and trajectory viewers show as a chat: Claude's and Cursor's
//! `stream-json` output and Codex's `--json` events, converted. A subagent's steps are embedded
//! in its parent (`subagent_trajectories`), linked from the tool result that launched it.

use serde::Serialize;
use serde_json::{Map, Value};

const SCHEMA_VERSION: &str = "ATIF-v1.7";

/// What Golem sent: the system prompt when the CLI takes it apart (Claude), and the user prompt
/// as the CLI received it. The streams don't repeat either, so they open the trajectory.
pub struct Prompt<'a> {
    pub system: Option<&'a str>,
    pub user: &'a str,
}

#[derive(Debug, Serialize)]
pub struct Trajectory {
    pub schema_version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Set on an embedded subagent, which a `SubagentRef` names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trajectory_id: Option<String>,
    pub agent: Agent,
    pub steps: Vec<Step>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_metrics: Option<FinalMetrics>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subagent_trajectories: Vec<Trajectory>,
}

#[derive(Debug, Serialize)]
pub struct Agent {
    pub name: &'static str,
    /// The CLI's version when its stream reports one, else "unknown".
    pub version: String,
    pub model_name: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Step {
    pub step_id: usize,
    pub source: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation: Option<Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
}

#[derive(Debug, Serialize)]
pub struct ToolCall {
    pub tool_call_id: String,
    pub function_name: String,
    pub arguments: Value,
}

#[derive(Debug, Default, Serialize)]
pub struct Observation {
    pub results: Vec<ObservationResult>,
}

#[derive(Debug, Default, Serialize)]
pub struct ObservationResult {
    pub source_call_id: String,
    pub content: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subagent_trajectory_ref: Vec<SubagentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct SubagentRef {
    pub trajectory_id: String,
}

/// `prompt_tokens` counts every input token, cached ones included, as ATIF defines it.
#[derive(Debug, Serialize)]
pub struct Metrics {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
}

#[derive(Debug, Serialize)]
pub struct FinalMetrics {
    pub total_prompt_tokens: i64,
    pub total_completion_tokens: i64,
    pub total_cached_tokens: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_cost_usd: Option<f64>,
    pub total_steps: usize,
}

impl Trajectory {
    fn new(name: &'static str, model: &str) -> Trajectory {
        Trajectory {
            schema_version: SCHEMA_VERSION,
            session_id: None,
            trajectory_id: None,
            agent: Agent {
                name,
                version: "unknown".into(),
                model_name: model.into(),
            },
            steps: Vec::new(),
            final_metrics: None,
            subagent_trajectories: Vec::new(),
        }
    }

    /// A trajectory opening with what Golem sent.
    fn opened(name: &'static str, model: &str, prompt: &Prompt) -> Trajectory {
        let mut trajectory = Trajectory::new(name, model);
        if let Some(system) = prompt.system.filter(|s| !s.is_empty()) {
            trajectory.push(Step::said("system", system));
        }
        trajectory.push(Step::said("user", prompt.user));
        trajectory
    }

    fn push(&mut self, mut step: Step) {
        step.step_id = self.steps.len() + 1;
        self.steps.push(step);
    }

    /// The agent step that made tool call `id`.
    fn caller(&mut self, id: &str) -> Option<&mut Step> {
        self.steps
            .iter_mut()
            .rev()
            .find(|step| step.tool_calls.iter().any(|call| call.tool_call_id == id))
    }

    /// Reasoning no step after it took, as when a timeout killed the run mid-thought, as a last
    /// agent step of its own, so the transcript shows where the run got to.
    fn left_over(&mut self, reasoning: Option<String>) {
        if let Some(thought) = reasoning {
            self.push(Step {
                source: "agent",
                reasoning_content: Some(thought),
                ..Step::default()
            });
        }
    }

    fn finish(&mut self, usage: Option<Metrics>, cost: Option<f64>) {
        if let Some(usage) = usage {
            self.final_metrics = Some(FinalMetrics {
                total_prompt_tokens: usage.prompt_tokens,
                total_completion_tokens: usage.completion_tokens,
                total_cached_tokens: usage.cached_tokens,
                total_cost_usd: cost,
                total_steps: self.steps.len(),
            });
        }
    }
}

impl Step {
    fn said(source: &'static str, message: &str) -> Step {
        Step {
            source,
            message: message.into(),
            ..Step::default()
        }
    }

    /// An agent step that called one tool and got `content` back.
    fn tool(id: &str, name: &str, arguments: Value, content: String) -> Step {
        Step {
            source: "agent",
            tool_calls: vec![ToolCall {
                tool_call_id: id.into(),
                function_name: name.into(),
                arguments,
            }],
            observation: Some(Observation {
                results: vec![ObservationResult {
                    source_call_id: id.into(),
                    content,
                    ..ObservationResult::default()
                }],
            }),
            ..Step::default()
        }
    }
}

/// Each line of `stdout` that is a JSON object.
fn events(stdout: &str) -> impl Iterator<Item = Value> + '_ {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(Value::is_object)
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

fn int(value: &Value) -> i64 {
    value.as_i64().unwrap_or(0)
}

/// A tool result's content: its text, the text parts of a content list joined, or else its JSON.
fn content(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Text accumulated for the next agent step.
fn append(pending: &mut Option<String>, text: &str) {
    match pending {
        Some(held) => held.push_str(text),
        None => *pending = Some(text.into()),
    }
}

/// Anthropic's usage: `input_tokens` leaves out cache reads and writes, which ATIF's
/// `prompt_tokens` counts.
fn anthropic_usage(usage: &Value) -> Option<Metrics> {
    usage.as_object()?;
    let cached = int(&usage["cache_read_input_tokens"]);
    Some(Metrics {
        prompt_tokens: int(&usage["input_tokens"])
            + cached
            + int(&usage["cache_creation_input_tokens"]),
        completion_tokens: int(&usage["output_tokens"]),
        cached_tokens: cached,
    })
}

/// Claude Code's `stream-json` (with `--verbose`): `assistant` events hold content blocks
/// (`thinking`, `text`, `tool_use`) of one message, several events sharing a message ID;
/// `user` events return `tool_result`s; a subagent's events carry the ID of the tool call that
/// launched it as `parent_tool_use_id`; `result` ends the run with its usage.
pub fn from_claude_stream(prompt: &Prompt, model: &str, stdout: &str) -> Trajectory {
    // Every trajectory by the ID of the tool call that launched it, the main one first as "",
    // each with the message ID of its latest agent step.
    let mut groups: Vec<(String, Trajectory, Option<String>)> = vec![(
        String::new(),
        Trajectory::opened("claude-code", model, prompt),
        None,
    )];
    let mut usage = None;
    let mut cost = None;
    for event in events(stdout) {
        match event["type"].as_str() {
            Some("system") if event["subtype"] == "init" => {
                let main = &mut groups[0].1;
                main.session_id = text(&event["session_id"]);
                if let Some(version) = text(&event["claude_code_version"]) {
                    main.agent.version = version;
                }
                continue;
            }
            Some("result") => {
                usage = anthropic_usage(&event["usage"]);
                cost = event["total_cost_usd"].as_f64();
                continue;
            }
            Some("assistant" | "user") => {}
            _ => continue,
        }
        let key = event["parent_tool_use_id"].as_str().unwrap_or_default();
        let index = match groups.iter().position(|(known, ..)| known == key) {
            Some(index) => index,
            None => {
                let main = &groups[0].1;
                let mut subagent = Trajectory::new("claude-code", model);
                subagent.trajectory_id = Some(key.into());
                subagent.session_id = main.session_id.clone();
                subagent.agent.version = main.agent.version.clone();
                groups.push((key.into(), subagent, None));
                groups.len() - 1
            }
        };
        let message = &event["message"];
        let blocks = message["content"].as_array().cloned().unwrap_or_default();
        if event["type"] == "user" {
            groups[index].2 = None;
            for block in &blocks {
                match block["type"].as_str() {
                    Some("tool_result") => {
                        let id = block["tool_use_id"].as_str().unwrap_or_default();
                        let launched = groups.iter().any(|(known, ..)| known == id);
                        if let Some(step) = groups[index].1.caller(id) {
                            let observation =
                                step.observation.get_or_insert_with(Observation::default);
                            observation.results.push(ObservationResult {
                                source_call_id: id.into(),
                                content: content(&block["content"]),
                                subagent_trajectory_ref: launched
                                    .then(|| SubagentRef {
                                        trajectory_id: id.into(),
                                    })
                                    .into_iter()
                                    .collect(),
                                extra: None,
                            });
                        }
                    }
                    // The prompt a subagent was given; the main prompt opens the trajectory.
                    Some("text") if index > 0 => {
                        let said = block["text"].as_str().unwrap_or_default();
                        groups[index].1.push(Step::said("user", said));
                    }
                    _ => {}
                }
            }
            continue;
        }
        let (_, trajectory, open) = &mut groups[index];
        let id = message["id"].as_str().map(str::to_string);
        if *open != id || id.is_none() {
            trajectory.push(Step {
                source: "agent",
                model_name: text(&message["model"]),
                ..Step::default()
            });
            *open = id;
        }
        let step = trajectory.steps.last_mut().unwrap();
        if let Some(metrics) = anthropic_usage(&message["usage"]) {
            step.metrics = Some(metrics);
        }
        for block in &blocks {
            match block["type"].as_str() {
                Some("thinking") => {
                    let thought = block["thinking"].as_str().unwrap_or_default();
                    append(&mut step.reasoning_content, thought);
                }
                Some("text") => {
                    if !step.message.is_empty() {
                        step.message.push_str("\n\n");
                    }
                    step.message
                        .push_str(block["text"].as_str().unwrap_or_default());
                }
                Some("tool_use") => step.tool_calls.push(ToolCall {
                    tool_call_id: block["id"].as_str().unwrap_or_default().into(),
                    function_name: block["name"].as_str().unwrap_or_default().into(),
                    arguments: block["input"].clone(),
                }),
                _ => {}
            }
        }
    }
    let mut groups = groups.into_iter().map(|(_, trajectory, _)| trajectory);
    let mut main = groups.next().unwrap();
    main.subagent_trajectories = groups.collect();
    main.finish(usage, cost);
    main
}

/// Cursor's `agent` `stream-json`: `thinking` deltas, `tool_call` events (the completed one
/// holds `<kind>ToolCall` with its `args` and `result`), `assistant` messages, and `result` with
/// usage. Thinking goes with the step after it.
pub fn from_cursor_stream(prompt: &Prompt, model: &str, stdout: &str) -> Trajectory {
    let mut trajectory = Trajectory::opened("cursor-agent", model, prompt);
    let mut reasoning = None;
    let mut usage = None;
    for event in events(stdout) {
        match (event["type"].as_str(), event["subtype"].as_str()) {
            (Some("system"), Some("init")) => trajectory.session_id = text(&event["session_id"]),
            (Some("thinking"), Some("delta")) => {
                append(&mut reasoning, event["text"].as_str().unwrap_or_default());
            }
            (Some("tool_call"), Some("completed")) => {
                let id = event["call_id"].as_str().unwrap_or_default();
                let Some((kind, call)) = event["tool_call"]
                    .as_object()
                    .and_then(|calls| calls.iter().find(|(key, _)| key.ends_with("ToolCall")))
                else {
                    continue;
                };
                let name = kind.strip_suffix("ToolCall").unwrap_or(kind);
                let result = &call["result"];
                let output = match &result["success"]["content"] {
                    Value::String(text) => text.clone(),
                    _ => content(result),
                };
                let mut step = Step::tool(id, name, call["args"].clone(), output);
                step.reasoning_content = reasoning.take();
                trajectory.push(step);
            }
            (Some("assistant"), _) => {
                let mut step = Step::said("agent", &content(&event["message"]["content"]));
                step.reasoning_content = reasoning.take();
                trajectory.push(step);
            }
            (Some("result"), _) => {
                let counts = &event["usage"];
                usage = counts.as_object().map(|_| {
                    let cached = int(&counts["cacheReadTokens"]);
                    Metrics {
                        prompt_tokens: int(&counts["inputTokens"])
                            + cached
                            + int(&counts["cacheWriteTokens"]),
                        completion_tokens: int(&counts["outputTokens"]),
                        cached_tokens: cached,
                    }
                });
            }
            _ => {}
        }
    }
    trajectory.left_over(reasoning);
    trajectory.finish(usage, None);
    trajectory
}

/// Codex's `exec --json` events: `thread.started` names the session; each `item.completed` is
/// an agent message, reasoning (which goes with the step after it), or an action such as a
/// `command_execution`, whose output and outcome become the call's result; `turn.completed`
/// holds usage, where `input_tokens` already counts the cached ones; `error` and `turn.failed`
/// become system steps, so a failed run's transcript says why.
pub fn from_codex_jsonl(prompt: &Prompt, model: &str, stdout: &str) -> Trajectory {
    const RESULT_FIELDS: [&str; 6] = [
        "aggregated_output",
        "result",
        "error",
        "exit_code",
        "status",
        "id",
    ];
    let mut trajectory = Trajectory::opened("codex", model, prompt);
    let mut reasoning = None;
    let mut usage = None;
    for event in events(stdout) {
        match event["type"].as_str() {
            Some("thread.started") => trajectory.session_id = text(&event["thread_id"]),
            Some("error") => {
                let message = event["message"].as_str().unwrap_or_default();
                trajectory.push(Step::said("system", &format!("Codex error: {message}")));
            }
            Some("turn.failed") => {
                let message = event["error"]["message"].as_str().unwrap_or_default();
                trajectory.push(Step::said(
                    "system",
                    &format!("Codex turn failed: {message}"),
                ));
            }
            Some("turn.completed") => {
                let counts = &event["usage"];
                usage = Some(Metrics {
                    prompt_tokens: int(&counts["input_tokens"]),
                    completion_tokens: int(&counts["output_tokens"]),
                    cached_tokens: int(&counts["cached_input_tokens"]),
                });
            }
            Some("item.completed") => {
                let Some(item) = event["item"].as_object() else {
                    continue;
                };
                let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
                let mut step = match kind {
                    "reasoning" => {
                        append(
                            &mut reasoning,
                            item.get("text").and_then(Value::as_str).unwrap_or_default(),
                        );
                        continue;
                    }
                    "agent_message" => Step::said(
                        "agent",
                        item.get("text").and_then(Value::as_str).unwrap_or_default(),
                    ),
                    _ => {
                        let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
                        let mut arguments = item.clone();
                        arguments.retain(|key, _| {
                            key != "type" && !RESULT_FIELDS.contains(&key.as_str())
                        });
                        let output = ["aggregated_output", "result", "error"]
                            .iter()
                            .find_map(|key| item.get(*key).filter(|v| !v.is_null()))
                            .map(content)
                            .unwrap_or_default();
                        let mut step = Step::tool(id, kind, Value::Object(arguments), output);
                        let outcome: Map<String, Value> = ["exit_code", "status"]
                            .iter()
                            .filter_map(|key| Some((key.to_string(), item.get(*key)?.clone())))
                            .filter(|(_, value)| !value.is_null())
                            .collect();
                        if let (false, Some(observation)) =
                            (outcome.is_empty(), &mut step.observation)
                        {
                            observation.results[0].extra = Some(Value::Object(outcome));
                        }
                        step
                    }
                };
                step.reasoning_content = reasoning.take();
                trajectory.push(step);
            }
            _ => {}
        }
    }
    trajectory.left_over(reasoning);
    trajectory.finish(usage, None);
    trajectory
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLAUDE: &str = include_str!("../../tests/fixtures/streams/claude.jsonl");
    const CURSOR: &str = include_str!("../../tests/fixtures/streams/cursor.jsonl");
    const CODEX: &str = include_str!("../../tests/fixtures/streams/codex.jsonl");

    fn value(trajectory: Trajectory) -> Value {
        serde_json::to_value(trajectory).unwrap()
    }

    /// Each step's source and message, in order.
    fn turns(atif: &Value) -> Vec<(String, String)> {
        atif["steps"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(index, step)| {
                assert_eq!(step["step_id"], json!(index + 1));
                let source = step["source"].as_str().unwrap().to_string();
                (source, step["message"].as_str().unwrap().to_string())
            })
            .collect()
    }

    fn pairs(turns: &[(&str, &str)]) -> Vec<(String, String)> {
        turns
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn a_claude_stream_keeps_reasoning_tool_calls_their_results_and_an_embedded_subagent() {
        let prompt = Prompt {
            system: Some("Answer with one JSON object."),
            user: "Run echo hi.",
        };

        let atif = value(from_claude_stream(&prompt, "sonnet", CLAUDE));

        assert_eq!(atif["schema_version"], "ATIF-v1.7");
        assert_eq!(atif["session_id"], "c1");
        assert_eq!(
            atif["agent"],
            json!({"name": "claude-code", "version": "2.1.314", "model_name": "sonnet"})
        );
        assert_eq!(
            turns(&atif),
            pairs(&[
                ("system", "Answer with one JSON object."),
                ("user", "Run echo hi."),
                ("agent", ""),
                ("agent", ""),
                ("agent", "{\"reply\": \"hi\"}"),
            ])
        );
        let echo = &atif["steps"][2];
        assert_eq!(echo["reasoning_content"], "I should run echo first.");
        assert_eq!(echo["model_name"], "claude-sonnet-5-5");
        assert_eq!(
            echo["tool_calls"],
            json!([{"tool_call_id": "toolu_echo", "function_name": "Bash",
                    "arguments": {"command": "echo hi"}}])
        );
        assert_eq!(
            echo["observation"],
            json!({"results": [{"source_call_id": "toolu_echo", "content": "hi"}]})
        );
        assert_eq!(
            echo["metrics"],
            json!({"prompt_tokens": 200, "completion_tokens": 20, "cached_tokens": 80})
        );
        let task = &atif["steps"][3];
        assert_eq!(
            task["observation"],
            json!({"results": [{"source_call_id": "toolu_task", "content": "Hi",
                                "subagent_trajectory_ref": [{"trajectory_id": "toolu_task"}]}]})
        );
        let subagents = atif["subagent_trajectories"].as_array().unwrap();
        assert_eq!(subagents.len(), 1);
        assert_eq!(subagents[0]["trajectory_id"], "toolu_task");
        assert_eq!(
            turns(&subagents[0]),
            pairs(&[("user", "Say hi in one word."), ("agent", "Hi")])
        );
        assert_eq!(
            atif["final_metrics"],
            json!({"total_prompt_tokens": 550, "total_completion_tokens": 49,
                   "total_cached_tokens": 80, "total_cost_usd": 0.01, "total_steps": 5})
        );
    }

    #[test]
    fn a_run_cut_off_mid_thought_keeps_its_last_thinking() {
        let prompt = Prompt {
            system: None,
            user: "Draft a reply.",
        };
        let cursor = [
            json!({"type": "system", "subtype": "init", "session_id": "s1"}),
            json!({"type": "thinking", "subtype": "delta", "text": "Reading the note"}),
        ]
        .map(|event| event.to_string())
        .join("\n");
        let codex = json!({"type": "item.completed",
                           "item": {"type": "reasoning", "text": "Reading the note"}})
        .to_string();
        for atif in [
            from_cursor_stream(&prompt, "m", &cursor),
            from_codex_jsonl(&prompt, "m", &codex),
        ] {
            let last = atif.steps.last().unwrap();
            assert_eq!(
                (last.source, last.reasoning_content.as_deref()),
                ("agent", Some("Reading the note"))
            );
        }
    }

    #[test]
    fn a_cursor_stream_keeps_its_thinking_and_its_tool_call_with_the_result() {
        let prompt = Prompt {
            system: None,
            user: "Read note.txt.",
        };

        let atif = value(from_cursor_stream(&prompt, "gemini-4-neon", CURSOR));

        assert_eq!(atif["session_id"], "00000000-0000-4000-8000-0000000c0501");
        assert_eq!(atif["agent"]["name"], "cursor-agent");
        assert_eq!(atif["agent"]["model_name"], "gemini-4-neon");
        assert_eq!(
            turns(&atif),
            pairs(&[
                ("user", "Read note.txt."),
                ("agent", ""),
                (
                    "agent",
                    "{\"reply\": \"The note says: pin the toolchain.\"}"
                ),
            ])
        );
        let read = &atif["steps"][1];
        assert!(
            read["reasoning_content"]
                .as_str()
                .unwrap()
                .starts_with("**Processing User's Direct Instruction**"),
            "{read}"
        );
        assert_eq!(read["tool_calls"][0]["function_name"], "read");
        assert_eq!(
            read["tool_calls"][0]["arguments"],
            json!({"path": "/work/note.txt"})
        );
        let result = &read["observation"]["results"][0];
        assert_eq!(
            result["source_call_id"],
            read["tool_calls"][0]["tool_call_id"]
        );
        assert_eq!(result["content"], "The note says: pin the toolchain.\n");
        assert!(
            atif["steps"][2]["reasoning_content"]
                .as_str()
                .unwrap()
                .starts_with("**Clarifying the reply**")
        );
        assert_eq!(
            atif["final_metrics"],
            json!({"total_prompt_tokens": 38181, "total_completion_tokens": 445,
                   "total_cached_tokens": 23816, "total_steps": 3})
        );
    }

    #[test]
    fn a_codex_stream_keeps_its_command_with_the_output() {
        let prompt = Prompt {
            system: None,
            user: "Run echo hi.",
        };

        let atif = value(from_codex_jsonl(&prompt, "gpt-6", CODEX));

        assert_eq!(atif["session_id"], "00000000-0000-4000-8000-00000000c0de");
        assert_eq!(atif["agent"]["name"], "codex");
        assert_eq!(
            turns(&atif),
            pairs(&[
                ("user", "Run echo hi."),
                ("agent", ""),
                ("agent", "{\"reply\":\"hi\"}"),
            ])
        );
        let command = &atif["steps"][1];
        assert_eq!(
            command["tool_calls"],
            json!([{"tool_call_id": "item_0", "function_name": "command_execution",
                    "arguments": {"command": "/bin/zsh -lc 'echo hi'"}}])
        );
        assert_eq!(
            command["observation"],
            json!({"results": [{"source_call_id": "item_0", "content": "hi\n",
                                "extra": {"exit_code": 0, "status": "completed"}}]})
        );
        assert_eq!(
            atif["final_metrics"],
            json!({"total_prompt_tokens": 47891, "total_completion_tokens": 53,
                   "total_cached_tokens": 32000, "total_steps": 3})
        );
    }

    #[test]
    fn a_failed_codex_turn_keeps_its_errors() {
        let prompt = Prompt {
            system: None,
            user: "Hi",
        };
        let stream = concat!(
            "{\"type\":\"thread.started\",\"thread_id\":\"t1\"}\n",
            "{\"type\":\"turn.started\"}\n",
            "{\"type\":\"error\",\"message\":\"stream disconnected\"}\n",
            "{\"type\":\"turn.failed\",\"error\":{\"message\":\"model not found\"}}\n",
        );

        let atif = value(from_codex_jsonl(&prompt, "m", stream));

        assert_eq!(
            turns(&atif),
            pairs(&[
                ("user", "Hi"),
                ("system", "Codex error: stream disconnected"),
                ("system", "Codex turn failed: model not found"),
            ])
        );
    }

    #[test]
    fn output_that_isnt_a_stream_still_gives_the_prompt() {
        let prompt = Prompt {
            system: None,
            user: "Hi",
        };
        for atif in [
            from_claude_stream(&prompt, "m", "not json\n"),
            from_cursor_stream(&prompt, "m", ""),
            from_codex_jsonl(&prompt, "m", "Reading prompt from stdin...\n"),
        ] {
            assert_eq!(turns(&value(atif)), pairs(&[("user", "Hi")]));
        }
    }
}
