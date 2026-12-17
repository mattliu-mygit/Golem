//! Cost estimates for experiments. Before a start, `estimate` says what the experiment's model
//! calls may spend; after calls run, `actual` says what the calls that reported usage spent.
//!
//! Each step's estimate is a low-high range:
//!
//! ```text
//! calls          = items × arms (draft and custom steps), items × judges (the judge step)
//! input tokens   = Σ over calls: the tokens of the prompt Golem builds for that call, plus
//!                  each earlier answer the prompt quotes at that step's output estimate
//! output tokens  = calls × output per call: the 10th and 90th percentile of past experiments'
//!                  calls of the same step type that recorded usage, or DRAFT_OUTPUT and
//!                  JUDGE_OUTPUT
//! high           × RETRY_ALLOWANCE, for calls that ask again when an answer doesn't fit
//! dollars        = input × input price + output × output price, from data/prices.json;
//!                  Devin, Cursor, tool-using steps, and unpriced models
//!                  get none
//! ```
//!
//! When the eevee config places a kind of call on a provider, the summary also says where each
//! kind runs (`name_places`); what a provider charges for its environments' time has no dollar
//! figure.
//!
//! It is a rough guide, never a limit: nothing refuses or stops a run over it. Only Claude
//! reports usage (`judges::cli::reported_usage`), so past runs sharpen the output estimate and
//! show an actual only for Claude steps.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use golem_eval::judges::inference::{JsonSchemaSpec, Message, json_output_contract_messages};
use golem_eval::tokens::count_tokens;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::Checked;
use super::dataset::Item;
use super::placement::Kind;
use super::plan::{Plan, Step, placeholders};
use super::prompts;

static PRICES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/prices.json")).expect("price data is JSON")
});

/// API list prices per million tokens, by `<provider>:<model>` (data/prices.json).
pub fn prices() -> &'static Value {
    &PRICES
}

/// The event the start records with the estimate the user confirmed; the store keeps it when it
/// drops old events.
pub const ESTIMATE_EVENT: &str = "cost_estimated";
/// Output tokens per call, hidden reasoning included, until past calls of the step type record
/// usage. A draft or custom answer is a reply of a few paragraphs; a judge's answer is a few
/// scores; a reasoning model may think at length before either.
const DRAFT_OUTPUT: Span = Span {
    low: 300.0,
    high: 3000.0,
};
const JUDGE_OUTPUT: Span = Span {
    low: 100.0,
    high: 2000.0,
};
/// The fewest past calls of a step type whose usage replaces the default.
const PAST_MIN_CALLS: usize = 5;
/// The high estimate's room for calls that ask again: one extra try in four calls.
const RETRY_ALLOWANCE: f64 = 1.25;

/// A low-high range of tokens or dollars.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub low: f64,
    pub high: f64,
}

impl Span {
    fn scaled(self, by: f64) -> Span {
        Span {
            low: self.low * by,
            high: self.high * by,
        }
    }

    fn plus(self, other: Span) -> Span {
        Span {
            low: self.low + other.low,
            high: self.high + other.high,
        }
    }

    /// Whole tokens, or dollars to the hundredth of a cent, so the confirmed text reads cleanly.
    fn rounded(self, places: i32) -> Span {
        let round = |value: f64| {
            let factor = 10f64.powi(places);
            (value * factor).round() / factor
        };
        Span {
            low: round(self.low),
            high: round(self.high),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepEstimate {
    pub step: String,
    pub provider: String,
    pub model: String,
    pub calls: u64,
    /// None for a tool-using step, whose agent takes as many turns as it needs.
    pub input_tokens: Option<Span>,
    pub output_tokens: Option<Span>,
    /// Where the output per call comes from.
    pub output_basis: String,
    /// None when the step isn't billed per token at a price Golem knows.
    pub usd: Option<Span>,
    /// The price used, or why there is no dollar estimate.
    pub billing: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    pub summary: String,
    pub calls: u64,
    /// Over the steps whose tokens are estimated.
    pub tokens: Option<Span>,
    /// Over the priced steps.
    pub usd: Option<Span>,
    pub priced_calls: u64,
    pub steps: Vec<StepEstimate>,
    pub assumptions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepActual {
    pub step: String,
    /// Finished calls, succeeded or failed.
    pub calls: u64,
    /// The finished calls that reported usage.
    pub reported: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Actual {
    pub summary: String,
    pub calls: u64,
    pub reported: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub usd: Option<f64>,
    pub steps: Vec<StepActual>,
}

/// Past experiments' recorded output tokens per call, by step type.
#[derive(Debug, Default)]
pub struct Past(pub BTreeMap<String, Vec<u64>>);

/// Adds one try's usage to a call's: token counts and `cost_usd` sum.
pub fn add_usage(total: &mut Map<String, Value>, more: &Map<String, Value>) {
    for (key, value) in more {
        let sum = match (total.get(key), value) {
            (Some(Value::Number(a)), Value::Number(b)) if a.is_u64() && b.is_u64() => {
                Value::from(a.as_u64().unwrap_or(0) + b.as_u64().unwrap_or(0))
            }
            (Some(a), b) => Value::from(a.as_f64().unwrap_or(0.0) + b.as_f64().unwrap_or(0.0)),
            (None, b) => b.clone(),
        };
        total.insert(key.clone(), sum);
    }
}

/// A recorded usage's input tokens: uncached, cache writes, and cache reads.
fn input_of(usage: &Map<String, Value>) -> u64 {
    [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .filter_map(|key| usage.get(*key).and_then(Value::as_u64))
    .sum()
}

fn output_of(usage: &Map<String, Value>) -> Option<u64> {
    usage.get("output_tokens").and_then(Value::as_u64)
}

/// A step type's output per call and where it comes from. Custom steps count as drafts.
fn output_per_call(kind: &str, past: &Past) -> (Span, String) {
    let kind = if kind == "judge" { "judge" } else { "draft" };
    let words = if kind == "judge" {
        "judge"
    } else {
        "draft or custom"
    };
    if let Some(counts) = past.0.get(kind).filter(|c| c.len() >= PAST_MIN_CALLS) {
        let mut sorted = counts.clone();
        sorted.sort_unstable();
        let at = |share: f64| sorted[((sorted.len() - 1) as f64 * share).round() as usize] as f64;
        let span = Span {
            low: at(0.1),
            high: at(0.9),
        };
        let basis = format!(
            "{}–{} per call, the 10th to 90th percentile of {} past {words} calls that recorded \
             usage",
            tokens(span.low),
            tokens(span.high),
            sorted.len()
        );
        return (span, basis);
    }
    let span = if kind == "judge" {
        JUDGE_OUTPUT
    } else {
        DRAFT_OUTPUT
    };
    let basis = format!(
        "{}–{} per call, Golem's default for a {words} answer until past calls record usage",
        tokens(span.low),
        tokens(span.high)
    );
    (span, basis)
}

/// The tokens of the messages a call sends, its output contract included, counted the way the
/// step's provider counts: OpenAI's tokenizer for Codex, UTF-8 bytes ÷ 3 otherwise.
fn prompt_tokens(step: &Step, messages: &[Message], spec: &JsonSchemaSpec) -> f64 {
    let counter = if step.provider == "codex" {
        "o200k_base"
    } else {
        "utf8_bytes_div_3"
    };
    json_output_contract_messages(messages, spec)
        .iter()
        .map(|message| count_tokens(&message.content, counter).unwrap_or(0))
        .sum::<usize>() as f64
}

/// A draft or custom step's template for one item, earlier steps' answers left empty, and the
/// earlier steps it quotes, once per placeholder.
fn rendered(step: &Step, item: &Item, checked: &Checked) -> (String, Vec<String>) {
    let answer = checked.dataset.answers.get(&item.id);
    let text = prompts::render(step.template(), &|source: &str, field: &str| match source {
        "item" => item.fields.get(field).cloned(),
        "answer" => answer.and_then(|answer| answer.get(field).cloned()),
        _ => None,
    });
    let quoted = placeholders(step.template())
        .into_iter()
        .map(|(source, _)| source)
        .filter(|source| source != "item" && source != "answer")
        .collect();
    (text, quoted)
}

/// The input tokens of every call `step` makes, with each quoted earlier answer at its step's
/// output per call (`outputs`, by step name).
fn input_tokens(checked: &Checked, step: &Step, outputs: &BTreeMap<String, Span>) -> Span {
    let plan = &checked.plan;
    let quoted_at = |sources: &[String]| {
        sources.iter().fold(
            Span {
                low: 0.0,
                high: 0.0,
            },
            |sum, source| {
                sum.plus(outputs.get(source).copied().unwrap_or(Span {
                    low: 0.0,
                    high: 0.0,
                }))
            },
        )
    };
    let mut total = Span {
        low: 0.0,
        high: 0.0,
    };
    for (index, item) in checked.dataset.items.iter().enumerate() {
        if step.kind == "judge" {
            let arms: Vec<String> = plan.arms.iter().map(|arm| arm.id.clone()).collect();
            let shown = prompts::labels(&arms, index, 0, !plan.exception("blind_judging"));
            let empty: Vec<(String, String)> = shown
                .iter()
                .map(|(label, _)| (label.clone(), String::new()))
                .collect();
            let labels: Vec<String> = shown.into_iter().map(|(label, _)| label).collect();
            let real = checked
                .dataset
                .answers
                .get(&item.id)
                .and_then(|answer| answer.get("real"))
                .cloned()
                .unwrap_or_default();
            let blind = !plan.exception("blind_judging");
            let messages = prompts::judge(item, &real, &empty, &step.metrics, blind);
            let spec = prompts::judge_schema(&labels, &step.metrics);
            // The judge reads every arm's draft.
            let draft = plan
                .draft()
                .map_or(String::new(), |draft| draft.name.clone());
            let base = prompt_tokens(step, &messages, &spec);
            let one = Span {
                low: base,
                high: base,
            }
            .plus(quoted_at(&vec![draft; arms.len()]));
            total = total.plus(one.scaled(step.judges.unwrap_or(1) as f64));
            continue;
        }
        let (text, quoted) = rendered(step, item, checked);
        let spec = JsonSchemaSpec {
            name: format!("experiment_{}", step.name),
            schema: step.answer_schema(),
            examples: Vec::new(),
        };
        for arm in &plan.arms {
            let messages = if step.kind == "draft" {
                let skill = checked.skills.get(&arm.id).and_then(Option::as_deref);
                prompts::draft(skill, item, &text)
            } else {
                prompts::custom(&text)
            };
            let base = prompt_tokens(step, &messages, &spec);
            total = total.plus(
                Span {
                    low: base,
                    high: base,
                }
                .plus(quoted_at(&quoted)),
            );
        }
    }
    total
}

fn calls(plan: &Plan, items: usize, step: &Step) -> u64 {
    let per_item = if step.kind == "judge" {
        step.judges.unwrap_or(1)
    } else {
        plan.arms.len()
    };
    (items * per_item) as u64
}

/// The step's API price from `prices`, as (input, output) dollars per million tokens and the
/// words naming it.
fn price(prices: &Value, step: &Step) -> Option<(f64, f64, String)> {
    let found = &prices["models"][format!("{}:{}", step.provider, step.model)];
    let (input, output) = (found["input"].as_f64()?, found["output"].as_f64()?);
    let source = found["source"].as_str().unwrap_or("the provider");
    let checked = prices["checked_at"].as_str().unwrap_or("an unknown date");
    Some((
        input,
        output,
        format!(
            "API list price ${input} in, ${output} out per million tokens ({source}, checked \
             {checked})"
        ),
    ))
}

/// What the checked plan's calls may spend, given past usage and `prices`.
pub fn estimate(checked: &Checked, past: &Past, prices: &Value) -> Estimate {
    let plan = &checked.plan;
    let items = checked.dataset.items.len();
    let mut outputs: BTreeMap<String, Span> = BTreeMap::new();
    let mut steps = Vec::new();
    for step in &plan.steps {
        let count = calls(plan, items, step);
        let (per_call, basis) = output_per_call(&step.kind, past);
        outputs.insert(step.name.clone(), per_call);
        let mut estimate = StepEstimate {
            step: step.name.clone(),
            provider: step.provider.clone(),
            model: step.model.clone(),
            calls: count,
            input_tokens: None,
            output_tokens: None,
            output_basis: basis,
            usd: None,
            billing: String::new(),
        };
        if step.tools {
            estimate.output_basis = "not estimated".into();
            estimate.billing = tool_billing("a Smol machine");
            steps.push(estimate);
            continue;
        }
        let with_retries = |span: Span| Span {
            low: span.low,
            high: span.high * RETRY_ALLOWANCE,
        };
        let input = with_retries(input_tokens(checked, step, &outputs));
        let output = with_retries(per_call.scaled(count as f64));
        estimate.input_tokens = Some(input.rounded(0));
        estimate.output_tokens = Some(output.rounded(0));
        if let Some(who) = billed_by(&step.provider) {
            estimate.billing = format!("billed by {who}, not estimated");
        } else if let Some((input_price, output_price, words)) = price(prices, step) {
            let usd = |input: f64, output: f64| (input * input_price + output * output_price) / 1e6;
            estimate.usd = Some(
                Span {
                    low: usd(input.low, output.low),
                    high: usd(input.high, output.high),
                }
                .rounded(4),
            );
            estimate.billing = words;
        } else {
            estimate.billing = format!(
                "no API price in Golem's catalog for {}:{}, so no dollar estimate",
                step.provider, step.model
            );
        }
        steps.push(estimate);
    }
    let mut assumptions = vec![
        "Calls: every item through every arm for draft and custom steps, and every item once per \
         judge for the judge step. The pilot's items are part of the full run, not extra."
            .to_string(),
        "Input tokens: counted from the prompts Golem builds from this dataset and these \
         skills, as UTF-8 bytes ÷ 3, or with OpenAI's tokenizer for Codex. Each CLI adds its own \
         instructions, which aren't counted, and no prompt caching is assumed. An earlier answer \
         a prompt quotes counts at its step's output estimate."
            .to_string(),
        format!(
            "Output tokens include hidden reasoning. The high end also allows one retry in four \
             calls (×{RETRY_ALLOWANCE}); a call asks again, up to 3 times, when its answer \
             doesn't fit."
        ),
    ];
    if steps.iter().any(|step| step.usd.is_some()) {
        assumptions.push(
            "Dollars are API list prices. Claude Code or Codex signed in with a subscription \
             bills that plan instead, so then this is what the same calls would cost on the API."
                .into(),
        );
    }
    if plan.steps.iter().any(|step| step.provider == "devin") {
        assumptions.push("Devin bills in ACUs, which Golem doesn't estimate.".into());
    }
    if plan.steps.iter().any(|step| step.provider == "cursor") {
        assumptions.push(
            "Cursor bills its calls to your Cursor plan, which Golem doesn't estimate.".into(),
        );
    }
    finish(steps, assumptions)
}

/// Says in `estimate` where each kind of call `plan` uses runs, given `places` from
/// [`placement::where_kinds_run`]: when any kind runs on a provider, the summary ends by naming
/// each kind's place ("drafts and judges on coreweave") and that the providers' environment time
/// isn't estimated, and a tool-using step's billing names where its agent runs. A resume's
/// estimate passes where drafts and judges run now and where tool-using calls started. With every call on this Mac it changes nothing; an
/// unreadable config is named instead.
pub fn name_places(
    estimate: &mut Estimate,
    plan: &Plan,
    places: &Result<BTreeMap<Kind, Option<String>>, String>,
) {
    let places = match places {
        Ok(places) => places,
        Err(error) => {
            estimate
                .summary
                .push_str(&format!(" Where calls run is unknown: {error}"));
            return;
        }
    };
    if let Some(place) = places.get(&Kind::Tool) {
        let place = match place {
            Some(provider) => format!("an environment on {provider}"),
            None => "a Smol machine".into(),
        };
        for step in &mut estimate.steps {
            if plan.steps.iter().any(|s| s.name == step.step && s.tools) {
                step.billing = tool_billing(&place);
            }
        }
    }
    if let Some(sentence) = places_sentence(places) {
        estimate.summary.push(' ');
        estimate.summary.push_str(&sentence);
    }
}

/// "Where calls run: …", naming each kind's place, or `None` when every kind runs on this Mac.
fn places_sentence(places: &BTreeMap<Kind, Option<String>>) -> Option<String> {
    let mut providers: Vec<&str> = Vec::new();
    for name in places.values().flatten() {
        if !providers.contains(&name.as_str()) {
            providers.push(name);
        }
    }
    if providers.is_empty() {
        return None;
    }
    // Each place with its kinds, in the order the kinds first name it.
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for (kind, place) in places {
        let place = place.as_deref().unwrap_or("this Mac");
        match groups.iter_mut().find(|(known, _)| *known == place) {
            Some((_, kinds)) => kinds.push(kind.plural()),
            None => groups.push((place, vec![kind.plural()])),
        }
    }
    let groups: Vec<String> = groups
        .into_iter()
        .map(|(place, kinds)| format!("{} on {place}", listed(&kinds)))
        .collect();
    let charges = match providers.as_slice() {
        [one] => format!("what {one} charges for its environments' time isn't estimated"),
        _ => "what the providers charge for their environments' time isn't estimated".into(),
    };
    Some(format!(
        "Where calls run: {}; {charges}.",
        groups.join(", ")
    ))
}

/// "a", "a and b", "a, b and c".
fn listed(words: &[&str]) -> String {
    match words.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// A tool-using step's billing: its agent runs in `place`.
fn tool_billing(place: &str) -> String {
    format!(
        "uses tools: an agent in {place} takes as many turns as it needs, so its tokens aren't \
         estimated; billed by Devin in ACUs"
    )
}

/// The CLI providers that bill outside API prices, and who bills them.
const BILLED_OUTSIDE: [(&str, &str); 2] =
    [("devin", "Devin in ACUs"), ("cursor", "your Cursor plan")];

/// Who bills `provider`'s calls when it isn't billed at API prices.
fn billed_by(provider: &str) -> Option<&'static str> {
    BILLED_OUTSIDE
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, who)| *who)
}

/// The estimate's totals and summary over its steps.
fn finish(steps: Vec<StepEstimate>, assumptions: Vec<String>) -> Estimate {
    let calls: u64 = steps.iter().map(|step| step.calls).sum();
    let sum = |spans: Vec<Span>| {
        spans
            .into_iter()
            .reduce(Span::plus)
            .map(|span| span.rounded(4))
    };
    let tokens_total = sum(steps
        .iter()
        .filter_map(|step| Some(step.input_tokens?.plus(step.output_tokens?)))
        .collect());
    let usd = sum(steps.iter().filter_map(|step| step.usd).collect());
    let priced_calls: u64 = steps
        .iter()
        .filter(|step| step.usd.is_some())
        .map(|step| step.calls)
        .sum();
    let billed_outside: Vec<(&str, u64)> = BILLED_OUTSIDE
        .iter()
        .map(|(provider, who)| {
            let count: u64 = steps
                .iter()
                .filter(|step| step.provider == *provider)
                .map(|step| step.calls)
                .sum();
            (*who, count)
        })
        .collect();
    let unpriced =
        calls - priced_calls - billed_outside.iter().map(|(_, count)| count).sum::<u64>();
    let mut summary = format!(
        "Estimate, not a quote: {}",
        counted(calls, "model call", "model calls")
    );
    if let Some(total) = tokens_total {
        summary.push_str(&format!(", about {} tokens", range(total, tokens)));
    }
    let mut after = Vec::new();
    match usd {
        Some(usd) if priced_calls == calls => {
            summary.push_str(&format!(", {} at API list prices", range(usd, dollars)));
        }
        Some(usd) => after.push(format!(
            "{} at API list prices for {priced_calls} of them",
            range(usd, dollars)
        )),
        None => {}
    }
    for (who, count) in billed_outside {
        if count > 0 {
            after.push(format!(
                "{} billed by {who}, not estimated",
                counted(count, "is", "are")
            ));
        }
    }
    if unpriced > 0 {
        after.push(format!(
            "{} no price in Golem's catalog",
            counted(unpriced, "has", "have")
        ));
    }
    for part in after {
        summary.push_str(&format!("; {part}"));
    }
    summary.push('.');
    Estimate {
        summary,
        calls,
        tokens: tokens_total,
        usd,
        priced_calls,
        steps,
        assumptions,
    }
}

/// The estimate for only the calls that haven't succeeded yet, given each step's succeeded calls:
/// what a resume may spend.
pub fn remaining(estimate: &Estimate, succeeded: &BTreeMap<String, u64>) -> Estimate {
    let steps = estimate
        .steps
        .iter()
        .map(|step| {
            let done = succeeded
                .get(&step.step)
                .copied()
                .unwrap_or(0)
                .min(step.calls);
            let share = if step.calls == 0 {
                0.0
            } else {
                (step.calls - done) as f64 / step.calls as f64
            };
            StepEstimate {
                calls: step.calls - done,
                input_tokens: step.input_tokens.map(|span| span.scaled(share).rounded(0)),
                output_tokens: step.output_tokens.map(|span| span.scaled(share).rounded(0)),
                usd: step.usd.map(|span| span.scaled(share).rounded(4)),
                ..step.clone()
            }
        })
        .collect();
    finish(steps, estimate.assumptions.clone())
}

/// What the finished calls spent, by step in plan order, from each call's step and recorded
/// result (`usage` when its provider reported one); `running` says "so far".
pub fn actual(step_order: &[String], calls: &[(String, Value)], running: bool) -> Actual {
    let mut steps: Vec<StepActual> = step_order
        .iter()
        .map(|step| StepActual {
            step: step.clone(),
            calls: 0,
            reported: 0,
            input_tokens: 0,
            output_tokens: 0,
            usd: None,
        })
        .collect();
    for (step, result) in calls {
        let Some(found) = steps.iter_mut().find(|found| &found.step == step) else {
            continue;
        };
        found.calls += 1;
        let Some(usage) = result["usage"].as_object() else {
            continue;
        };
        let Some(output) = output_of(usage) else {
            continue;
        };
        found.reported += 1;
        found.input_tokens += input_of(usage);
        found.output_tokens += output;
        if let Some(cost) = usage.get("cost_usd").and_then(Value::as_f64) {
            found.usd = Some(found.usd.unwrap_or(0.0) + cost);
        }
    }
    for step in &mut steps {
        step.usd = step.usd.map(|usd| (usd * 1e4).round() / 1e4);
    }
    let calls: u64 = steps.iter().map(|step| step.calls).sum();
    let reported: u64 = steps.iter().map(|step| step.reported).sum();
    let input_tokens: u64 = steps.iter().map(|step| step.input_tokens).sum();
    let output_tokens: u64 = steps.iter().map(|step| step.output_tokens).sum();
    let usd = steps
        .iter()
        .filter_map(|step| step.usd)
        .reduce(|a, b| a + b)
        .map(|usd| (usd * 1e4).round() / 1e4);
    let lead = if running { "Actual so far" } else { "Actual" };
    let summary = if reported == 0 {
        format!(
            "{lead}: none of the {} reported usage; only Claude reports it to Golem.",
            counted(calls, "finished call", "finished calls")
        )
    } else {
        let spent = usd.map_or(String::new(), |usd| {
            format!("{} (Claude Code's figure at API prices) and ", dollars(usd))
        });
        format!(
            "{lead}: {spent}{} tokens for the {reported} of {} that reported usage; only Claude \
             reports it to Golem.",
            tokens((input_tokens + output_tokens) as f64),
            counted(calls, "finished call", "finished calls")
        )
    };
    Actual {
        summary,
        calls,
        reported,
        input_tokens,
        output_tokens,
        usd,
        steps,
    }
}

/// "1 call" or "12 calls".
fn counted(count: u64, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

/// A token count in words: 850, 3k, 3.1k, 31k, 1.2M.
fn tokens(value: f64) -> String {
    if value < 1000.0 {
        format!("{value:.0}")
    } else if value < 10_000.0 {
        format!("{:.1}k", value / 1000.0).replace(".0k", "k")
    } else if value < 1_000_000.0 {
        format!("{:.0}k", value / 1000.0)
    } else {
        format!("{:.1}M", value / 1_000_000.0).replace(".0M", "M")
    }
}

/// Dollars in words: under $0.01, $0.42, $120.
fn dollars(value: f64) -> String {
    if value < 0.005 {
        "under $0.01".into()
    } else if value < 100.0 {
        format!("${value:.2}")
    } else {
        format!("${value:.0}")
    }
}

/// "a–b", or one value when both ends read the same.
fn range(span: Span, words: impl Fn(f64) -> String) -> String {
    let (low, high) = (words(span.low), words(span.high));
    if low == high {
        low
    } else {
        format!("{low}–{high}")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// tests/fixtures/experiment-cost: two tune items and the base and candidate arms' skills.
    fn fixture() -> String {
        format!(
            "{}/tests/fixtures/experiment-cost",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// A Claude draft, a Codex custom step that quotes the draft, and two Devin judges.
    fn plan(draft_model: &str) -> Value {
        let root = fixture();
        json!({
            "question": "Does leading with the decision help?",
            "dataset": format!("{root}/data"),
            "split": "tune",
            "arms": [{"id": "base", "skill_dir": format!("{root}/skills/base")},
                     {"id": "candidate", "skill_dir": format!("{root}/skills/candidate")}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "claude", "model": draft_model},
                {"name": "short", "type": "custom", "provider": "codex", "model": "gpt-5.6-luna",
                 "prompt": "Shorten this reply: {{draft.reply}}",
                 "schema": {"type": "object", "properties": {"reply": {"type": "string"}},
                            "required": ["reply"]}},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 2, "metrics": ["reasoning"]},
            ],
            "primary_metric": "reasoning",
            "pilot_items": 1,
        })
    }

    fn check_plan(plan: &Value) -> Checked {
        super::super::check(plan).unwrap_or_else(|problems| panic!("{problems:?}"))
    }

    fn step<'a>(estimate: &'a Estimate, name: &str) -> &'a StepEstimate {
        estimate
            .steps
            .iter()
            .find(|step| step.step == name)
            .unwrap()
    }

    #[test]
    fn an_estimate_counts_calls_tokens_and_dollars_per_step_with_the_defaults() {
        let checked = check_plan(&plan("claude-sonnet-5"));
        let found = estimate(&checked, &Past::default(), prices());
        let calls: Vec<(&str, u64)> = found
            .steps
            .iter()
            .map(|step| (step.step.as_str(), step.calls))
            .collect();
        assert_eq!(calls, [("draft", 4), ("short", 4), ("judge", 4)]);
        assert_eq!((found.calls, found.priced_calls), (12, 8));

        // Output: 4 calls at 300-3,000 tokens, the high end with one retry in four.
        let draft = step(&found, "draft");
        assert_eq!(
            draft.output_tokens,
            Some(Span {
                low: 1200.0,
                high: 15000.0
            })
        );
        assert!(draft.output_basis.contains("Golem's default"));
        // Dollars are the tokens at Sonnet 5's $2 in and $10 out per million.
        let input = draft.input_tokens.unwrap();
        let usd = draft.usd.unwrap();
        assert!((usd.low - (input.low * 2.0 + 1200.0 * 10.0) / 1e6).abs() < 1e-4);
        assert!((usd.high - (input.high * 2.0 + 15000.0 * 10.0) / 1e6).abs() < 1e-4);
        assert!(
            draft
                .billing
                .starts_with("API list price $2 in, $10 out per million tokens")
        );

        // The custom step quotes the draft's reply once per call, at the draft's output estimate,
        // and the judge reads both arms' drafts.
        let short = step(&found, "short");
        let mut bare = plan("claude-sonnet-5");
        bare["steps"][1]["prompt"] = json!("Shorten this reply: ");
        let without = estimate(&check_plan(&bare), &Past::default(), prices());
        assert_eq!(
            short.input_tokens.unwrap().low - step(&without, "short").input_tokens.unwrap().low,
            4.0 * 300.0
        );
        let judge = step(&found, "judge");
        assert!(judge.input_tokens.unwrap().low > 4.0 * 2.0 * 300.0);
        assert_eq!(
            (judge.usd, judge.billing.as_str()),
            (None, "billed by Devin in ACUs, not estimated")
        );
        assert!(
            found
                .summary
                .starts_with("Estimate, not a quote: 12 model calls, about "),
            "{}",
            found.summary
        );
        assert!(
            found.summary.ends_with(
                " at API list prices for 8 of them; 4 are billed by Devin in ACUs, not \
                 estimated."
            ),
            "{}",
            found.summary
        );
        assert!(
            found
                .assumptions
                .iter()
                .any(|line| line.contains("subscription"))
        );
    }

    #[test]
    fn past_usage_replaces_the_default_output_and_an_unpriced_model_gets_no_dollars() {
        let checked = check_plan(&plan("sonnet"));
        let past = Past(BTreeMap::from([(
            "draft".to_string(),
            (1..=10).map(|n| n * 100).collect(),
        )]));
        let found = estimate(&checked, &past, prices());
        let draft = step(&found, "draft");
        // The 10th and 90th percentile of 100, 200, ..., 1,000 are 200 and 900.
        assert_eq!(
            draft.output_tokens,
            Some(Span {
                low: 800.0,
                high: 4500.0
            })
        );
        assert!(draft.output_basis.contains("10 past draft or custom calls"));
        assert_eq!(draft.usd, None);
        assert_eq!(
            draft.billing,
            "no API price in Golem's catalog for claude:sonnet, so no dollar estimate"
        );
        // Judges have no past calls, so they keep the default.
        assert!(step(&found, "judge").output_basis.contains("default"));
        assert!(found.summary.contains("4 have no price in Golem's catalog"));
    }

    #[test]
    fn cursor_steps_are_billed_by_the_cursor_plan_not_counted_as_unpriced() {
        let mut cursor = plan("claude-sonnet-5");
        cursor["steps"][0]["provider"] = json!("cursor");
        cursor["steps"][0]["model"] = json!("gemini-4-neon");
        let found = estimate(&check_plan(&cursor), &Past::default(), prices());
        let draft = step(&found, "draft");
        assert_eq!(
            (draft.usd, draft.billing.as_str()),
            (None, "billed by your Cursor plan, not estimated")
        );
        assert!(draft.input_tokens.is_some());
        assert!(
            found.summary.ends_with(
                " at API list prices for 4 of them; 4 are billed by Devin in ACUs, not \
                 estimated; 4 are billed by your Cursor plan, not estimated."
            ),
            "{}",
            found.summary
        );
        assert!(
            found
                .assumptions
                .iter()
                .any(|line| line.contains("your Cursor plan"))
        );
    }

    #[test]
    fn a_tool_using_step_counts_calls_but_not_tokens() {
        // `check` needs a sandbox runtime for a tool-using step, so the checked plan's draft is
        // marked as one after the check.
        let mut checked = check_plan(&plan("claude-sonnet-5"));
        checked.plan.steps[0].provider = "devin".into();
        checked.plan.steps[0].tools = true;
        let found = estimate(&checked, &Past::default(), prices());
        let draft = step(&found, "draft");
        assert_eq!(
            (draft.calls, draft.input_tokens, draft.usd),
            (4, None, None)
        );
        assert!(draft.billing.starts_with("uses tools"));
    }

    #[test]
    fn a_resume_estimates_only_the_calls_that_have_not_succeeded() {
        let checked = check_plan(&plan("claude-sonnet-5"));
        let found = estimate(&checked, &Past::default(), prices());
        let left = remaining(&found, &BTreeMap::from([("draft".to_string(), 3)]));
        let (before, after) = (step(&found, "draft"), step(&left, "draft"));
        assert_eq!(after.calls, 1);
        assert_eq!(
            after.output_tokens.unwrap().low,
            before.output_tokens.unwrap().low / 4.0
        );
        assert_eq!(step(&left, "judge").calls, 4);
        assert_eq!(left.calls, 9);
        assert!(
            left.summary
                .starts_with("Estimate, not a quote: 9 model calls")
        );
    }

    #[test]
    fn the_actual_sums_what_reporting_calls_spent_by_step() {
        let steps = ["draft".to_string(), "judge".to_string()];
        let usage = |output: u64, cost: f64| {
            json!({"answer": {}, "usage": {"input_tokens": 10, "cache_read_input_tokens": 90,
                                           "output_tokens": output, "cost_usd": cost}})
        };
        let calls = vec![
            ("draft".to_string(), usage(400, 0.01)),
            ("draft".to_string(), usage(600, 0.02)),
            ("judge".to_string(), json!({"answer": {}})),
            ("judge".to_string(), json!({"error": "boom"})),
        ];
        let found = actual(&steps, &calls, true);
        assert_eq!(
            (
                found.calls,
                found.reported,
                found.input_tokens,
                found.output_tokens
            ),
            (4, 2, 200, 1000)
        );
        assert_eq!(found.usd, Some(0.03));
        assert_eq!(found.steps[1].usd, None);
        assert_eq!(
            found.summary,
            "Actual so far: $0.03 (Claude Code's figure at API prices) and 1.2k tokens for the \
             2 of 4 finished calls that reported usage; only Claude reports it to Golem."
        );
        let none = actual(&steps, &calls[2..], false);
        assert_eq!(
            none.summary,
            "Actual: none of the 2 finished calls reported usage; only Claude reports it to \
             Golem."
        );
    }

    #[test]
    fn estimates_and_actuals_match_the_page_types() {
        use crate::page_types::{ExperimentCostActualResponse, ExperimentCostEstimateResponse};
        let checked = check_plan(&plan("claude-sonnet-5"));
        let found = estimate(&checked, &Past::default(), prices());
        serde_json::from_value::<ExperimentCostEstimateResponse>(json!(found)).unwrap();
        let calls = vec![("draft".to_string(), json!({"usage": {"output_tokens": 3}}))];
        let spent = actual(&["draft".to_string()], &calls, false);
        serde_json::from_value::<ExperimentCostActualResponse>(json!(spent)).unwrap();
    }

    #[test]
    fn usage_adds_counts_and_dollars_across_tries() {
        let mut total = Map::new();
        let one = json!({"output_tokens": 5, "cost_usd": 0.25});
        add_usage(&mut total, one.as_object().unwrap());
        add_usage(&mut total, one.as_object().unwrap());
        assert_eq!(
            Value::Object(total),
            json!({"output_tokens": 10, "cost_usd": 0.5})
        );
    }
}
