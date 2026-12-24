//! Optional export of finished experiments as OpenTelemetry traces over OTLP/HTTP, so a backend
//! such as W&B Weave, traceroot, or Jaeger can read them. Off unless the `otel_export` setting is
//! `on`; the endpoint, headers, and timeout come from the standard variables
//! (`OTEL_EXPORTER_OTLP_ENDPOINT` or `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`,
//! `OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_EXPORTER_OTLP_TIMEOUT`, and `OTEL_SERVICE_NAME`), read from
//! the daemon's environment or the repository's `.env`.
//!
//! When an experiment ends (done, failed, or cancelled; not paused), the daemon turns its stored
//! records into one trace:
//!
//! ```text
//! experiment <id>                 status, primary metric, verdict, each arm's comparison
//!   step <name>                   type, provider, model, tools
//!     <operation> <model>         one per call: gen_ai.* operation, provider, model, and usage;
//!                                 its item, arm or judge, attempts, status, and cost; a judge
//!                                 call has one gen_ai.evaluation.result event per arm and metric
//! ```
//!
//! A call's span runs from its last attempt's start to its finish; a step's and the experiment's
//! cover their calls, the experiment's up to the export. A resumed experiment's calls keep their
//! real times. Prompts and answers are exported only when the `otel_export_content` setting is
//! also `on`: then each call records its prompt, and its span carries the prompt as
//! `gen_ai.input.messages` and a succeeded call's answer as `gen_ai.output.messages`, both JSON in
//! the GenAI semantic conventions' message format.

use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use opentelemetry::trace::{Span as _, SpanKind, Status, TraceContextExt, Tracer, TracerProvider};
use opentelemetry::{Context, KeyValue};
use opentelemetry_otlp::{SpanExporter, WithHttpConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::trace::{SdkTracer, SdkTracerProvider};
use serde_json::{Value, json};

use crate::experiments::plan::{Plan, Problem};
use crate::experiments::store::{Experiment, ExperimentStore, FinishedCall};

/// The setting that turns export on, the one that adds prompts and answers, and their value that
/// does.
const SETTING: &str = "otel_export";
const CONTENT_SETTING: &str = "otel_export_content";
const ON: &str = "on";
/// How long one export request may take; OTLP's default.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);
/// The most bytes of a collector's reply Golem reads.
const MAX_REPLY_BYTES: u64 = 4 * 1024 * 1024;

static PROVIDER: OnceLock<SdkTracerProvider> = OnceLock::new();
/// Whether spans carry prompts and answers; set with `PROVIDER`.
static CONTENT: OnceLock<bool> = OnceLock::new();

/// Starts export when the settings turn it on; the daemon calls it once.
pub fn init(settings: &Value) {
    if settings[SETTING].as_str() != Some(ON) {
        return;
    }
    let exporter = SpanExporter::builder()
        .with_http()
        .with_http_client(UreqClient::new())
        .build();
    match exporter {
        Ok(exporter) => {
            let _ = PROVIDER.set(provider(exporter));
            let _ = CONTENT.set(settings[CONTENT_SETTING].as_str() == Some(ON));
        }
        Err(error) => eprintln!("golem daemon: OpenTelemetry export is off: {error}"),
    }
}

/// The most spans waiting for export: an experiment's spans all end at once when it is exported
/// (emit), and the SDK's default queue of 2,048 drops the rest, the root span among them, without
/// a word. The queue is a channel that allocates every slot when export starts, about 350 bytes a
/// span, so this holds some 32,000 calls in about 12 MB.
const SPAN_QUEUE: usize = 1 << 15;

/// The tracer provider export uses: exporter in batches, with a queue of SPAN_QUEUE spans.
fn provider(exporter: impl opentelemetry_sdk::trace::SpanExporter + 'static) -> SdkTracerProvider {
    let config = opentelemetry_sdk::trace::BatchConfigBuilder::default()
        .with_max_queue_size(SPAN_QUEUE)
        .build();
    let processor = opentelemetry_sdk::trace::BatchSpanProcessor::builder(exporter)
        .with_batch_config(config)
        .build();
    SdkTracerProvider::builder()
        .with_span_processor(processor)
        .with_resource(resource())
        .build()
}

/// Whether export is on and sends prompts and answers, so calls should record their prompts.
pub fn exports_content() -> bool {
    CONTENT.get().copied().unwrap_or(false)
}

/// The service: OTEL_SERVICE_NAME, else `golem`, and Golem's version.
fn resource() -> Resource {
    let mut resource = Resource::builder()
        .with_attribute(KeyValue::new("service.version", env!("CARGO_PKG_VERSION")));
    if std::env::var_os("OTEL_SERVICE_NAME").is_none() {
        resource = resource.with_service_name("golem");
    }
    resource.build()
}

/// Exports the ended experiment `id` and waits for the collector, when export is on.
pub fn export_experiment(store: &ExperimentStore, id: &str) {
    let Some(provider) = PROVIDER.get() else {
        return;
    };
    let read = store
        .get(id)
        .and_then(|found| Ok((found, store.finished_calls(id)?)));
    match read {
        Ok((Some(experiment), calls)) => {
            let emitted = emit(
                &provider.tracer("golem"),
                &experiment,
                &calls,
                exports_content(),
                SystemTime::now(),
            );
            if let Err(problem) = emitted {
                eprintln!(
                    "Experiment {id} could not be exported: its plan doesn't parse: {problem}"
                );
            } else if let Err(error) = provider.force_flush() {
                eprintln!("Experiment {id} could not be exported: {error}");
            }
        }
        Ok((None, _)) => {}
        Err(error) => eprintln!("Experiment {id} could not be read for export: {error}"),
    }
}

/// A call's span times: its last attempt's start and finish.
fn times(call: &FinishedCall) -> Option<(SystemTime, SystemTime)> {
    let finished: jiff::Timestamp = call.finished_at.as_deref()?.parse().ok()?;
    let finished = SystemTime::UNIX_EPOCH
        + Duration::from_nanos(u64::try_from(finished.as_nanosecond()).ok()?);
    let took = Duration::from_millis(u64::try_from(call.duration_ms?).ok()?);
    Some((finished.checked_sub(took)?, finished))
}

/// The earliest start and latest finish of `spans`, else `now` for both.
fn cover(
    spans: impl Iterator<Item = (SystemTime, SystemTime)>,
    now: SystemTime,
) -> (SystemTime, SystemTime) {
    spans
        .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
        .unwrap_or((now, now))
}

/// A JSON value as an attribute value: numbers, booleans, and text as themselves, anything else
/// as its JSON.
fn attribute(key: String, value: &Value) -> KeyValue {
    match value {
        Value::Bool(flag) => KeyValue::new(key, *flag),
        Value::Number(number) => match number.as_i64() {
            Some(whole) => KeyValue::new(key, whole),
            None => KeyValue::new(key, number.as_f64().unwrap_or_default()),
        },
        Value::String(text) => KeyValue::new(key, text.clone()),
        other => KeyValue::new(key, other.to_string()),
    }
}

/// Builds the experiment's trace with `tracer`, with prompts and answers when `content`; `now`
/// ends the experiment's span. A plan that doesn't parse builds nothing.
fn emit(
    tracer: &SdkTracer,
    experiment: &Experiment,
    calls: &[FinishedCall],
    content: bool,
    now: SystemTime,
) -> Result<(), Problem> {
    let source = experiment
        .pinned_plan
        .as_ref()
        .map_or(&experiment.plan, |pinned| &pinned["plan"]);
    let plan = Plan::parse(source)?;
    let timed: Vec<(&FinishedCall, (SystemTime, SystemTime))> = calls
        .iter()
        .filter_map(|call| Some((call, times(call)?)))
        .collect();
    let (start, _) = cover(timed.iter().map(|(_, span)| *span), now);

    let mut attributes = vec![
        KeyValue::new("golem.experiment.id", experiment.experiment_id.clone()),
        KeyValue::new("golem.experiment.status", experiment.status.clone()),
        KeyValue::new("golem.experiment.calls", calls.len() as i64),
    ];
    attributes.push(KeyValue::new(
        "golem.experiment.primary_metric",
        plan.primary_metric.clone(),
    ));
    let comparison = experiment
        .result
        .as_ref()
        .map_or(&Value::Null, |result| &result["comparison"]);
    if let Some(verdict) = comparison["verdict"].as_str() {
        attributes.push(KeyValue::new(
            "golem.experiment.verdict",
            verdict.to_string(),
        ));
    }
    for arm in comparison["arms"].as_array().into_iter().flatten() {
        let id = arm["arm"].as_str().unwrap_or_default();
        for key in ["n", "mean", "delta", "lo", "hi", "accepted"] {
            attributes.push(attribute(format!("golem.comparison.{id}.{key}"), &arm[key]));
        }
    }
    let mut root = tracer
        .span_builder(format!("experiment {}", experiment.experiment_id))
        .with_kind(SpanKind::Internal)
        .with_start_time(start)
        .with_attributes(attributes)
        .start_with_context(tracer, &Context::new());
    if let Some(error) = &experiment.error {
        root.set_status(Status::error(error.clone()));
    }
    let root_cx = Context::new().with_span(root);

    for step in &plan.steps {
        let mine: Vec<&(&FinishedCall, (SystemTime, SystemTime))> = timed
            .iter()
            .filter(|(call, _)| call.step == step.name)
            .collect();
        if mine.is_empty() {
            continue;
        }
        let (step_start, step_end) = cover(mine.iter().map(|(_, span)| *span), now);
        let span = tracer
            .span_builder(format!("step {}", step.name))
            .with_start_time(step_start)
            .with_attributes([
                KeyValue::new("golem.step.name", step.name.clone()),
                KeyValue::new("golem.step.type", step.kind.clone()),
                KeyValue::new("gen_ai.provider.name", step.provider.clone()),
                KeyValue::new("gen_ai.request.model", step.model.clone()),
                KeyValue::new("golem.step.tools", step.tools),
            ])
            .start_with_context(tracer, &root_cx);
        let step_cx = root_cx.with_span(span);
        for (call, (call_start, call_end)) in mine {
            call_span(
                tracer,
                &step_cx,
                call,
                (&step.provider, &step.model, step.tools),
                content,
                *call_start,
                *call_end,
            );
        }
        step_cx.span().end_with_timestamp(step_end);
    }
    root_cx.span().end_with_timestamp(now);
    Ok(())
}

/// One call's span under its step's.
fn call_span(
    tracer: &SdkTracer,
    parent: &Context,
    call: &FinishedCall,
    (provider, model, tools): (&str, &str, bool),
    content: bool,
    start: SystemTime,
    end: SystemTime,
) {
    // A tool-using call runs an agent in a machine; any other asks a model once per try.
    let operation = if tools { "invoke_agent" } else { "chat" };
    let mut attributes = vec![
        KeyValue::new("gen_ai.operation.name", operation),
        KeyValue::new("gen_ai.provider.name", provider.to_string()),
        KeyValue::new("gen_ai.request.model", model.to_string()),
        KeyValue::new("golem.call.id", call.call_id.clone()),
        KeyValue::new("golem.item.id", call.item.clone()),
        KeyValue::new("golem.call.status", call.status.clone()),
        KeyValue::new("golem.call.attempts", call.attempt),
    ];
    match &call.arm {
        Some(arm) => attributes.push(KeyValue::new("golem.arm.id", arm.clone())),
        None => {
            let judge = call.call_id.rsplit('/').next().unwrap_or_default();
            attributes.push(KeyValue::new("golem.judge.number", judge.to_string()));
        }
    }
    let usage = &call.result["usage"];
    let cache_read = usage["cache_read_input_tokens"].as_u64();
    let cache_creation = usage["cache_creation_input_tokens"].as_u64();
    if let Some(uncached) = usage["input_tokens"].as_u64() {
        // gen_ai.usage.input_tokens counts cached input too.
        let input = uncached + cache_read.unwrap_or(0) + cache_creation.unwrap_or(0);
        attributes.push(KeyValue::new("gen_ai.usage.input_tokens", input as i64));
    }
    for (key, value) in [
        (
            "gen_ai.usage.output_tokens",
            usage["output_tokens"].as_u64(),
        ),
        ("gen_ai.usage.cache_read.input_tokens", cache_read),
        ("gen_ai.usage.cache_creation.input_tokens", cache_creation),
    ] {
        if let Some(value) = value {
            attributes.push(KeyValue::new(key, value as i64));
        }
    }
    if let Some(cost) = usage["cost_usd"].as_f64() {
        attributes.push(KeyValue::new("golem.cost_usd", cost));
    }
    if content {
        attributes.extend(messages(call));
    }
    let mut span = tracer
        .span_builder(format!("{operation} {model}"))
        .with_kind(SpanKind::Client)
        .with_start_time(start)
        .with_attributes(attributes)
        .start_with_context(tracer, parent);
    for (arm, scores) in call.result["scores"].as_object().into_iter().flatten() {
        for (metric, score) in scores.as_object().into_iter().flatten() {
            let mut fields = vec![
                KeyValue::new("gen_ai.evaluation.name", metric.clone()),
                KeyValue::new("golem.arm.id", arm.clone()),
            ];
            match score.as_f64() {
                Some(value) => fields.push(KeyValue::new("gen_ai.evaluation.score.value", value)),
                None => fields.push(attribute("gen_ai.evaluation.score.label".into(), score)),
            }
            span.add_event_with_timestamp("gen_ai.evaluation.result", end, fields);
        }
    }
    if call.status != "succeeded" {
        let error = call.result["error"]
            .as_str()
            .unwrap_or("failed")
            .to_string();
        span.set_attribute(KeyValue::new("error.type", "golem.call_failed"));
        span.set_status(Status::error(error));
    }
    span.end_with_timestamp(end);
}

/// A call's recorded prompt as `gen_ai.input.messages` and a succeeded call's answer as
/// `gen_ai.output.messages`, each a JSON list of `{role, parts: [{type: "text", content}]}`.
fn messages(call: &FinishedCall) -> Vec<KeyValue> {
    let text = |role: &str, content: &str| json!({"role": role, "parts": [{"type": "text", "content": content}]});
    let mut attributes = Vec::new();
    if let Some(prompt) = call.result["prompt"].as_array() {
        let input: Vec<Value> = prompt
            .iter()
            .map(|message| {
                text(
                    message["role"].as_str().unwrap_or("user"),
                    message["content"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        attributes.push(KeyValue::new(
            "gen_ai.input.messages",
            Value::Array(input).to_string(),
        ));
    }
    if call.status == "succeeded" && !call.result["answer"].is_null() {
        let mut output = text("assistant", &call.result["answer"].to_string());
        output["finish_reason"] = json!("stop");
        attributes.push(KeyValue::new(
            "gen_ai.output.messages",
            json!([output]).to_string(),
        ));
    }
    attributes
}

/// OTLP's HTTP client over ureq, which Golem already uses, rather than reqwest and tokio.
#[derive(Debug)]
struct UreqClient {
    agent: ureq::Agent,
}

impl UreqClient {
    fn new() -> UreqClient {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(EXPORT_TIMEOUT))
            .build()
            .into();
        UreqClient { agent }
    }
}

#[async_trait::async_trait]
impl opentelemetry_http::HttpClient for UreqClient {
    async fn send_bytes(
        &self,
        request: http::Request<bytes::Bytes>,
    ) -> Result<http::Response<bytes::Bytes>, opentelemetry_http::HttpError> {
        // The SDK's batch processor exports from a thread of its own, so a blocking call is fine.
        let (parts, body) = request.into_parts();
        let response = self
            .agent
            .run(http::Request::from_parts(parts, body.to_vec()))?;
        let (parts, mut body) = response.into_parts();
        let bytes = body.with_config().limit(MAX_REPLY_BYTES).read_to_vec()?;
        Ok(http::Response::from_parts(parts, bytes.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry::Value as Attr;
    use opentelemetry_otlp::WithExportConfig;
    use opentelemetry_sdk::trace::{InMemorySpanExporter, SpanData};
    use serde_json::json;

    fn call(
        call_id: &str,
        arm: Option<&str>,
        status: &str,
        result: Value,
        finished_at: &str,
    ) -> FinishedCall {
        FinishedCall {
            call_id: call_id.into(),
            step: call_id.split('/').next().unwrap().into(),
            item: "i1".into(),
            arm: arm.map(str::to_string),
            status: status.into(),
            attempt: 1,
            result,
            duration_ms: Some(2000),
            finished_at: Some(finished_at.into()),
        }
    }

    fn experiment() -> Experiment {
        let plan = json!({
            "question": "q", "dataset": "/data", "split": "tune",
            "arms": [{"id": "base"}, {"id": "labeled"}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "claude", "model": "claude-sonnet-5"},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 1, "metrics": ["reasoning"]},
            ],
            "primary_metric": "reasoning", "pilot_items": 1,
        });
        Experiment {
            experiment_id: "exp-1".into(),
            status: "failed".into(),
            created_at: "2026-12-10T00:00:00+00:00".into(),
            plan: plan.clone(),
            pinned_plan: Some(json!({"plan": plan})),
            plan_revision: 1,
            progress: None,
            result: Some(
                json!({"comparison": {"verdict": "labeled is better", "arms": [
                {"arm": "labeled", "n": 1, "mean": 4.0, "delta": 1.0, "lo": 0.5, "hi": 1.5,
                 "accepted": true}]}}),
            ),
            error: Some("1 call failed".into()),
            stage_claim: None,
        }
    }

    fn spans() -> Vec<SpanData> {
        spans_with(false)
    }

    /// An exporter that takes 50 ms a batch, as a collector over the network can.
    #[derive(Debug, Clone)]
    struct Slow(InMemorySpanExporter);

    impl opentelemetry_sdk::trace::SpanExporter for Slow {
        async fn export(&self, batch: Vec<SpanData>) -> opentelemetry_sdk::error::OTelSdkResult {
            std::thread::sleep(Duration::from_millis(50));
            self.0.export(batch).await
        }
    }

    #[test]
    fn an_experiment_with_thousands_of_calls_exports_every_span() {
        let calls: Vec<FinishedCall> = (0..3000)
            .map(|n| {
                call(
                    &format!("draft/i{n}/base"),
                    Some("base"),
                    "succeeded",
                    json!({}),
                    "2026-12-10T00:00:02+00:00",
                )
            })
            .collect();
        let count = |provider: SdkTracerProvider, exporter: &InMemorySpanExporter| {
            emit(
                &provider.tracer("golem"),
                &experiment(),
                &calls,
                false,
                SystemTime::now(),
            )
            .unwrap();
            provider.force_flush().unwrap();
            exporter.get_finished_spans().unwrap().len()
        };
        let all = InMemorySpanExporter::default();
        let expected = count(
            SdkTracerProvider::builder()
                .with_simple_exporter(all.clone())
                .build(),
            &all,
        );
        let slow = InMemorySpanExporter::default();
        assert_eq!(count(provider(Slow(slow.clone())), &slow), expected);
    }

    fn spans_with(content: bool) -> Vec<SpanData> {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let usage = json!({"input_tokens": 100, "cache_read_input_tokens": 20,
                           "output_tokens": 30, "cost_usd": 0.01});
        let calls = [
            call(
                "draft/i1/base",
                Some("base"),
                "succeeded",
                json!({"answer": {"reply": "x"}, "usage": usage,
                       "prompt": [{"role": "system", "content": "Draft a reply."},
                                  {"role": "user", "content": "Should we ship?"}]}),
                "2026-12-10T00:00:02+00:00",
            ),
            call(
                "draft/i1/labeled",
                Some("labeled"),
                "failed",
                json!({"error": "claude exited 1",
                       "prompt": [{"role": "user", "content": "Should we ship?"}]}),
                "2026-12-10T00:00:03+00:00",
            ),
            call(
                "judge/i1/1",
                None,
                "succeeded",
                json!({"answer": {}, "scores": {"base": {"reasoning": 3}, "labeled": {"reasoning": 4}}}),
                "2026-12-10T00:00:06+00:00",
            ),
        ];
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_947_210);
        emit(
            &provider.tracer("golem"),
            &experiment(),
            &calls,
            content,
            now,
        )
        .unwrap();
        provider.force_flush().unwrap();
        exporter.get_finished_spans().unwrap()
    }

    fn named<'a>(spans: &'a [SpanData], name: &str) -> &'a SpanData {
        spans.iter().find(|span| span.name == name).unwrap()
    }

    fn get(span: &SpanData, key: &str) -> Option<Attr> {
        span.attributes
            .iter()
            .find(|kv| kv.key.as_str() == key)
            .map(|kv| kv.value.clone())
    }

    fn at(text: &str) -> SystemTime {
        let stamp: jiff::Timestamp = text.parse().unwrap();
        SystemTime::UNIX_EPOCH + Duration::from_secs(stamp.as_second() as u64)
    }

    #[test]
    fn an_experiment_becomes_one_trace_of_steps_and_calls_with_gen_ai_attributes() {
        let spans = spans();
        let names: Vec<&str> = spans.iter().map(|span| span.name.as_ref()).collect();
        assert_eq!(spans.len(), 6, "{names:?}");
        let root = named(&spans, "experiment exp-1");
        let draft = named(&spans, "step draft");
        let judge_step = named(&spans, "step judge");
        assert!(
            spans
                .iter()
                .all(|span| span.span_context.trace_id() == root.span_context.trace_id())
        );
        assert_eq!(draft.parent_span_id, root.span_context.span_id());
        assert_eq!(judge_step.parent_span_id, root.span_context.span_id());
        assert_eq!(get(root, "golem.experiment.status"), Some("failed".into()));
        assert_eq!(
            get(root, "golem.experiment.verdict"),
            Some("labeled is better".into())
        );
        assert_eq!(
            get(root, "golem.comparison.labeled.delta"),
            Some(1.0.into())
        );
        assert_eq!(
            get(root, "golem.comparison.labeled.accepted"),
            Some(true.into())
        );
        assert_eq!(root.status, Status::error("1 call failed"));
        // The experiment starts with its first call and the draft step covers its calls.
        assert_eq!(root.start_time, at("2026-12-10T00:00:00+00:00"));
        assert_eq!(
            (draft.start_time, draft.end_time),
            (
                at("2026-12-10T00:00:00+00:00"),
                at("2026-12-10T00:00:03+00:00")
            )
        );

        let chats: Vec<&SpanData> = spans
            .iter()
            .filter(|span| span.name == "chat claude-sonnet-5")
            .collect();
        assert_eq!(chats.len(), 2);
        let base = chats
            .iter()
            .find(|span| get(span, "golem.arm.id") == Some("base".into()))
            .unwrap();
        assert_eq!(base.parent_span_id, draft.span_context.span_id());
        assert_eq!(base.span_kind, SpanKind::Client);
        for (key, value) in [
            ("gen_ai.operation.name", Attr::from("chat")),
            ("gen_ai.provider.name", "claude".into()),
            ("gen_ai.request.model", "claude-sonnet-5".into()),
            ("gen_ai.usage.input_tokens", 120i64.into()),
            ("gen_ai.usage.cache_read.input_tokens", 20i64.into()),
            ("gen_ai.usage.output_tokens", 30i64.into()),
            ("golem.cost_usd", 0.01.into()),
            ("golem.call.id", "draft/i1/base".into()),
            ("golem.item.id", "i1".into()),
        ] {
            assert_eq!(get(base, key), Some(value), "{key}");
        }
        assert_eq!(
            (base.start_time, base.end_time),
            (
                at("2026-12-10T00:00:00+00:00"),
                at("2026-12-10T00:00:02+00:00")
            )
        );
        let failed = chats
            .iter()
            .find(|span| get(span, "golem.arm.id") == Some("labeled".into()))
            .unwrap();
        assert_eq!(failed.status, Status::error("claude exited 1"));
        assert_eq!(get(failed, "error.type"), Some("golem.call_failed".into()));

        let judge = named(&spans, "chat m");
        assert_eq!(judge.parent_span_id, judge_step.span_context.span_id());
        assert_eq!(get(judge, "golem.judge.number"), Some("1".into()));
        let scores: Vec<(Option<Attr>, Option<Attr>, Option<Attr>)> = judge
            .events
            .iter()
            .map(|event| {
                assert_eq!(event.name, "gen_ai.evaluation.result");
                let field = |key: &str| {
                    event
                        .attributes
                        .iter()
                        .find(|kv| kv.key.as_str() == key)
                        .map(|kv| kv.value.clone())
                };
                (
                    field("golem.arm.id"),
                    field("gen_ai.evaluation.name"),
                    field("gen_ai.evaluation.score.value"),
                )
            })
            .collect();
        assert_eq!(
            scores,
            [
                (
                    Some("base".into()),
                    Some("reasoning".into()),
                    Some(3.0.into())
                ),
                (
                    Some("labeled".into()),
                    Some("reasoning".into()),
                    Some(4.0.into())
                ),
            ]
        );
    }

    /// A one-request OTLP collector on 127.0.0.1: the request's head and body.
    fn collector() -> (String, std::thread::JoinHandle<(String, Vec<u8>)>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1/traces", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let length: usize = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")?
                        .trim()
                        .parse()
                        .ok()
                })
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let mut stream = stream;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/x-protobuf\r\ncontent-length: 0\r\n\r\n")
                .unwrap();
            (head, body)
        });
        (address, handle)
    }

    #[test]
    fn the_exporter_posts_the_trace_to_the_collector_as_protobuf_through_ureq() {
        let (endpoint, collector) = collector();
        let exporter = SpanExporter::builder()
            .with_http()
            .with_http_client(UreqClient::new())
            .with_endpoint(endpoint)
            .with_headers([("authorization".to_string(), "Bearer t0ken".to_string())].into())
            .build()
            .unwrap();
        let provider = SdkTracerProvider::builder()
            .with_batch_exporter(exporter)
            .with_resource(resource())
            .build();
        let now = SystemTime::now();
        emit(&provider.tracer("golem"), &experiment(), &[], false, now).unwrap();
        provider.force_flush().unwrap();
        let (head, body) = collector.join().unwrap();
        let head = head.to_ascii_lowercase();
        assert!(head.starts_with("post /v1/traces http/1.1"), "{head}");
        assert!(
            head.contains("content-type: application/x-protobuf"),
            "{head}"
        );
        assert!(head.contains("authorization: bearer t0ken"), "{head}");
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("experiment exp-1") && text.contains("golem"),
            "{text}"
        );
    }

    #[test]
    fn prompts_and_answers_stay_out_unless_content_export_is_on() {
        let off = spans_with(false);
        for span in &off {
            assert_eq!(get(span, "gen_ai.input.messages"), None, "{}", span.name);
            assert_eq!(get(span, "gen_ai.output.messages"), None, "{}", span.name);
        }
        let on = spans_with(true);
        let chats: Vec<&SpanData> = on
            .iter()
            .filter(|span| span.name == "chat claude-sonnet-5")
            .collect();
        let arm = |id: &str| {
            *chats
                .iter()
                .find(|span| get(span, "golem.arm.id") == Some(id.to_string().into()))
                .unwrap()
        };
        let parse = |span: &SpanData, key: &str| -> Option<Value> {
            get(span, key).map(|value| serde_json::from_str(value.as_str().as_ref()).unwrap())
        };
        let base = arm("base");
        assert_eq!(
            parse(base, "gen_ai.input.messages"),
            Some(json!([
                {"role": "system", "parts": [{"type": "text", "content": "Draft a reply."}]},
                {"role": "user", "parts": [{"type": "text", "content": "Should we ship?"}]},
            ]))
        );
        assert_eq!(
            parse(base, "gen_ai.output.messages"),
            Some(json!([{"role": "assistant", "finish_reason": "stop",
                         "parts": [{"type": "text", "content": "{\"reply\":\"x\"}"}]}]))
        );
        // A failed call has its prompt but no answer; a call that recorded no prompt has none.
        let failed = arm("labeled");
        assert!(parse(failed, "gen_ai.input.messages").is_some());
        assert_eq!(get(failed, "gen_ai.output.messages"), None);
        let judge = named(&on, "chat m");
        assert_eq!(get(judge, "gen_ai.input.messages"), None);
        assert!(parse(judge, "gen_ai.output.messages").is_some());
    }

    #[test]
    fn a_pinned_plan_that_no_longer_parses_exports_nothing() {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let mut old = experiment();
        old.pinned_plan.as_mut().unwrap()["plan"]["retired_field"] = json!(true);
        let refused = emit(
            &provider.tracer("golem"),
            &old,
            &[],
            false,
            SystemTime::now(),
        );
        assert!(refused.unwrap_err().message.contains("retired_field"));
        provider.force_flush().unwrap();
        assert!(exporter.get_finished_spans().unwrap().is_empty());
    }

    #[test]
    fn export_is_off_unless_the_setting_is_on() {
        init(&json!({"otel_export": "off"}));
        init(&json!({}));
        init(&json!({"otel_export": "off", "otel_export_content": "on"}));
        assert!(PROVIDER.get().is_none());
        assert!(!exports_content());
    }
}
