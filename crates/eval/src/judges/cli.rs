//! The confined local-CLI judge (`judges/process.py`, `judges/cli_backend.py`): one enum of
//! providers (claude, codex, devin, cursor), each call's retries, and how the CLI's output
//! carries the answer.
//!
//! Each attempt runs the CLI once through eevee (`eevee::once::run_once`) at level `none` with
//! `settings: none`, which owns how each CLI runs without tools: its command line, its isolated
//! home linking only its stored login, the minimal environment (platform essentials and the
//! login's location, never parent secrets or token/proxy variables), Devin's and Cursor's deny-all
//! settings and no-tools first line, and Devin's session deleted when the run ends (AGENTS.md
//! says why each CLI is confined as it is). Claude and Codex think at high effort; Devin's and
//! Cursor's model names carry theirs ([`Provider::effort`]). Golem adds `WANDB_MODE=disabled` and
//! `WEAVE_AGENT_ADAPTER_DISABLE=1` to the CLI's environment, and gives each attempt an empty
//! workdir and transcript folder of its own, `golem-call-<random>` in the parent environment's
//! temporary folder, removed when the attempt ends.
//!
//! Every run streams (Claude's and Cursor's `--output-format stream-json`, Codex's `--json`);
//! Golem reads the CLI's output as it printed it from the run's transcript and takes the answer
//! from the stream as [`streamed_output`] says, so answers, usage, digests, and failures read as
//! they did. A judge placed on an execution provider ([`OnProvider`]) runs each attempt in an
//! environment there instead, signed in from the provider's secret, as eevee runs it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::canonical_json::{Style, dumps};
use eevee::error::{Kind, Stage};
use eevee::events::Event;
use eevee::once::{NO_TOOLS, Transcript, run_once};
use eevee::spec::{
    Additions, Agent, ClaudeOptions, CodexOptions, CursorOptions, DevinOptions, Effort, Level,
    Login, Placement, Profile, ProviderPlacement, RunSpec, Settings,
};
use eevee_sandbox::error::ErrorKind;
use serde_json::{Map, Value, json};

use super::atif;
use super::inference::{
    JsonSchemaSpec, JudgeResponse, Message, explicit_schema_rejection_reason,
    json_output_contract_messages, parse_exact_json_object, raw_output_digest, safe_provider_text,
};
use crate::py;

pub type Activity<'a> = &'a (dyn Fn(Value) + Sync);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
    Devin,
    Cursor,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Provider> {
        Some(match name {
            "claude" => Provider::Claude,
            "codex" => Provider::Codex,
            "devin" => Provider::Devin,
            "cursor" => Provider::Cursor,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Devin => "devin",
            Provider::Cursor => "cursor",
        }
    }

    /// The CLI as eevee names it.
    pub fn cli(self) -> eevee::registry::Cli {
        match self {
            Provider::Claude => eevee::registry::Cli::Claude,
            Provider::Codex => eevee::registry::Cli::Codex,
            Provider::Devin => eevee::registry::Cli::Devin,
            Provider::Cursor => eevee::registry::Cli::Cursor,
        }
    }

    /// The CLI's binary, which a failed call's error names.
    pub fn binary(self) -> &'static str {
        match self {
            Provider::Cursor => "agent",
            other => other.name(),
        }
    }

    /// How hard the model thinks: high on Claude and Codex, which take it as `--effort` and
    /// `model_reasoning_effort`; Devin's and Cursor's model names carry their own level, such as
    /// `claude-opus-5-5-high`, so they take none.
    fn effort(self) -> Option<Effort> {
        match self {
            Provider::Claude | Provider::Codex => Some(Effort::High),
            Provider::Devin | Provider::Cursor => None,
        }
    }

    /// The level [`Provider::effort`] passes, as the CLIs spell it, such as `high`, which Golem
    /// records with each call; none when the CLI gets no effort setting.
    pub fn effort_name(self) -> Option<&'static str> {
        Some(match self.effort()? {
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
            Effort::Ultra => "ultra",
        })
    }

    /// Claude and Cursor answer inside a JSON envelope whose `result` is the reply's text.
    fn envelope(self) -> bool {
        matches!(self, Provider::Claude | Provider::Cursor)
    }

    /// Only Claude checks a schema itself, answering in the envelope's `structured_output`.
    fn structured(self) -> bool {
        self == Provider::Claude
    }

    /// Devin and Cursor can't enforce a schema and often fence the whole JSON reply.
    fn fenced(self) -> bool {
        matches!(self, Provider::Devin | Provider::Cursor)
    }

    /// Codex answers with a strict schema, giving nulls for the fields the schema left optional.
    fn strict_schema(self) -> bool {
        self == Provider::Codex
    }
}

/// The variables Golem adds to every CLI's environment.
pub const ADDED_ENV: [(&str, &str); 2] = [
    ("WANDB_MODE", "disabled"),
    ("WEAVE_AGENT_ADAPTER_DISABLE", "1"),
];

/// How much of a provider's error message a call's error keeps.
const MESSAGE_LIMIT: usize = 300;

/// Where a judge's calls run when the eevee config places them on an execution provider: the
/// provider's name in the config, for errors, and the placement each call's environment is made
/// from.
pub struct OnProvider {
    pub name: String,
    pub placement: ProviderPlacement,
}

/// One call's inputs, which every attempt reuses.
struct Call {
    model: String,
    system: String,
    user: String,
    schema: Option<JsonSchemaSpec>,
}

impl Call {
    fn prompt(&self) -> String {
        if self.system.is_empty() {
            self.user.clone()
        } else {
            format!("{}\n\n{}", self.system, self.user)
        }
    }

    /// The prompt as `provider` receives it.
    fn sent(&self, provider: Provider) -> String {
        match provider {
            Provider::Claude => self.user.clone(),
            Provider::Codex => self.prompt(),
            Provider::Devin | Provider::Cursor => format!("{NO_TOOLS}\n\n{}", self.prompt()),
        }
    }
}

/// How one attempt's run ended.
enum Ended {
    /// The CLI ran: its output as it printed it, its stderr, and its exit code (-9 when it
    /// timed out, with [`timed_out_stderr`]).
    Exited {
        stdout: String,
        stderr: String,
        code: i32,
    },
    /// Where it runs failed, such as a provider, before the CLI gave anything to read: the
    /// call's message, holding its `error_category`, and whether that is
    /// `retryable_process_error`, so an experiment's resume runs it again.
    Failed { message: String, retryable: bool },
    /// The provider didn't finish setting up the run's environment within its setup timeout, so
    /// the CLI never started: the call's message, which another attempt may get past.
    SetupTimedOut { message: String },
}

/// Why a call on a provider failed when the provider didn't finish setting up its environment
/// within `setup_timeout`, before `cli` started: never the CLI's own timeout. eevee's `reason`
/// follows, since it says what used the time up, such as a provider that kept refusing for quota.
pub fn setup_timed_out(cli: &str, setup_timeout: Duration, reason: &str) -> String {
    let seconds = setup_timeout.as_secs();
    let (count, unit) = match seconds {
        0 => (0, "second"),
        _ if seconds.is_multiple_of(60) => (seconds / 60, "minute"),
        _ => (seconds, "second"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!(
        "the provider didn't finish setting up the environment within {count} {unit}{plural}, \
         so {cli} never started: {reason}"
    )
}

/// A draft or judge call's message when its `cli` never started because provider `on` didn't
/// finish setting up within `setup_timeout`, keeping the first line of eevee's `reason`.
fn provider_setup_timed_out(
    cli: Provider,
    on: &str,
    setup_timeout: Duration,
    reason: &str,
) -> String {
    let reason: String = reason
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(MESSAGE_LIMIT)
        .collect();
    format!(
        "{} judge couldn't run on provider {on}: \
         error_category=retryable_process_error error=setup_timeout: {}",
        cli.name(),
        setup_timed_out(cli.binary(), setup_timeout, &reason)
    )
}

/// The run's transcript files as text: the CLI's output as it printed it, and its stderr.
fn read_transcript(transcript: Option<&Transcript>) -> (String, String) {
    let read = |path: &Path| {
        std::fs::read(path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    };
    match transcript {
        Some(transcript) => (read(&transcript.raw), read(&transcript.stderr)),
        None => (String::new(), String::new()),
    }
}

const MAX_CLI_RETRIES: u32 = 2;
/// How many times a call tries again after a provider's setup timeout. eevee's setup timeout
/// already spans its own retries, so one more environment is enough for a cold image pull, and
/// a stuck provider holds the call for two setup timeouts at most.
const SETUP_TIMEOUT_RETRIES: u32 = 1;
const DIAGNOSTIC_TAIL: usize = 16_000;
const RETRYABLE_PATTERNS: [&str; 17] = [
    "error_max_structured_output_retries",
    "at capacity",
    "rate limit",
    "too many requests",
    "overloaded",
    "timed out",
    "timeout",
    "connection error",
    "connection reset",
    "network error",
    "econnreset",
    "internal server error",
    " 500",
    " 502",
    " 503",
    " 504",
    " 429",
];

fn tail(output: &str) -> String {
    let count = output.chars().count();
    output
        .chars()
        .skip(count.saturating_sub(DIAGNOSTIC_TAIL))
        .collect()
}

/// Codex echoes the prompt; a diagnostic drops it.
fn failure_diagnostic(stdout: &str, stderr: &str, prompt: &str) -> String {
    let combined = format!("{stderr}{stdout}");
    if prompt.is_empty() {
        combined
    } else {
        combined.replace(prompt, "")
    }
}

fn is_retryable(output: &str) -> bool {
    let lower = tail(output).to_lowercase();
    if lower.contains("process timed out after") {
        return false;
    }
    RETRYABLE_PATTERNS.iter().any(|p| lower.contains(p))
}

/// Why a failed attempt is worth retrying, for its transport event (`_retry_reason`).
fn retry_reason(output: &str) -> Option<&'static str> {
    let lower = tail(output).to_lowercase();
    const REASONS: [(&str, &[&str]); 7] = [
        (
            "structured_output",
            &["error_max_structured_output_retries"],
        ),
        ("rate_limit", &["rate limit", "too many requests", "429"]),
        ("capacity", &["at capacity"]),
        ("overloaded", &["overloaded"]),
        ("timeout", &["timed out", "timeout"]),
        (
            "connection",
            &[
                "connection error",
                "connection reset",
                "network error",
                "econnreset",
            ],
        ),
        (
            "server_error",
            &["internal server error", " 500", " 502", "503", " 504"],
        ),
    ];
    REASONS
        .iter()
        .find(|(_, patterns)| patterns.iter().any(|p| lower.contains(p)))
        .map(|(reason, _)| *reason)
}

fn process_error_category(output: &str, schema: bool) -> &'static str {
    let diagnostic = tail(output);
    let lower = diagnostic.to_lowercase();
    if lower.contains("error_max_structured_output_retries") {
        return "structured_output_retry_exhausted";
    }
    if schema && explicit_schema_rejection_reason(&diagnostic).is_some() {
        return "schema_output_unsupported";
    }
    if schema
        && [
            "validation failed",
            "validation error",
            "unsupported property",
            "property type is not supported",
        ]
        .iter()
        .any(|m| lower.contains(m))
    {
        return "schema_validation_error";
    }
    if is_retryable(output) {
        return "retryable_process_error";
    }
    "process_error"
}

static PROVIDER_CODE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9_.-]{1,100}$").unwrap());

fn canonical_provider_message(value: &Value) -> Option<&'static str> {
    let lower = value.as_str()?.to_lowercase();
    let table: [(&str, &[&str]); 5] = [
        ("Provider request timed out.", &["timed out", "timeout"]),
        (
            "Provider connection failed.",
            &[
                "connection error",
                "connection reset",
                "network error",
                "econnreset",
            ],
        ),
        (
            "Provider rate limit was reached.",
            &["rate limit", "too many requests", "429"],
        ),
        (
            "Provider service was unavailable.",
            &[
                "at capacity",
                "overloaded",
                "internal server error",
                " 500",
                " 502",
                "503",
                " 504",
            ],
        ),
        (
            "Provider authentication failed.",
            &[
                "authentication",
                "authenticate",
                "unauthorized",
                "invalid api key",
            ],
        ),
    ];
    table
        .iter()
        .find(|(_, patterns)| patterns.iter().any(|p| lower.contains(p)))
        .map(|(message, _)| *message)
}

/// Only allowlisted fields of the last CLI provider error envelope in the output.
pub fn provider_issue(output: &str) -> Map<String, Value> {
    let mut issue = Map::new();
    let mut index = output.find('{');
    while let Some(at) = index {
        let payload = serde_json::Deserializer::from_str(&output[at..])
            .into_iter::<Value>()
            .next()
            .and_then(Result::ok);
        if let Some(Value::Object(payload)) = &payload {
            let mut candidate = Map::new();
            if let Some(Value::Object(error)) = payload.get("error") {
                if let Some(status) = payload.get("status").and_then(Value::as_i64)
                    && payload["status"].is_i64()
                    && (100..=599).contains(&status)
                {
                    candidate.insert("provider_status".into(), json!(status));
                }
                if let Some(code) = safe_provider_text(error.get("code").unwrap_or(&Value::Null)) {
                    candidate.insert("provider_error_code".into(), json!(code));
                }
                if let Some(message) =
                    safe_provider_text(error.get("message").unwrap_or(&Value::Null))
                {
                    candidate.insert("provider_error_message".into(), json!(message));
                }
            } else if payload.get("is_error") == Some(&json!(true)) {
                let code = payload
                    .get("subtype")
                    .and_then(Value::as_str)
                    .filter(|c| PROVIDER_CODE.is_match(c));
                if let Some(code) = code {
                    candidate.insert("provider_error_code".into(), json!(code));
                }
                let message = if code == Some("error_max_structured_output_retries") {
                    Some("Provider could not produce schema-valid output.")
                } else {
                    canonical_provider_message(payload.get("result").unwrap_or(&Value::Null))
                };
                if let Some(message) = message {
                    candidate.insert("provider_error_message".into(), json!(message));
                }
            }
            if !candidate.is_empty() {
                issue = candidate;
            }
        }
        index = output[at + 1..].find('{').map(|i| at + 1 + i);
    }
    issue
}

static FENCED_OBJECT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(&format!(
        "(?s){}",
        py::pattern(r"```(?:json)?\s*(\{.*?\})\s*```")
    ))
    .unwrap()
});
static WHOLE_FENCE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(&format!(
        r"(?s)\A(?:{})\z",
        py::pattern(r"\s*```(?:json)?\s*(\{.*\})\s*```\s*")
    ))
    .unwrap()
});

/// A judge JSON object pulled out of CLI text: a fenced object first, else the first valid
/// object at any `{`, preferring one with a `score` (`_extract_json`).
fn extract_json(text: &str) -> Map<String, Value> {
    for found in FENCED_OBJECT.captures_iter(text) {
        if let Ok(Value::Object(map)) = serde_json::from_str(&found[1]) {
            return map;
        }
    }
    let mut best: Option<Map<String, Value>> = None;
    let mut index = text.find('{');
    while let Some(at) = index {
        if let Some(Ok(Value::Object(map))) = serde_json::Deserializer::from_str(&text[at..])
            .into_iter::<Value>()
            .next()
        {
            if map.contains_key("score") {
                return map;
            }
            best.get_or_insert(map);
        }
        index = text[at + 1..].find('{').map(|i| at + 1 + i);
    }
    best.unwrap_or_default()
}

fn unwrap_whole_json_fence(text: &str) -> String {
    match WHOLE_FENCE.captures(text) {
        Some(found) => found[1].to_string(),
        None => text.to_string(),
    }
}

/// Python's `f"{seconds:g}"` for the timeouts used here.
fn g(seconds: f64) -> String {
    if seconds.fract() == 0.0 && seconds.abs() < 1e16 {
        format!("{}", seconds as i64)
    } else {
        format!("{seconds}")
    }
}

#[derive(Debug)]
pub enum CliError {
    Cancelled,
    /// The CLI rejected schema output; the call falls back to plain JSON.
    SchemaUnsupported {
        request_count: u32,
    },
    Process {
        message: String,
        provider_issue: Map<String, Value>,
        request_count: u32,
    },
    /// The CLI couldn't run: the Python exception's name and the error's text.
    Io(&'static str, String),
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CliError::Cancelled => f.write_str("cancelled"),
            CliError::SchemaUnsupported { .. } => f.write_str("schema_output_unsupported"),
            CliError::Process { message, .. } => f.write_str(message),
            CliError::Io(_, text) => f.write_str(text),
        }
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        let name = match error.kind() {
            std::io::ErrorKind::NotFound => "FileNotFoundError",
            std::io::ErrorKind::PermissionDenied => "PermissionError",
            _ => "OSError",
        };
        CliError::Io(name, error.to_string())
    }
}

/// A timed-out run's stderr: what it wrote, then that it timed out after `timeout` seconds, which
/// the judge never retries.
fn timed_out_stderr(stderr: &str, timeout: f64) -> String {
    py::strip(&format!(
        "{stderr}\nprocess timed out after {}s",
        g(timeout)
    ))
    .to_string()
}

/// What a CLI prints without its event stream, taken from the stream, so answers, usage, and
/// failures read as they do without one: Claude's and Cursor's last line is the `result`
/// envelope `--output-format json` prints; Codex's answer is its last agent message once its
/// turn completed. A stream
/// without that keeps, for the failure diagnostic, its lines that are no event, such as the CLI's
/// own error, and its `error` and `turn.failed` events: the rest, the prompt Cursor echoes as a
/// `user` event and the model's thinking and messages, can say "rate limit" or "timeout" and
/// make a failure look worth retrying.
fn streamed_output(provider: Provider, stdout: &str) -> String {
    let events = stdout
        .lines()
        .rev()
        .filter_map(|line| Some((line, serde_json::from_str::<Value>(line).ok()?)));
    let found = match provider {
        Provider::Claude | Provider::Cursor => events
            .into_iter()
            .find(|(_, event)| event["type"] == "result")
            .map(|(line, _)| line.to_string()),
        // Only a turn that completed answers: one that failed after a status message, as on a
        // rate limit, keeps its stream, so the diagnostic holds the error.
        Provider::Codex => {
            let events: Vec<(&str, Value)> = events.collect();
            let completed = events
                .iter()
                .any(|(_, event)| event["type"] == "turn.completed");
            events
                .into_iter()
                .filter(|_| completed)
                .find_map(|(_, event)| {
                    let item = &event["item"];
                    (event["type"] == "item.completed" && item["type"] == "agent_message")
                        .then(|| item["text"].as_str().map(str::to_string))
                        .flatten()
                })
        }
        Provider::Devin => None,
    };
    found.unwrap_or_else(|| {
        stdout
            .lines()
            .filter(|line| {
                serde_json::from_str::<Value>(line).map_or(true, |event| {
                    event["type"] == "error" || event["type"] == "turn.failed"
                })
            })
            .map(|line| format!("{line}\n"))
            .collect()
    })
}

/// The usage Claude's JSON envelope reports for the answered request: its integer token counts
/// (`input_tokens`, `output_tokens`, and the cache counts) and its `total_cost_usd` as
/// `cost_usd`, which Claude Code computes at API prices even under a subscription. Codex, Devin,
/// and Cursor print no usage Golem reads, so theirs is empty.
fn reported_usage(provider: Provider, stdout: &str) -> Map<String, Value> {
    if provider != Provider::Claude {
        return Map::new();
    }
    let Ok(Value::Object(envelope)) = serde_json::from_str::<Value>(stdout) else {
        return Map::new();
    };
    let mut usage: Map<String, Value> = envelope
        .get("usage")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, count)| key.ends_with("_tokens") && count.is_u64())
        .map(|(key, count)| (key.clone(), count.clone()))
        .collect();
    if let Some(cost) = envelope
        .get("total_cost_usd")
        .filter(|cost| cost.as_f64().is_some_and(|usd| usd >= 0.0))
    {
        usage.insert("cost_usd".into(), cost.clone());
    }
    usage
}

/// A judge client over one confined local CLI (`CliJudgeClient`).
pub struct CliJudge {
    pub provider: Provider,
    pub timeout: f64,
    /// The parent environment the CLI's essentials come from; its `HOME` is the user's home,
    /// whose stored logins the CLI's isolated home links.
    pub source_env: BTreeMap<String, String>,
    pub cancel: AtomicBool,
    /// The first retry waits this long, doubling after.
    pub retry_base_delay: Duration,
    /// Where the CLI runs when not on this machine.
    pub on_provider: Option<OnProvider>,
}

impl CliJudge {
    pub fn new(provider: Provider) -> CliJudge {
        CliJudge {
            provider,
            timeout: 360.0,
            source_env: std::env::vars().collect(),
            cancel: AtomicBool::new(false),
            retry_base_delay: Duration::from_secs(5),
            on_provider: None,
        }
    }

    /// A judge whose CLI runs in an execution provider's environments, as `on` places them.
    pub fn on(provider: Provider, on: OnProvider) -> CliJudge {
        CliJudge {
            on_provider: Some(on),
            ..CliJudge::new(provider)
        }
    }

    pub fn chat_json(
        &self,
        model: &str,
        messages: &[Message],
        schema: Option<&JsonSchemaSpec>,
        activity: Activity,
        transcript: Option<Activity>,
    ) -> Result<(Map<String, Value>, JudgeResponse), CliError> {
        let messages = match schema {
            Some(spec) => json_output_contract_messages(messages, spec),
            None => messages.to_vec(),
        };
        let join = |role: &str| {
            messages
                .iter()
                .filter(|m| m.role == role)
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        let call = Call {
            model: model.into(),
            system: join("system"),
            user: join("user"),
            schema: schema.cloned(),
        };
        let found = match self.attempts(&call, activity, transcript) {
            Ok((mut parsed, content, raw, count)) => {
                // The nulls Codex gave for fields the schema left optional.
                if self.provider.strict_schema()
                    && let Some(spec) = schema
                {
                    super::inference::drop_optional_nulls(&mut parsed, &spec.schema);
                }
                Ok((
                    parsed,
                    content,
                    raw,
                    count,
                    if schema.is_some() {
                        "json_schema"
                    } else {
                        "json_object"
                    },
                    None,
                ))
            }
            Err(CliError::SchemaUnsupported { request_count }) if schema.is_some() => {
                let plain = Call {
                    schema: None,
                    ..call
                };
                match self.attempts(&plain, activity, transcript) {
                    Ok((parsed, content, raw, count)) => Ok((
                        parsed,
                        content,
                        raw,
                        request_count + count,
                        "json_object_fallback",
                        Some("schema_output_unsupported"),
                    )),
                    Err(CliError::Process {
                        message,
                        provider_issue,
                        request_count: more,
                    }) => Err(CliError::Process {
                        message,
                        provider_issue,
                        request_count: request_count + more,
                    }),
                    Err(other) => Err(other),
                }
            }
            Err(other) => Err(other),
        };
        let (parsed, content, raw, count, mode, reason) = found?;
        Ok((
            parsed,
            JudgeResponse {
                content,
                model: model.into(),
                output_mode: mode,
                schema_name: schema.map(|s| s.name.clone()),
                schema_fallback_reason: reason,
                transport_request_count: count,
                raw_output_digest: raw_output_digest(&raw),
                usage: reported_usage(self.provider, &raw),
                response_diagnostics: Vec::new(),
            },
        ))
    }

    /// The spec of one attempt at `call`, in the attempt's own `folder`.
    fn spec(&self, call: &Call, folder: &Path) -> RunSpec {
        let model = Some(call.model.clone());
        let agent = match self.provider {
            Provider::Claude => Agent::Claude {
                model,
                options: ClaudeOptions::default(),
            },
            Provider::Codex => Agent::Codex {
                model,
                options: CodexOptions {
                    skip_git_repo_check: true,
                    ..CodexOptions::default()
                },
            },
            Provider::Devin => Agent::Devin {
                model,
                options: DevinOptions::default(),
            },
            Provider::Cursor => Agent::Cursor {
                model,
                options: CursorOptions::default(),
            },
        };
        let (placement, login) = match &self.on_provider {
            Some(on) => (Placement::Provider(on.placement.clone()), Login::Secret),
            None => (Placement::Local, Login::Stored),
        };
        RunSpec {
            agent,
            profile: Profile {
                level: Level::None,
                settings: Settings::None,
                folders: Vec::new(),
                network: false,
                web: false,
                effort: self.provider.effort(),
                keep_session: false,
            },
            workdir: folder.join("work"),
            placement,
            login,
            additions: Additions {
                env: ADDED_ENV
                    .iter()
                    .map(|(key, value)| (key.to_string(), value.to_string()))
                    .collect(),
                ..Additions::default()
            },
            system_prompt: (!call.system.is_empty()).then(|| call.system.clone()),
            answer_schema: call.schema.as_ref().map(|spec| spec.schema.clone()),
            resume: None,
            timeout: Duration::try_from_secs_f64(self.timeout).unwrap_or_default(),
            transcript_dir: folder.to_path_buf(),
            allow_full_locally: false,
            parent_env: Some(self.source_env.clone()),
            before: Vec::new(),
            services: Vec::new(),
            after: Vec::new(),
        }
    }

    /// The parent environment's temporary folder, where each attempt's folder goes.
    fn temporary_folder(&self) -> PathBuf {
        self.source_env
            .get("TMPDIR")
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    }

    /// Runs `call`'s CLI once, and with `atif`, its ATIF transcript: Devin's export, or the
    /// run's events as a trajectory once the CLI ran.
    fn run(&self, call: &Call, atif: bool) -> Result<(Ended, Option<Value>), CliError> {
        let folder = tempfile::Builder::new()
            .prefix("golem-call-")
            .tempdir_in(self.temporary_folder())?;
        let spec = self.spec(call, folder.path());
        std::fs::create_dir(&spec.workdir)?;
        let (sender, receiver) = mpsc::channel();
        let result = run_once(&spec, &call.user, &self.cancel, Some(&sender));
        drop(sender);
        let events: Vec<Event> = receiver.try_iter().collect();
        // An environment the provider didn't delete lives to its lifetime; the daemon's log
        // keeps it, as Golem's own runner did.
        for event in &events {
            if let Event::Status { text } = event
                && text.starts_with("couldn't delete environment")
            {
                eprintln!("golem: {text}");
            }
        }
        let transcript = match &result {
            Ok(outcome) => Some(&outcome.transcript),
            Err(error) => error.transcript.as_deref(),
        };
        // Devin's export, read before its folder goes.
        let export = transcript
            .and_then(|t| t.export.as_ref())
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let (stdout, stderr) = read_transcript(transcript);
        let exited = |code: i32| Ended::Exited {
            stdout: stdout.clone(),
            stderr: stderr.clone(),
            code,
        };
        let ended = match result {
            Ok(outcome) => exited(self.exit_code(outcome.exit_code, outcome.signal)),
            Err(error) => match error.kind {
                Kind::Cancelled => return Err(CliError::Cancelled),
                Kind::Timeout
                    if error.stage == Some(Stage::Setup)
                        && let Some(on) = &self.on_provider =>
                {
                    Ended::SetupTimedOut {
                        message: provider_setup_timed_out(
                            self.provider,
                            &on.name,
                            on.placement.setup_timeout,
                            &error.message,
                        ),
                    }
                }
                Kind::Timeout => Ended::Exited {
                    stdout: stdout.clone(),
                    stderr: timed_out_stderr(&stderr, self.timeout),
                    code: -9,
                },
                // eevee found the answer doesn't fit the schema; Golem reads it as it always has,
                // and its callers check it.
                Kind::AnswerInvalid => exited(match (error.exit_code, error.signal) {
                    (None, None) => 0,
                    (code, signal) => self.exit_code(code, signal),
                }),
                // The CLI ran, exiting or ended by a signal, and gave no answer eevee could read.
                Kind::Failed if error.exit_code.is_some() || error.signal.is_some() => {
                    exited(self.exit_code(error.exit_code, error.signal))
                }
                // On a provider the CLI exited, but eevee couldn't read its output back through the
                // redaction: a process error, as Golem's own runner failed it, never a CLI that
                // exited without a result.
                Kind::Unreadable => self.failed(error.kind, &error.message),
                Kind::CliMissing => {
                    return Err(CliError::Io("FileNotFoundError", error.message));
                }
                // The CLI never ran here: it couldn't start, or eevee couldn't wait for it.
                Kind::Failed if self.on_provider.is_none() => {
                    return Err(CliError::Io("OSError", error.message));
                }
                kind => self.failed(kind, &error.message),
            },
        };
        let atif = match (atif, &ended) {
            (false, _) => None,
            (true, _) if self.provider == Provider::Devin => export,
            (true, Ended::Exited { .. }) => {
                let sent = call.sent(self.provider);
                let prompt = atif::Prompt {
                    system: (self.provider == Provider::Claude).then_some(call.system.as_str()),
                    user: &sent,
                };
                serde_json::to_value(atif::from_events(&prompt, &call.model, &events)).ok()
            }
            (true, Ended::Failed { .. } | Ended::SetupTimedOut { .. }) => None,
        };
        Ok((ended, atif))
    }

    /// The exit code a call reports for a CLI that ran ([`reported_exit_code`]).
    fn exit_code(&self, exit_code: Option<i32>, signal: Option<i32>) -> i32 {
        reported_exit_code(self.on_provider.is_some(), exit_code, signal)
    }

    /// A failure of where the CLI runs, as the call's error: a provider's `no_response` or
    /// `quota`, which eevee already retried, is `retryable_process_error`; any other is
    /// `process_error`.
    fn failed(&self, kind: Kind, message: &str) -> Ended {
        let retryable = matches!(
            kind,
            Kind::Sandbox(ErrorKind::NoResponse | ErrorKind::Quota)
        );
        let category = match retryable {
            true => "retryable_process_error",
            false => "process_error",
        };
        let first_line = message.lines().next().unwrap_or_default();
        let message: String = first_line.chars().take(MESSAGE_LIMIT).collect();
        let place = match &self.on_provider {
            Some(on) => format!("run on provider {}", on.name),
            None => "run".to_string(),
        };
        let kind = match kind {
            Kind::Sandbox(kind) => format!("provider_error={}", kind.as_str()),
            other => format!("error={other}"),
        };
        Ended::Failed {
            message: format!(
                "{} judge couldn't {place}: error_category={category} {kind}: {message}",
                self.provider.name(),
            ),
            retryable,
        }
    }

    /// Runs the call's CLI, retrying transport failures. With `transcript`, each run's ATIF
    /// transcript goes to it as soon as the run ends, whatever its outcome.
    fn attempts(
        &self,
        call: &Call,
        activity: Activity,
        transcript: Option<Activity>,
    ) -> Result<(Map<String, Value>, String, String, u32), CliError> {
        let sent = call.sent(self.provider);
        let schema = call.schema.is_some();
        let output_mode = if schema { "json_schema" } else { "json_object" };
        // One transport event (`_emit_transport`); `details` follow the common fields.
        let emit = |phase: &str,
                    message: String,
                    request_attempt: u32,
                    elapsed: Duration,
                    stdout: &str,
                    stderr: &str,
                    output_sha256: String,
                    details: Map<String, Value>| {
            let mut event = Map::new();
            event.insert("phase".into(), json!(phase));
            event.insert("message".into(), json!(message));
            event.insert("model".into(), json!(call.model));
            event.insert("request_attempt".into(), json!(request_attempt));
            event.insert("max_attempts".into(), json!(MAX_CLI_RETRIES + 1));
            event.insert(
                "elapsed_seconds".into(),
                json!((elapsed.as_secs_f64() * 1000.0).round() / 1000.0),
            );
            event.insert("stdout_chars".into(), json!(stdout.chars().count()));
            event.insert("stderr_chars".into(), json!(stderr.chars().count()));
            event.insert("prompt_characters".into(), json!(sent.chars().count()));
            event.insert("output_mode".into(), json!(output_mode));
            event.insert("output_sha256".into(), json!(output_sha256));
            event.extend(details);
            activity(Value::Object(event));
        };
        let invocation_started = Instant::now();
        let mut last: Option<CliError> = None;
        let mut setup_retries = 0;
        for index in 0..=MAX_CLI_RETRIES {
            let started = Instant::now();
            let (ended, atif) = self.run(call, transcript.is_some())?;
            if let (Some(send), Some(atif)) = (transcript, atif) {
                send(atif);
            }
            let (stdout, stderr, code) = match ended {
                Ended::Exited {
                    stdout,
                    stderr,
                    code,
                } => (stdout, stderr, code),
                // eevee retried a provider's passing errors already, so the call fails; an
                // experiment's resume runs it again when it is retryable.
                Ended::Failed { message, retryable } => {
                    if retryable {
                        let mut issue = Map::new();
                        issue.insert("error_category".into(), json!("retryable_process_error"));
                        issue.insert("retry_reason".into(), json!("runner_unavailable"));
                        emit(
                            "transport_failed",
                            format!(
                                "{} failed after {} request attempt{}",
                                call.model,
                                index + 1,
                                if index > 0 { "s" } else { "" }
                            ),
                            index + 1,
                            invocation_started.elapsed(),
                            "",
                            "",
                            raw_output_digest(&message),
                            issue,
                        );
                    }
                    return Err(CliError::Process {
                        message,
                        provider_issue: Map::new(),
                        request_count: index + 1,
                    });
                }
                // The CLI never started, so another attempt in a new environment is safe.
                Ended::SetupTimedOut { message } => {
                    let mut issue = Map::new();
                    issue.insert("error_category".into(), json!("retryable_process_error"));
                    issue.insert("retry_reason".into(), json!("setup_timeout"));
                    let elapsed = started.elapsed();
                    let digest = raw_output_digest(&message);
                    if index < MAX_CLI_RETRIES && setup_retries < SETUP_TIMEOUT_RETRIES {
                        // The last attempt another setup timeout would leave.
                        let attempts =
                            MAX_CLI_RETRIES.min(index + SETUP_TIMEOUT_RETRIES - setup_retries) + 1;
                        setup_retries += 1;
                        emit(
                            "transport_retry",
                            format!(
                                "{} request failed after {:.1}s; retrying attempt {} of {}",
                                call.model,
                                elapsed.as_secs_f64(),
                                index + 2,
                                attempts
                            ),
                            index + 2,
                            elapsed,
                            "",
                            "",
                            digest,
                            issue,
                        );
                        self.wait_before_retry(self.retry_base_delay * 2u32.pow(index))?;
                        continue;
                    }
                    emit(
                        "transport_failed",
                        format!(
                            "{} failed after {} request attempt{}",
                            call.model,
                            index + 1,
                            if index > 0 { "s" } else { "" }
                        ),
                        index + 1,
                        invocation_started.elapsed(),
                        "",
                        "",
                        digest,
                        issue,
                    );
                    return Err(CliError::Process {
                        message,
                        provider_issue: Map::new(),
                        request_count: index + 1,
                    });
                }
            };
            // Devin prints only its answer; the others print their event stream.
            let stdout = match self.provider {
                Provider::Devin => stdout,
                _ => streamed_output(self.provider, &stdout),
            };
            let elapsed = started.elapsed();
            if code == 0 {
                let (parsed, content) = self.decode_output(&stdout, schema);
                if index > 0 {
                    emit(
                        "transport_recovered",
                        format!(
                            "{} recovered on request attempt {} of {}",
                            call.model,
                            index + 1,
                            MAX_CLI_RETRIES + 1
                        ),
                        index + 1,
                        invocation_started.elapsed(),
                        &stdout,
                        &stderr,
                        raw_output_digest(&stdout),
                        Map::new(),
                    );
                }
                return Ok((parsed, content, stdout, index + 1));
            }
            let diagnostic = failure_diagnostic(&stdout, &stderr, &sent);
            if schema && explicit_schema_rejection_reason(&tail(&diagnostic)).is_some() {
                return Err(CliError::SchemaUnsupported {
                    request_count: index + 1,
                });
            }
            last = Some(CliError::Process {
                message: format!(
                    "{} judge exited {code}: error_category={} process_output_sha256={}",
                    self.provider.binary(),
                    process_error_category(&diagnostic, schema),
                    raw_output_digest(&diagnostic)
                ),
                provider_issue: provider_issue(&tail(&diagnostic)),
                request_count: index + 1,
            });
            let mut issue = Map::new();
            issue.insert(
                "error_category".into(),
                json!(process_error_category(&diagnostic, schema)),
            );
            issue.insert("retry_reason".into(), json!(retry_reason(&diagnostic)));
            issue.insert("exit_code".into(), json!(code));
            issue.extend(provider_issue(&tail(&diagnostic)));
            let digest = raw_output_digest(&diagnostic);
            if index < MAX_CLI_RETRIES && is_retryable(&diagnostic) {
                emit(
                    "transport_retry",
                    format!(
                        "{} request failed after {:.1}s; retrying attempt {} of {}",
                        call.model,
                        elapsed.as_secs_f64(),
                        index + 2,
                        MAX_CLI_RETRIES + 1
                    ),
                    index + 2,
                    elapsed,
                    &stdout,
                    &stderr,
                    digest,
                    issue,
                );
                self.wait_before_retry(self.retry_base_delay * 2u32.pow(index))?;
                continue;
            }
            emit(
                "transport_failed",
                format!(
                    "{} failed after {} request attempt{}",
                    call.model,
                    index + 1,
                    if index > 0 { "s" } else { "" }
                ),
                index + 1,
                invocation_started.elapsed(),
                &stdout,
                &stderr,
                digest,
                issue,
            );
            break;
        }
        Err(last.expect("an attempt ran"))
    }

    fn wait_before_retry(&self, delay: Duration) -> Result<(), CliError> {
        let deadline = Instant::now() + delay;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                return Err(CliError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            std::thread::sleep((deadline - now).min(Duration::from_millis(250)));
        }
    }

    fn decode_output(&self, stdout: &str, strict: bool) -> (Map<String, Value>, String) {
        let mut content = stdout.to_string();
        if self.provider.envelope() {
            let envelope: Option<Value> = serde_json::from_str(stdout).ok();
            if strict && self.provider.structured() {
                let Some(structured) = envelope
                    .as_ref()
                    .and_then(|e| e.as_object())
                    .and_then(|e| e.get("structured_output"))
                else {
                    return (Map::new(), stdout.to_string());
                };
                let content = match structured {
                    Value::String(text) => text.clone(),
                    other => dumps(
                        other,
                        &Style {
                            sort_keys: false,
                            ensure_ascii: false,
                            indent: None,
                            compact: false,
                        },
                    ),
                };
                return (parse_exact_json_object(&content), content);
            }
            if let Some(result) = envelope
                .as_ref()
                .and_then(|e| e.as_object())
                .and_then(|e| e.get("result"))
            {
                content = py::str_of(result);
            }
        }
        if strict {
            if self.provider.fenced() {
                content = unwrap_whole_json_fence(&content);
            }
            return (parse_exact_json_object(&content), content);
        }
        (extract_json(&content), content)
    }
}

/// The exit code a call reports for a CLI that ran: its exit status, or for one a signal ended,
/// minus the signal on this machine, as Golem always reported it, and `128 +` the signal on a
/// provider (`on_provider`), the status the provider reported for its command. -1 when eevee
/// gave neither.
fn reported_exit_code(on_provider: bool, exit_code: Option<i32>, signal: Option<i32>) -> i32 {
    match (exit_code, signal) {
        (Some(code), _) => code,
        (None, Some(signal)) if on_provider => 128 + signal,
        (None, Some(signal)) => -signal,
        (None, None) => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorded_effort_is_the_one_each_call_passes() {
        for provider in [
            Provider::Claude,
            Provider::Codex,
            Provider::Devin,
            Provider::Cursor,
        ] {
            let call = Call {
                model: "m".into(),
                system: String::new(),
                user: "hi".into(),
                schema: None,
            };
            let spec = CliJudge::new(provider).spec(&call, Path::new("/tmp/attempt"));
            assert_eq!(
                spec.profile.effort.is_some(),
                provider.effort_name().is_some()
            );
        }
        assert_eq!(Provider::Claude.effort_name(), Some("high"));
        assert_eq!(Provider::Codex.effort_name(), Some("high"));
        assert_eq!(Provider::Devin.effort_name(), None);
    }

    #[test]
    fn a_cli_a_signal_ended_reports_minus_it_here_and_128_plus_it_on_a_provider() {
        assert_eq!(reported_exit_code(false, Some(3), None), 3);
        assert_eq!(reported_exit_code(true, Some(3), None), 3);
        assert_eq!(reported_exit_code(false, None, Some(9)), -9);
        assert_eq!(reported_exit_code(true, None, Some(9)), 137);
        assert_eq!(reported_exit_code(false, None, None), -1);
    }

    #[test]
    fn a_codex_turn_that_failed_after_a_message_keeps_its_error() {
        let stdout = [
            serde_json::json!({"type": "item.completed",
                               "item": {"type": "agent_message", "text": "I'll read the note first."}}),
            serde_json::json!({"type": "error", "message": "stream error: rate limit reached"}),
            serde_json::json!({"type": "turn.failed", "error": {"message": "rate limit reached"}}),
        ]
        .map(|event| event.to_string())
        .join("\n");
        let output = streamed_output(Provider::Codex, &stdout);
        assert!(
            is_retryable(&failure_diagnostic(&output, "", "")),
            "{output}"
        );
        // A turn that completed answers with its last message.
        let done = format!(
            "{}\n{}",
            serde_json::json!({"type": "item.completed",
                               "item": {"type": "agent_message", "text": "{\"score\": 1}"}}),
            serde_json::json!({"type": "turn.completed"})
        );
        assert_eq!(streamed_output(Provider::Codex, &done), "{\"score\": 1}");
    }

    #[test]
    fn a_setup_timeout_names_the_setup_budget_in_minutes_or_seconds() {
        let words = |seconds| setup_timed_out("devin", Duration::from_secs(seconds), "why");
        assert_eq!(
            words(600),
            "the provider didn't finish setting up the environment within 10 minutes, so devin \
             never started: why"
        );
        assert!(words(60).contains("within 1 minute,"), "{}", words(60));
        assert!(words(90).contains("within 90 seconds,"), "{}", words(90));
    }

    #[test]
    fn a_setup_timeout_keeps_eevees_reason_so_a_quota_refusal_reads_as_one() {
        // eevee times a setup out when the provider kept refusing until the setup's time ran out.
        let reason = "devin setup timed out after 600s (its setup_timeout), with no time left \
                      to retry: devin couldn't create its environment on the provider: quota: \
                      the team's occupancy quota is exhausted (transcript in /tmp/run)";
        let message = provider_setup_timed_out(
            Provider::Devin,
            "coreweave",
            Duration::from_secs(600),
            &format!("{reason}\nsecond line"),
        );
        assert_eq!(
            message,
            format!(
                "devin judge couldn't run on provider coreweave: \
                 error_category=retryable_process_error error=setup_timeout: the provider didn't \
                 finish setting up the environment within 10 minutes, so devin never started: \
                 {reason}"
            )
        );
    }

    #[test]
    fn a_failed_stream_leaves_the_echoed_prompt_out_of_its_diagnostic() {
        // Cursor echoes the prompt as a user event; a failure with no result line keeps the stream.
        let echo = serde_json::json!({"type": "user", "message": {"content": [
            {"type": "text", "text": "Retry on a rate limit or a timeout."}]}});
        let stdout = format!("{{\"type\":\"system\",\"subtype\":\"init\"}}\n{echo}\n");
        let output = streamed_output(Provider::Cursor, &stdout);
        assert!(
            !is_retryable(&failure_diagnostic(&output, "", "")),
            "{output}"
        );
        // Nor does the model's own thinking, which can paraphrase the prompt; a line that isn't
        // an event, such as the CLI's own error, stays.
        let thinking =
            serde_json::json!({"type": "thinking", "text": "about 500 lines of timeout handling"});
        let stdout = format!("{thinking}\nError: usage limit reached\n");
        assert_eq!(
            streamed_output(Provider::Cursor, &stdout),
            "Error: usage limit reached\n"
        );
    }

    #[test]
    fn claudes_envelope_reports_its_token_counts_and_cost_and_the_other_clis_none() {
        let envelope = r#"{"type": "result", "structured_output": {"score": 1},
            "total_cost_usd": 0.0123,
            "usage": {"input_tokens": 12, "cache_creation_input_tokens": 300,
                      "cache_read_input_tokens": 40, "output_tokens": 56,
                      "server_tool_use": {"web_search_requests": 0}, "service_tier": "standard"}}"#;
        assert_eq!(
            Value::Object(reported_usage(Provider::Claude, envelope)),
            json!({"input_tokens": 12, "cache_creation_input_tokens": 300,
                   "cache_read_input_tokens": 40, "output_tokens": 56, "cost_usd": 0.0123})
        );
        assert!(reported_usage(Provider::Claude, r#"{"structured_output": {}}"#).is_empty());
        assert!(reported_usage(Provider::Claude, "not json").is_empty());
        assert!(reported_usage(Provider::Codex, envelope).is_empty());
        assert!(reported_usage(Provider::Devin, envelope).is_empty());
        assert!(reported_usage(Provider::Cursor, envelope).is_empty());
    }

    #[test]
    fn cursors_answer_is_its_envelopes_result_text_with_any_fence_around_it_dropped() {
        let judge = CliJudge::new(Provider::Cursor);
        let stdout = json!({
            "type": "result", "subtype": "success", "is_error": false, "session_id": "s-1",
            "result": "```json\n{\"score\": 1, \"reason\": \"ok\"}\n```",
        })
        .to_string();
        let (strict, content) = judge.decode_output(&stdout, true);
        assert_eq!(Value::Object(strict), json!({"score": 1, "reason": "ok"}));
        assert_eq!(content, "{\"score\": 1, \"reason\": \"ok\"}");
        let (loose, _) = judge.decode_output(&stdout, false);
        assert_eq!(loose["score"], 1);
        // Without an envelope, the whole output is the answer.
        let (bare, _) = judge.decode_output("{\"score\": 0}", true);
        assert_eq!(bare["score"], 0);
    }
}
