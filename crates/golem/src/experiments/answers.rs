//! The result as one answer per question: an `experiment` view whose title is the verdict and
//! whose views are Ditto sections, each a question folded to its one-line answer. "What we tested"
//! comes first, open on the first visit and folded after; then the questions whose data the
//! experiment has, in this order: which step or arm leads, how each gets rung pairs tied or in the
//! wrong order (against a known order) or item by item against the base arm, whether the ranked
//! steps agree with each other (two or more scored steps), which items to read, and how long each
//! takes (when calls recorded their time). Sections without data are left out, so a single judge
//! has no agreement section. Every number comes from the same scores as the leaderboard: the
//! ranked steps' scores per item and arm (`Study::scores`, from the calls) or the judged rows.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::compare::{AGREE_WITHIN, RESAMPLES, Ranked, StepScores, Study};
use super::plan::Plan;
use super::views::{
    LABEL_CHARS, LEVELS, SUMMARY_CHARS, VERSION, clip, count_of, entry, family, listed, nouns,
    text, thousands,
};

/// The view's ID among the result's views.
pub const ID: &str = "golem-answer";
/// Two scores of one draft at least this far apart split it, as 3 and 4.5 do.
const SPLIT: f64 = 1.5;
/// How many split drafts or moved items the items section lists; it counts the rest.
const ITEMS_SHOWN: usize = 8;
/// The longest prompt "What we tested" quotes.
const PROMPT_CHARS: usize = 300;
/// Leeway for scores that are means of several judges' scores.
const SAME: f64 = 1e-9;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// What the sections read beyond the ranking.
pub struct Run<'a> {
    /// The plan as compared, or none for a saved plan that no longer parses.
    pub plan: Option<&'a Plan>,
    /// The stored result: the base arm, the judged rows, and the call counts.
    pub result: &'a Value,
    /// Every recorded call (`calls_detail`): its step, item, arm, status, and duration.
    pub calls: &'a [Value],
    /// The first and last item's `at`, when the dataset folder still has them.
    pub dates: Option<(String, String)>,
}

/// The answer view, or none when the result has no scores to answer from: a step study whose
/// calls left no score, or an arm comparison with no judged row.
pub fn answer(ranked: &Ranked, run: &Run) -> Option<Value> {
    let view = match &ranked.study {
        Some(study) => steps(ranked, study, run)?,
        None => arms(ranked, run)?,
    };
    Some(entry(ID, view))
}

// ---- Words ----

/// "83%"
fn pct(value: f64) -> String {
    format!("{}%", (value * 100.0).round())
}

/// A score as text: whole numbers bare, else one decimal, as 4.67 reads "4.7".
fn score(value: f64) -> String {
    if (value - value.round()).abs() < SAME {
        format!("{}", value.round())
    } else {
        format!("{value:.1}")
    }
}

/// "3–5", or "3" when every value is the same.
fn span(values: &[String]) -> String {
    match (values.first(), values.last()) {
        (Some(lo), Some(hi)) if lo != hi => format!("{lo}–{hi}"),
        (Some(one), _) => one.clone(),
        _ => String::new(),
    }
}

/// The span of whole numbers, low to high.
fn count_span(mut values: Vec<usize>) -> String {
    values.sort_unstable();
    span(&values.iter().map(ToString::to_string).collect::<Vec<_>>())
}

/// "Nov 3" from an ISO time.
fn day(at: &str) -> Option<String> {
    let month: usize = at.get(5..7)?.parse().ok()?;
    let date: u32 = at.get(8..10)?.parse().ok()?;
    Some(format!("{} {date}", MONTHS.get(month.checked_sub(1)?)?))
}

/// The names when there are at most 3, else "8 others", so a 20-judge study's line stays short.
fn few(names: &[&str]) -> String {
    if names.len() > 3 {
        format!("{} others", names.len())
    } else {
        listed(names)
    }
}

fn is_are(n: usize) -> &'static str {
    if n == 1 { "is" } else { "are" }
}

fn line(term: &str, words: impl Into<String>) -> Value {
    json!({"term": term, "words": words.into()})
}

fn note(words: impl Into<String>) -> Value {
    json!({"words": words.into()})
}

/// One folded question; `open` is "first_visit" for "What we tested", else open.
fn section(
    id: &str,
    question: &str,
    answer: &str,
    terms: Vec<Value>,
    views: Vec<Value>,
    how: Vec<Value>,
) -> Value {
    let mut data = json!({"id": id, "terms": terms, "views": views, "how_to_read": how});
    if id == "tested" {
        data["open"] = json!("first_visit");
    }
    json!({"kind": "section", "title": clip(question, 200), "summary": clip(answer, SUMMARY_CHARS),
           "data": data})
}

/// A step's thinking level: the effort its calls recorded passing the CLI (Claude's and Codex's),
/// else its model ID's suffix (Devin's and Cursor's), else "—", as for a Claude or Codex step
/// from before calls recorded their effort.
fn thinking(step: &StepScores) -> &str {
    step.effort
        .as_deref()
        .unwrap_or_else(|| family(&step.model).map_or("—", |(_, level)| LEVELS[level]))
}

/// The ranked steps' prompt when every one shares it, on one line and clipped.
fn shared_prompt(plan: Option<&Plan>, ids: &[&str]) -> Option<String> {
    let plan = plan?;
    let prompts: Vec<&str> = ids
        .iter()
        .filter_map(|id| plan.steps.iter().find(|step| step.name == *id))
        .filter_map(|step| step.prompt.as_deref())
        .collect();
    let first = *prompts.first()?;
    (prompts.len() == ids.len() && prompts.iter().all(|p| *p == first)).then(|| {
        clip(
            &first.split_whitespace().collect::<Vec<_>>().join(" "),
            PROMPT_CHARS,
        )
    })
}

/// "Data — 40 items from your review comments, Nov 3 – Dec 2."
fn data_line(items: usize, run: &Run) -> Value {
    let dates = run
        .dates
        .as_ref()
        .and_then(|(first, last)| Some((day(first)?, day(last)?)))
        .map_or(String::new(), |(first, last)| {
            if first == last {
                format!(", {first}")
            } else {
                format!(", {first} – {last}")
            }
        });
    let items = format!("{items} {}", nouns("item", items));
    match run.plan.and_then(|plan| plan.data_source.as_deref()) {
        Some(source) => line("Data", format!("{items} from {source}{dates}.")),
        None => line(
            "Data",
            format!("{items}{dates}; where they came from is not recorded."),
        ),
    }
}

/// One line per arm with how it was made, or one line naming them when the plan records none.
fn arm_lines(arms: &[String], run: &Run, what: &str) -> Vec<Value> {
    let described = |arm: &str| {
        run.plan
            .and_then(|plan| plan.arms.iter().find(|a| a.id == arm))
            .and_then(|a| a.description.clone())
    };
    if arms.iter().all(|arm| described(arm).is_none()) {
        let names: Vec<&str> = arms.iter().map(String::as_str).collect();
        return vec![line(
            what,
            format!("{}; how each was made is not recorded.", listed(&names)),
        )];
    }
    arms.iter()
        .map(|arm| line(arm, described(arm).unwrap_or_else(|| "not recorded".into())))
        .collect()
}

/// "Calls — 980 of 1,000 succeeded; 20 failed, so gemini covers 36 of 40 items."
fn calls_line(run: &Run, short: &[(String, usize)], items: usize) -> Value {
    let calls = &run.result["calls"];
    let total = calls["total"].as_u64().unwrap_or(0) as usize;
    let succeeded = calls["succeeded"].as_u64().unwrap_or(0) as usize;
    let mut words = format!("{} of {} succeeded", thousands(succeeded), thousands(total));
    if total > succeeded {
        words.push_str(&format!("; {} failed", thousands(total - succeeded)));
        if !short.is_empty() {
            let covers: Vec<String> = short
                .iter()
                .map(|(label, n)| format!("{label} covers {n} of {items} items"))
                .collect();
            let covers: Vec<&str> = covers.iter().map(String::as_str).collect();
            words.push_str(&format!(", so {}", listed(&covers)));
        }
    }
    words.push('.');
    line("Calls", words)
}

fn calls_summary(run: &Run) -> String {
    let calls = &run.result["calls"];
    format!(
        "{} of {} calls",
        thousands(calls["succeeded"].as_u64().unwrap_or(0) as usize),
        thousands(calls["total"].as_u64().unwrap_or(0) as usize)
    )
}

// ---- A step study ----

/// How a step leads on the metric, as a verb phrase: "orders the drafts".
fn verb(metric: &str, reference: &str) -> String {
    match metric {
        "pairwise_order" | "exact_order" => "orders the drafts".into(),
        "separation" => "separates the rungs".into(),
        _ => format!("matches {reference}"),
    }
}

/// A value of the metric in words: shares as percents.
fn value_words(metric: &Value, value: f64) -> String {
    if metric["unit"] == "share" {
        pct(value)
    } else {
        format!("{value:.2}")
    }
}

/// One rung pair a step scored, for a definition's example.
struct Example {
    item: String,
    better: String,
    worse: String,
    x: f64,
    y: f64,
}

impl Example {
    /// "pr61235-r1: verbatim 5, partial 3"
    fn words(&self) -> String {
        format!(
            "{}: {} {}, {} {}",
            self.item,
            self.better,
            score(self.x),
            self.worse,
            score(self.y)
        )
    }
}

/// One step's rung pairs right, tied, and wrong, with the first of each as an example.
#[derive(Default)]
struct Outcomes {
    right: usize,
    tied: usize,
    wrong: usize,
    examples: [Option<Example>; 3],
}

type Grid = BTreeMap<String, BTreeMap<String, f64>>;

/// Every rung pair of every item a step scored both drafts of, against the known order; items in
/// `skip` give no example.
fn outcomes(grid: &Grid, order: &[Vec<String>], skip: &[&str]) -> Outcomes {
    let mut found = Outcomes::default();
    for (item, by_arm) in grid {
        for (rung, upper) in order.iter().enumerate() {
            for lower in &order[rung + 1..] {
                for (better, worse) in upper.iter().flat_map(|a| lower.iter().map(move |b| (a, b)))
                {
                    let (Some(&x), Some(&y)) = (by_arm.get(better), by_arm.get(worse)) else {
                        continue;
                    };
                    let kind = if x > y + SAME {
                        found.right += 1;
                        0
                    } else if (x - y).abs() <= SAME {
                        found.tied += 1;
                        1
                    } else {
                        found.wrong += 1;
                        2
                    };
                    if found.examples[kind].is_none() && !skip.contains(&item.as_str()) {
                        found.examples[kind] = Some(Example {
                            item: item.clone(),
                            better: better.clone(),
                            worse: worse.clone(),
                            x,
                            y,
                        });
                    }
                }
            }
        }
    }
    found
}

fn steps(ranked: &Ranked, study: &Study, run: &Run) -> Option<Value> {
    let board = &ranked.leaderboard;
    let metric = &board["metric"];
    let metric_id = text(&metric["id"]);
    let rows: Vec<&Value> = board["rows"]
        .as_array()?
        .iter()
        .filter(|row| row["value"].is_number())
        .collect();
    let scored: Vec<_> = study.scores.iter().filter(|s| !s.grid.is_empty()).collect();
    if rows.is_empty() || scored.is_empty() {
        return None;
    }
    let noun = study.noun;
    let reference = text(&board["reference"]["label"]);
    let label = |row: &Value| clip(text(&row["label"]), LABEL_CHARS);
    let tone_of = |row: &Value| text(&row["by_metric"][metric_id]["tone"]).to_string();
    let leader = rows[0];
    let within: Vec<String> = rows[1..]
        .iter()
        .filter(|row| tone_of(row) != "worse")
        .map(|row| label(row))
        .collect();
    let within_refs: Vec<&str> = within.iter().map(String::as_str).collect();
    let behind = rows.len() - 1 - within.len();
    let verb = verb(metric_id, reference);
    let lead_value = value_words(metric, leader["value"].as_f64().unwrap_or(0.0));
    let title = if rows.len() == 1 {
        format!("{} {verb} at {lead_value}", label(leader))
    } else if tone_of(leader) == "better" {
        format!("{} {verb} best, beyond noise", label(leader))
    } else if behind == 0 {
        format!("No {noun} {verb} clearly better than the others")
    } else {
        format!(
            "{} {verb} best; {} {} within noise",
            label(leader),
            few(&within_refs),
            is_are(within.len())
        )
    };
    let items: usize = study
        .scores
        .iter()
        .flat_map(|s| s.grid.keys())
        .collect::<std::collections::HashSet<_>>()
        .len();
    let arms: Vec<String> = match &study.order {
        Some(order) => order.iter().flatten().cloned().collect(),
        None => run
            .plan
            .map(|plan| plan.arms.iter().map(|a| a.id.clone()).collect())
            .unwrap_or_default(),
    };
    // Items with a best-rung draft every step scored in the lowest quarter of the scale: likely a
    // broken draft, not a judge's mistake.
    let broken: Vec<String> = study.order.as_ref().map_or(Vec::new(), |order| {
        let all: Vec<f64> = scored
            .iter()
            .flat_map(|s| s.grid.values().flat_map(|a| a.values().copied()))
            .collect();
        let lo = all.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = all.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let cut = lo + (hi - lo) / 4.0;
        let mut items: Vec<&String> = scored.iter().flat_map(|s| s.grid.keys()).collect();
        items.sort();
        items.dedup();
        items
            .into_iter()
            .filter(|item| {
                // A draft of the best rung that every step scored low.
                order[0].iter().any(|arm| {
                    let top: Vec<f64> = scored
                        .iter()
                        .filter_map(|s| s.grid.get(*item)?.get(arm).copied())
                        .collect();
                    hi > lo && !top.is_empty() && top.iter().all(|v| *v <= cut + SAME)
                })
            })
            .cloned()
            .collect()
    });
    let broken_refs: Vec<&str> = broken.iter().map(String::as_str).collect();
    let mut sections = vec![tested_steps(study, run, &arms, items, metric, noun)];
    sections.push(order_section(
        board,
        &rows,
        study,
        noun,
        metric,
        &title,
        &broken_refs,
    ));
    if let Some(order) = &study.order {
        sections.extend(mistakes_section(study, order, noun, &broken_refs));
    }
    sections.extend(agreement_section(study, noun));
    sections.extend(items_section(study, &arms, noun, &broken));
    sections.extend(time_section(study, noun));
    let question = run
        .plan
        .map(|plan| plan.question.clone())
        .unwrap_or_else(|| text(&run.result["question"]).to_string());
    Some(json!({
        "ditto_view": VERSION, "kind": "experiment", "title": clip(&title, 200),
        "summary": clip(if question.is_empty() { &title } else { &question }, SUMMARY_CHARS),
        "data": {"question": clip(&question, 1000),
                 "compared": format!("{} {}, by {}", rows.len(), nouns(noun, rows.len()), text(&metric["label"])),
                 "views": sections},
    }))
}

fn tested_steps(
    study: &Study,
    run: &Run,
    arms: &[String],
    items: usize,
    metric: &Value,
    noun: &str,
) -> Value {
    let k = study.scores.len();
    let summary = format!(
        "{items} {} · {} drafts each · {k} {} · {}",
        nouns("item", items),
        arms.len(),
        nouns(noun, k),
        calls_summary(run)
    );
    let mut terms = vec![data_line(items, run)];
    terms.extend(arm_lines(arms, run, "Drafts"));
    match &study.order {
        Some(order) => {
            let rungs: Vec<String> = order.iter().map(|tie| tie.join(" = ")).collect();
            terms.push(line("Right order", rungs.join(" > ")));
        }
        None => terms.push(line(
            "Compared with",
            text(&json!(study_reference(run))).to_string(),
        )),
    }
    let ids: Vec<&str> = study.scores.iter().map(|s| s.id.as_str()).collect();
    if let Some(prompt) = shared_prompt(run.plan, &ids) {
        terms.push(line("Asked", format!("each {noun}: \"{prompt}\"")));
    }
    let short: Vec<(String, usize)> = study
        .scores
        .iter()
        .filter(|s| s.grid.len() < items)
        .map(|s| (s.label.clone(), s.grid.len()))
        .collect();
    terms.push(calls_line(run, &short, items));
    terms.push(line(
        "Best",
        match text(&metric["id"]) {
            "pairwise_order" => {
                format!("the {noun} that most often scores the better of two drafts higher.")
            }
            _ => format!("the {noun} with the best {}.", text(&metric["label"])),
        },
    ));
    let panels = study.scores.iter().any(|s| s.judges > 1);
    let mut columns = vec![json!({"label": "Judge"}), json!({"label": "Thinking"})];
    if panels {
        columns.push(json!({"label": "Calls per score"}));
    }
    if noun != "judge" {
        columns[0] = json!({"label": "Step"});
    }
    let table_rows: Vec<Value> = study
        .scores
        .iter()
        .map(|s| {
            let mut row = vec![json!(clip(&s.label, LABEL_CHARS)), json!(thinking(s))];
            if panels {
                row.push(json!(s.judges));
            }
            json!(row)
        })
        .collect();
    let table = json!({"kind": "table", "title": format!("The {}", nouns(noun, 2)),
        "summary": format!("{k} {}, with each one's thinking level.", nouns(noun, k)),
        "data": {"columns": columns, "rows": table_rows}});
    section(
        "tested",
        "What we tested",
        &summary,
        terms,
        vec![table],
        Vec::new(),
    )
}

/// What the steps are held against, in words, from the plan.
fn study_reference(run: &Run) -> String {
    run.plan
        .map_or(String::new(), |plan| match plan.comparison().against {
            super::plan::Against::Labels { field } => {
                format!("the labels in each item's answer ({field})")
            }
            super::plan::Against::Step { step } => format!("step {step}'s scores"),
            super::plan::Against::KnownOrder { .. } => "the known order".into(),
            super::plan::Against::BaseArm {} => "the base arm".into(),
        })
}

fn order_section(
    board: &Value,
    rows: &[&Value],
    study: &Study,
    noun: &str,
    metric: &Value,
    verdict: &str,
    broken: &[&str],
) -> Value {
    let metric_id = text(&metric["id"]);
    let reference = text(&board["reference"]["label"]);
    let tone_of = |row: &Value| text(&row["by_metric"][metric_id]["tone"]).to_string();
    let label = |row: &Value| clip(text(&row["label"]), LABEL_CHARS);
    let value = |row: &Value| value_words(metric, row["value"].as_f64().unwrap_or(0.0));
    let question = match metric_id {
        "pairwise_order" | "exact_order" => {
            format!("Which {noun} puts the drafts in the right order?")
        }
        "separation" => format!("Which {noun} separates the rungs most?"),
        _ => format!("Which {noun} matches {reference} best?"),
    };
    let leader = rows[0];
    let within: Vec<String> = rows[1..]
        .iter()
        .filter(|r| tone_of(r) != "worse")
        .map(|r| label(r))
        .collect();
    let within_refs: Vec<&str> = within.iter().map(String::as_str).collect();
    let behind = rows.len() - 1 - within.len();
    let answer = if rows.len() == 1 {
        format!("{verdict}.")
    } else if tone_of(leader) == "better" {
        format!(
            "{} leads at {}, clear of the other {}.",
            label(leader),
            value(leader),
            rows.len() - 1
        )
    } else if behind == 0 {
        let mut values: Vec<f64> = rows.iter().filter_map(|r| r["value"].as_f64()).collect();
        values.sort_by(f64::total_cmp);
        let share = metric["unit"] == "share";
        let words: Vec<String> = values
            .iter()
            .map(|v| {
                if share {
                    format!("{}", (v * 100.0).round())
                } else {
                    format!("{v:.2}")
                }
            })
            .collect();
        format!(
            "No clear winner: all {} at {}{}; their ranges overlap.",
            rows.len(),
            span(&words),
            if share { "%" } else { "" }
        )
    } else {
        format!(
            "{} leads at {}; {} {} within noise, and {behind} {}.",
            label(leader),
            value(leader),
            few(&within_refs),
            is_are(within.len()),
            if behind == 1 { "trails" } else { "trail" }
        )
    };
    let view_rows: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let measured = &row["by_metric"][metric_id];
            let mut out = json!({"id": row["id"], "label": label(row), "value": row["value"],
                                 "rank_range": measured["rank_range"]});
            if let Some([lo, hi]) = measured["interval"].as_array().map(Vec::as_slice) {
                out["lo"] = lo.clone();
                out["hi"] = hi.clone();
            }
            if let Some(count) = count_of(metric_id, row, measured) {
                out["count"] = json!(count);
            }
            if rows.len() > 1 && index == 0 {
                out["tone"] = json!("good");
                out["words"] = json!(if tone_of(row) == "better" {
                    "first, clear of the rest"
                } else {
                    "first, within noise"
                });
            } else if tone_of(row) == "worse" {
                out["tone"] = json!("bad");
                out["words"] = json!("behind the first");
            }
            out
        })
        .collect();
    let items = rows
        .iter()
        .filter_map(|r| r["n"].as_u64())
        .max()
        .unwrap_or(0);
    let view = json!({"kind": "ranking", "title": clip(&format!("{} per {noun}", capitalized(text(&metric["label"]))), 200),
        "summary": clip(&answer, SUMMARY_CHARS),
        "metric": {"label": metric["label"], "unit": metric["unit"], "better": metric["better"],
                   "interval": {"level": 0.95, "method": format!("resampling the {items} items")}},
        "data": {"rows": view_rows}});
    let mut terms = Vec::new();
    if let (Some(order), "pairwise_order") = (&study.order, metric_id) {
        let per_item: usize = order
            .iter()
            .enumerate()
            .map(|(i, upper)| upper.len() * order[i + 1..].iter().map(Vec::len).sum::<usize>())
            .sum();
        terms.push(line(
            "pair",
            format!("two drafts of one item, one better than the other; {per_item} per item."),
        ));
        let example = example_step(study).and_then(|s| {
            outcomes(&s.grid, order, broken).examples[0]
                .take()
                .map(|e| (s.label.clone(), e))
        });
        terms.push(line(
            "right order",
            match example {
                Some((who, e)) => format!(
                    "the better draft scored higher, e.g. {who} on {}.",
                    e.words()
                ),
                None => "the better draft scored higher.".into(),
            },
        ));
    }
    let rank = rank_words(&leader["by_metric"][metric_id]["rank_range"], rows.len());
    let how = vec![
        line("dot", format!("a {noun}'s {}.", text(&metric["label"]))),
        line(
            "line",
            format!(
                "its 95% range: the value recounted on {} resamples of the {items} items.",
                thousands(RESAMPLES)
            ),
        ),
        line(
            &rank.0,
            format!("the ranks it could hold given that noise; {}.", rank.1),
        ),
    ];
    section("order", &question, &answer, terms, vec![view], how)
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The first step that scores with one call, so examples are whole numbers; else the first.
fn example_step(study: &Study) -> Option<&super::compare::StepScores> {
    study
        .scores
        .iter()
        .find(|s| s.judges == 1 && !s.grid.is_empty())
        .or_else(|| study.scores.iter().find(|s| !s.grid.is_empty()))
}

/// The leader's rank range as the rank term and its meaning: ("rank 1–4", "1–4 means anywhere
/// from first to last").
fn rank_words(range: &Value, rows: usize) -> (String, String) {
    const ORDINALS: [&str; 10] = [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
        "tenth",
    ];
    let ordinal = |n: u64| {
        if n as usize == rows && n > 1 {
            "last".to_string()
        } else {
            ORDINALS
                .get(n as usize - 1)
                .map_or(format!("{n}th"), ToString::to_string)
        }
    };
    match range.as_array().map(Vec::as_slice) {
        Some([lo, hi]) if lo != hi => {
            let (lo, hi) = (lo.as_u64().unwrap_or(1), hi.as_u64().unwrap_or(1));
            (
                format!("rank {lo}–{hi}"),
                format!(
                    "{lo}–{hi} means anywhere from {} to {}",
                    ordinal(lo).replace("last", "first"),
                    ordinal(hi)
                ),
            )
        }
        Some([one, _]) => {
            let one = one.as_u64().unwrap_or(1);
            (
                format!("rank {one}"),
                format!(
                    "{one} means {} beyond noise",
                    ORDINALS.get(one as usize - 1).unwrap_or(&"placed")
                ),
            )
        }
        _ => ("rank".into(), "the ranks it could hold".into()),
    }
}

fn mistakes_section(
    study: &Study,
    order: &[Vec<String>],
    noun: &str,
    broken: &[&str],
) -> Option<Value> {
    let found: Vec<(&super::compare::StepScores, Outcomes)> = study
        .scores
        .iter()
        .filter(|s| !s.grid.is_empty())
        .map(|s| (s, outcomes(&s.grid, order, broken)))
        .collect();
    if found.iter().all(|(_, o)| o.right + o.tied + o.wrong == 0) {
        return None;
    }
    let most = found.iter().map(|(_, o)| o.wrong).max().unwrap_or(0);
    let worst = found
        .iter()
        .max_by_key(|(_, o)| o.wrong)
        .map(|(s, o)| (clip(&s.label, LABEL_CHARS), o.wrong))?;
    let others: Vec<usize> = found
        .iter()
        .filter(|(s, _)| clip(&s.label, LABEL_CHARS) != worst.0)
        .map(|(_, o)| o.wrong)
        .collect();
    let answer = if others.is_empty() {
        let o = &found[0].1;
        format!(
            "{} puts {} of {} pairs in the wrong order and ties {}.",
            worst.0,
            o.wrong,
            o.right + o.tied + o.wrong,
            o.tied
        )
    } else {
        format!(
            "{} puts {} {} in the wrong order; the others {}.",
            worst.0,
            worst.1,
            if worst.1 == 1 { "pair" } else { "pairs" },
            count_span(others)
        )
    };
    let example = example_step(study).map(|s| outcomes(&s.grid, order, broken));
    let mut terms = Vec::new();
    if let Some(mut e) = example {
        terms.push(line(
            "tied",
            match e.examples[1].take() {
                Some(x) => format!("same score, e.g. {}.", x.words()),
                None => "same score.".into(),
            },
        ));
        terms.push(line(
            "wrong order",
            match e.examples[2].take() {
                Some(x) => format!("the worse draft scored higher, e.g. {}.", x.words()),
                None => "the worse draft scored higher.".into(),
            },
        ));
    }
    let rows: Vec<Value> = found
        .iter()
        .map(|(s, o)| {
            let mut row = json!({"id": s.id, "label": clip(&s.label, LABEL_CHARS),
                                 "counts": {"right": o.right, "tied": o.tied, "wrong": o.wrong}});
            if found.len() > 1 && o.wrong == most && most > 0 {
                row["words"] = json!("the most wrong order");
            }
            row
        })
        .collect();
    let view = json!({"kind": "outcomes", "title": format!("Each {noun}'s pairs, by outcome"), "summary": clip(&answer, SUMMARY_CHARS),
        "data": {"unit": "pairs", "outcomes": [{"id": "right", "label": "right order"}, {"id": "tied", "label": "tied"},
                                               {"id": "wrong", "label": "wrong order", "tone": "bad"}], "rows": rows}});
    let who = example_step(study).map_or(String::new(), |s| s.label.clone());
    let how = vec![note(format!(
        "Each bar is all of a {noun}'s pairs, left to right: right order, tied, then wrong order in red. The examples are {who}'s scores."
    ))];
    Some(section(
        "mistakes",
        &format!("How does each {noun} get pairs tied or in the wrong order?"),
        &answer,
        terms,
        vec![view],
        how,
    ))
}

fn agreement_section(study: &Study, noun: &str) -> Option<Value> {
    let agreement = study.agreement.as_ref()?;
    // In leaderboard order, so each step keeps its number from the other sections.
    let order: Vec<(usize, &super::compare::StepScores)> = study
        .scores
        .iter()
        .filter_map(|s| {
            agreement
                .ids
                .iter()
                .position(|id| *id == s.id)
                .map(|at| (at, s))
        })
        .collect();
    if order.len() < 2 {
        return None;
    }
    let label = |s: &super::compare::StepScores| clip(&s.label, LABEL_CHARS);
    let cell = |a: usize, b: usize| agreement.cells[order[a].0][order[b].0];
    let agree = |c: &super::compare::PairAgreement| (c.within * c.n as f64).round() as usize;
    let mut pairs: Vec<(usize, usize, super::compare::PairAgreement)> = Vec::new();
    for a in 0..order.len() {
        for b in 0..a {
            if let Some(c) = cell(a, b) {
                pairs.push((a, b, c));
            }
        }
    }
    let best = pairs
        .iter()
        .max_by(|x, y| x.2.within.total_cmp(&y.2.within))?;
    let answer = if order.len() == 2 {
        format!(
            "{} and {} agree on {} of {} scores.",
            label(order[0].1),
            label(order[1].1),
            agree(&best.2),
            best.2.n
        )
    } else {
        let mean = |i: usize| {
            let own: Vec<f64> = pairs
                .iter()
                .filter(|p| p.0 == i || p.1 == i)
                .map(|p| p.2.within)
                .collect();
            own.iter().sum::<f64>() / own.len().max(1) as f64
        };
        let odd = (0..order.len())
            .min_by(|x, y| mean(*x).total_cmp(&mean(*y)))
            .unwrap_or(0);
        format!(
            "{} and {} agree most ({} of {}); {} differs most from the rest.",
            label(order[best.1].1),
            label(order[best.0].1),
            agree(&best.2),
            best.2.n,
            label(order[odd].1)
        )
    };
    let names: Vec<String> = order.iter().map(|(_, s)| label(s)).collect();
    let cells: Vec<Vec<Value>> = (0..order.len())
        .map(|a| {
            (0..order.len())
                .map(|b| match cell(a, b) {
                    Some(c) if a != b => json!({"value": (c.within * 1000.0).round() / 1000.0, "n": c.n, "count": agree(&c).to_string()}),
                    _ => Value::Null,
                })
                .collect()
        })
        .collect();
    let most = pairs.iter().map(|p| p.2.n).max().unwrap_or(0);
    let view = json!({"kind": "heatmap", "title": format!("Scores each pair of {} gave within {AGREE_WITHIN}", nouns(noun, 2)),
        "summary": clip(&answer, SUMMARY_CHARS),
        "metric": {"label": format!("share within {AGREE_WITHIN}"), "better": "higher", "min": 0, "max": 1, "decimals": 2},
        "data": {"mode": "matrix", "symmetric": true, "numbered": true, "row_label": capitalized(noun),
                 "cell_label": format!("scores the two {} gave within {AGREE_WITHIN}, of the {most} both gave", nouns(noun, 2)),
                 "rows": names, "columns": names, "cells": cells}});
    let terms = vec![line(
        &format!("within {AGREE_WITHIN}"),
        "scores differ by half a point or less: 4 and 4.5 agree, 4 and 5 don't.",
    )];
    let how = vec![note(format!(
        "Each cell counts the drafts two {} both scored within {AGREE_WITHIN}, of the {most} both scored (fewer where a call failed). Columns are the rows' numbers; stronger color agrees more.",
        nouns(noun, 2)
    ))];
    Some(section(
        "agree",
        &format!("Do the {} agree with each other?", nouns(noun, 2)),
        &answer,
        terms,
        vec![view],
        how,
    ))
}

fn items_section(study: &Study, arms: &[String], noun: &str, broken: &[String]) -> Option<Value> {
    let scored: Vec<&super::compare::StepScores> =
        study.scores.iter().filter(|s| !s.grid.is_empty()).collect();
    if scored.len() < 2 && broken.is_empty() {
        return None;
    }
    let mut items: Vec<&String> = scored.iter().flat_map(|s| s.grid.keys()).collect();
    items.sort();
    items.dedup();
    let mut splits: Vec<(f64, Value)> = Vec::new();
    for item in items {
        for arm in arms {
            let values: Vec<(&str, f64)> = scored
                .iter()
                .filter_map(|s| Some((s.id.as_str(), *s.grid.get(item)?.get(arm)?)))
                .collect();
            if values.len() < 2 {
                continue;
            }
            let mut sorted: Vec<f64> = values.iter().map(|(_, v)| *v).collect();
            sorted.sort_by(f64::total_cmp);
            let spread = sorted[sorted.len() - 1] - sorted[0];
            if spread + SAME < SPLIT {
                continue;
            }
            let median = sorted[sorted.len() / 2];
            let emphasis: Vec<&str> = values
                .iter()
                .filter(|(_, v)| (v - median).abs() + SAME >= SPLIT)
                .map(|(id, _)| *id)
                .collect();
            let by_step: serde_json::Map<String, Value> = values
                .iter()
                .map(|(id, v)| ((*id).to_string(), json!(v)))
                .collect();
            splits.push((
                spread,
                json!({"id": format!("{item}:{arm}"), "label": item, "detail": arm,
                                        "values": by_step, "emphasis": emphasis}),
            ));
        }
    }
    splits.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| text(&a.1["id"]).cmp(text(&b.1["id"])))
    });
    let total = splits.len();
    let drafts = format!(
        "{total} {} the {} split on",
        if total == 1 { "draft" } else { "drafts" },
        nouns(noun, 2)
    );
    let answer = match (broken.len(), total) {
        (0, 0) => format!(
            "No item stands out: no draft splits the {} by {SPLIT} points or more.",
            nouns(noun, 2)
        ),
        (0, _) => format!("{}.", capitalized(&drafts)),
        (b, _) => format!("{b} broken {} to fix, and {drafts}.", nouns("item", b)),
    };
    let columns: Vec<Value> = scored
        .iter()
        .enumerate()
        .map(|(i, s)| json!({"id": s.id, "label": clip(&s.label, LABEL_CHARS), "short": (i + 1).to_string()}))
        .collect();
    let flagged: Vec<Value> = broken
        .iter()
        .map(|item| json!({"id": item, "label": item, "reason": format!("Fix: every {noun} scored a best-rung draft low")}))
        .collect();
    let mut data = json!({"row_label": "Split draft", "columns": columns,
        "rows": splits.into_iter().take(ITEMS_SHOWN).map(|(_, row)| row).collect::<Vec<_>>(),
        "emphasis_label": format!("the score {SPLIT} or more from the {}' median", nouns(noun, 2)), "flagged": flagged});
    if total > ITEMS_SHOWN {
        data["more"] = json!(total - ITEMS_SHOWN);
    }
    let view = json!({"kind": "items", "title": format!("Drafts the {} split on", nouns(noun, 2)), "summary": clip(&answer, SUMMARY_CHARS), "data": data});
    let mut terms = Vec::new();
    if !broken.is_empty() {
        terms.push(line("broken item", format!("every {noun} scored a draft of the best rung in the lowest quarter of the scale, so the draft is probably bad, not the {}.", nouns(noun, 2))));
    }
    let how = vec![
        line(
            "split draft",
            format!(
                "the {}' scores for one draft differ by {SPLIT} points or more.",
                nouns(noun, 2)
            ),
        ),
        note(
            "Columns are the numbers the key above the table gives; bold is the score far from the others.",
        ),
    ];
    Some(section(
        "items",
        "Which items should you read?",
        &answer,
        terms,
        vec![view],
        how,
    ))
}

fn time_section(study: &Study, noun: &str) -> Option<Value> {
    let timed: Vec<(&super::compare::StepCost, f64)> = study
        .costs
        .iter()
        .filter_map(|c| Some((c, c.seconds_per_item?)))
        .collect();
    if timed.len() < 2 {
        return None;
    }
    let fastest = timed.iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
    let mut others: Vec<f64> = timed
        .iter()
        .filter(|t| t.0.id != fastest.0.id)
        .map(|t| t.1)
        .collect();
    others.sort_by(f64::total_cmp);
    let words: Vec<String> = others.iter().map(|s| format!("{}", s.round())).collect();
    let answer = format!(
        "{} is fastest at {} s per item; the others {} s.",
        clip(&fastest.0.label, LABEL_CHARS),
        fastest.1.round(),
        span(&words)
    );
    let rows: Vec<Value> = timed
        .iter()
        .map(|(c, s)| {
            let mut row = json!({"id": c.id, "label": clip(&c.label, LABEL_CHARS), "value": (s * 10.0).round() / 10.0});
            if c.id == fastest.0.id {
                row["words"] = json!("fastest");
            }
            row
        })
        .collect();
    let view = json!({"kind": "ranking", "title": format!("Seconds per item, per {noun}"), "summary": clip(&answer, SUMMARY_CHARS),
        "metric": {"label": "seconds per item", "unit": "s", "better": "lower", "min": 0}, "data": {"rows": rows}});
    let how = vec![note(
        "Each step's call time over the items it scored, all drafts included; lower is faster.",
    )];
    Some(section(
        "time",
        &format!("How long does each {noun} take?"),
        &answer,
        Vec::new(),
        vec![view],
        how,
    ))
}

// ---- Arms against the base ----

fn arms(ranked: &Ranked, run: &Run) -> Option<Value> {
    let result = run.result;
    let base = text(&result["base"]).to_string();
    let field = text(&result["primary_metric"]).to_string();
    let judged = result["rows"].as_array().filter(|rows| !rows.is_empty())?;
    // item -> arm -> the mean of the judges' scores
    let mut grid: Grid = BTreeMap::new();
    let mut judges = 0;
    for row in judged {
        let scores: Vec<f64> = row["scores"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|j| j[field.as_str()].as_f64())
            .collect();
        judges = judges.max(scores.len());
        if !scores.is_empty() {
            grid.entry(text(&row["item"]).to_string())
                .or_default()
                .insert(
                    text(&row["arm"]).to_string(),
                    scores.iter().sum::<f64>() / scores.len() as f64,
                );
        }
    }
    let board_rows: Vec<&Value> = ranked.leaderboard["rows"].as_array()?.iter().collect();
    let arm_ids: Vec<String> = run.plan.map_or_else(
        || {
            std::iter::once(base.clone())
                .chain(board_rows.iter().map(|r| text(&r["id"]).to_string()))
                .collect()
        },
        |plan| plan.arms.iter().map(|a| a.id.clone()).collect(),
    );
    let beat: Vec<&str> = board_rows
        .iter()
        .filter(|r| r["verdict"] == "good")
        .map(|r| text(&r["label"]))
        .collect();
    let title = match beat.as_slice() {
        [] => format!("No arm beats {base} beyond noise"),
        [one] => format!("{one} beats {base}"),
        _ => format!("{} beat {base}", listed(&beat)),
    };
    let items = grid.len();
    let mut terms = vec![data_line(items, run)];
    terms.extend(arm_lines(&arm_ids, run, "Arms"));
    if let Some(judge) = run.plan.and_then(Plan::judge) {
        terms.push(line("Judged", format!("{} scored every arm's draft of an item side by side on {field}, {} {} per draft, without knowing which arm wrote it.", judge.model, judge.judges.unwrap_or(1), if judge.judges.unwrap_or(1) == 1 { "call" } else { "calls" })));
    }
    terms.push(calls_line(run, &[], items));
    terms.push(line(
        "Beats",
        format!(
            "an arm beats {base} when the 95% range of its difference from {base} stays above 0."
        ),
    ));
    let tested = section(
        "tested",
        "What we tested",
        &format!(
            "{items} {} · {} arms · {judges} {} per draft · {}",
            nouns("item", items),
            arm_ids.len(),
            if judges == 1 { "judge" } else { "judges" },
            calls_summary(run)
        ),
        terms,
        Vec::new(),
        Vec::new(),
    );
    let mut sections = vec![tested];
    // Which arm beats the base: each arm's difference with its range.
    let view_rows: Vec<Value> = board_rows
        .iter()
        .filter(|r| r["value"].is_number())
        .map(|r| {
            let mut out = json!({"id": r["id"], "label": clip(text(&r["label"]), LABEL_CHARS), "value": r["value"], "n": r["n"]});
            match text(&r["verdict"]) {
                "good" => { out["tone"] = json!("good"); out["words"] = json!(format!("beats {base}")); }
                "bad" => { out["tone"] = json!("bad"); out["words"] = json!(format!("worse than {base}")); }
                _ => {}
            }
            if let Some([lo, hi]) = r["interval"].as_array().map(Vec::as_slice) {
                out["lo"] = lo.clone();
                out["hi"] = hi.clone();
            }
            out
        })
        .collect();
    if !view_rows.is_empty() {
        let answer = if beat.is_empty() {
            format!("No arm clears {base}: every 95% range crosses 0.")
        } else {
            format!(
                "{} {} {base}: {} 95% {} above 0.",
                listed(&beat),
                if beat.len() == 1 { "beats" } else { "beat" },
                if beat.len() == 1 { "its" } else { "their" },
                if beat.len() == 1 {
                    "range stays"
                } else {
                    "ranges stay"
                }
            )
        };
        let view = json!({"kind": "intervals", "title": format!("Each arm's {field} against {base}"), "summary": clip(&answer, SUMMARY_CHARS),
            "metric": {"label": format!("{field} difference from {base}"), "unit": "points", "better": "higher",
                       "interval": {"level": 0.95, "method": format!("resampling the {items} items")}},
            "data": {"reference": {"value": 0, "label": clip(&format!("same as {base}"), LABEL_CHARS)}, "rows": view_rows}});
        let terms = vec![line(
            "difference",
            format!(
                "an arm's {field} minus {base}'s on the same item, averaged over the items both have."
            ),
        )];
        let how = vec![
            line("dot", "the arm's mean difference from the base."),
            line(
                "line",
                format!(
                    "its 95% range from {} resamples of the items.",
                    thousands(RESAMPLES)
                ),
            ),
            line("dashed line", format!("no difference from {base}.")),
        ];
        sections.push(section(
            "order",
            &format!("Which arm beats {base}?"),
            &answer,
            terms,
            vec![view],
            how,
        ));
    }
    // Item by item: above, the same as, or below the base.
    let others: Vec<&String> = arm_ids.iter().filter(|a| **a != base).collect();
    let counted: Vec<(&String, [usize; 3])> = others
        .iter()
        .map(|arm| {
            let mut counts = [0; 3];
            for by_arm in grid.values() {
                if let (Some(x), Some(y)) = (by_arm.get(*arm), by_arm.get(&base)) {
                    counts[if x > &(y + SAME) {
                        0
                    } else if (x - y).abs() <= SAME {
                        1
                    } else {
                        2
                    }] += 1;
                }
            }
            (*arm, counts)
        })
        .filter(|(_, c)| c.iter().sum::<usize>() > 0)
        .collect();
    if let Some(top) = counted.iter().max_by_key(|(_, c)| c[0]) {
        let answer = format!(
            "{} scores above {base} on {} of {} items{}.",
            top.0,
            top.1[0],
            top.1.iter().sum::<usize>(),
            if counted.len() > 1 {
                format!(
                    "; the others on {}",
                    count_span(
                        counted
                            .iter()
                            .filter(|c| c.0 != top.0)
                            .map(|c| c.1[0])
                            .collect()
                    )
                )
            } else {
                String::new()
            }
        );
        let rows: Vec<Value> = counted.iter().map(|(arm, c)| json!({"id": arm, "label": clip(arm, LABEL_CHARS), "counts": {"above": c[0], "same": c[1], "below": c[2]}})).collect();
        let view = json!({"kind": "outcomes", "title": format!("Items each arm scored above {base}"), "summary": clip(&answer, SUMMARY_CHARS),
            "data": {"unit": "items", "outcomes": [{"id": "above", "label": format!("above {base}"), "tone": "good"}, {"id": "same", "label": "same"}, {"id": "below", "label": format!("below {base}"), "tone": "bad"}], "rows": rows}});
        let how = vec![note(format!(
            "An item counts once per arm: the judges' mean {field} for the arm's draft against the same for {base}'s."
        ))];
        sections.push(section(
            "mistakes",
            &format!("On how many items does each arm score above {base}?"),
            &answer,
            Vec::new(),
            vec![view],
            how,
        ));
    }
    // Items where an arm moved most from the base.
    let mut moved: Vec<(f64, &String, &str)> = grid
        .iter()
        .filter_map(|(item, by_arm)| {
            let b = by_arm.get(&base)?;
            others
                .iter()
                .filter_map(|arm| Some(((by_arm.get(*arm)? - b).abs(), arm.as_str())))
                .max_by(|x, y| x.0.total_cmp(&y.0))
                .map(|(d, arm)| (d, item, arm))
        })
        .filter(|(d, _, _)| *d > SAME)
        .collect();
    moved.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    if !moved.is_empty() && !others.is_empty() {
        let total = moved.len();
        let answer = format!(
            "On {} the most: {} {} from {base}.",
            moved[0].1,
            moved[0].2,
            if moved[0].0 > 0.0 {
                format!("moved {}", score(moved[0].0))
            } else {
                String::new()
            }
        );
        let columns: Vec<Value> = arm_ids
            .iter()
            .map(|a| json!({"id": a, "label": clip(a, LABEL_CHARS)}))
            .collect();
        let rows: Vec<Value> = moved
            .iter()
            .take(ITEMS_SHOWN)
            .map(|(_, item, arm)| {
                let values: serde_json::Map<String, Value> = grid[*item]
                    .iter()
                    .map(|(a, v)| (a.clone(), json!((v * 100.0).round() / 100.0)))
                    .collect();
                json!({"id": item, "label": item, "values": values, "emphasis": [arm]})
            })
            .collect();
        let mut data = json!({"row_label": "Item", "columns": columns, "rows": rows, "emphasis_label": format!("the arm that moved most from {base} on that item")});
        if total > ITEMS_SHOWN {
            data["more"] = json!(total - ITEMS_SHOWN);
        }
        let view = json!({"kind": "items", "title": format!("Items where an arm moved most from {base}"), "summary": clip(&answer, SUMMARY_CHARS), "data": data});
        let how = vec![note(format!(
            "Each value is the judges' mean {field} for that arm's draft of the item."
        ))];
        sections.push(section(
            "items",
            "Which items should you read?",
            &answer,
            Vec::new(),
            vec![view],
            how,
        ));
    }
    // Time per item per arm: the draft step's calls.
    let draft = run
        .plan
        .and_then(|plan| plan.steps.iter().find(|s| s.kind == "draft"))
        .map(|s| s.name.clone());
    if let Some(draft) = draft {
        let mut seconds: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for call in run
            .calls
            .iter()
            .filter(|c| c["step"] == draft.as_str() && c["status"] == "succeeded")
        {
            if let (Some(arm), Some(ms)) = (call["arm"].as_str(), call["duration_ms"].as_f64()) {
                seconds
                    .entry(arm.to_string())
                    .or_default()
                    .push(ms / 1000.0);
            }
        }
        let timed: Vec<(&String, f64)> = arm_ids
            .iter()
            .filter_map(|a| {
                seconds
                    .get(a)
                    .map(|s| (a, s.iter().sum::<f64>() / s.len() as f64))
            })
            .collect();
        if timed.len() >= 2 {
            let fastest = timed.iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
            let mut rest: Vec<f64> = timed
                .iter()
                .filter(|t| t.0 != fastest.0)
                .map(|t| t.1)
                .collect();
            rest.sort_by(f64::total_cmp);
            let words: Vec<String> = rest.iter().map(|s| format!("{}", s.round())).collect();
            let answer = format!(
                "{} drafts fastest at {} s per item; the others {} s.",
                fastest.0,
                fastest.1.round(),
                span(&words)
            );
            let rows: Vec<Value> = timed.iter().map(|(a, s)| json!({"id": a, "label": clip(a, LABEL_CHARS), "value": (s * 10.0).round() / 10.0})).collect();
            let view = json!({"kind": "ranking", "title": "Seconds per draft, per arm", "summary": clip(&answer, SUMMARY_CHARS),
                "metric": {"label": "seconds per draft", "unit": "s", "better": "lower", "min": 0}, "data": {"rows": rows}});
            sections.push(section(
                "time",
                "How long does each arm take to draft?",
                &answer,
                Vec::new(),
                vec![view],
                vec![note(
                    "The draft step's mean call time per item; lower is faster.",
                )],
            ));
        }
    }
    let question = run.plan.map(|p| p.question.clone()).unwrap_or_default();
    Some(json!({
        "ditto_view": VERSION, "kind": "experiment", "title": clip(&title, 200),
        "summary": clip(if question.is_empty() { &title } else { &question }, SUMMARY_CHARS),
        "data": {"question": clip(&question, 1000), "compared": format!("{} arms against {base}, by {field}", others.len()), "views": sections},
    }))
}

#[cfg(test)]
mod tests {
    use super::super::compare::rank;
    use super::super::store::CallResult;
    use super::super::views::check;
    use super::*;

    const ARMS: [(&str, &str); 5] = [
        ("verbatim", "your real comment, copied word for word"),
        ("paraphrase", "the same points, reworded"),
        ("partial", "some of your points, others left out"),
        ("plausible", "sounds like a review, misses your point"),
        ("offtopic", "a review of a different change"),
    ];

    /// An invented study: its plan (parsed and as JSON), stored result, calls, and calls' detail.
    type Made = (Plan, Value, Vec<CallResult>, Vec<Value>, Value);

    /// A small seeded generator, so the invented studies are the same on every run.
    struct Seeded(u64);

    impl Seeded {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn pick(&mut self, values: &[f64]) -> f64 {
            values[(self.next() * values.len() as f64) as usize % values.len()]
        }
    }

    /// One invented judge: its step name, model, how often a score slips a point, how many
    /// calls a score averages, items whose calls failed, seconds per call, and how often it
    /// scores partial above paraphrase.
    struct Judge(&'static str, &'static str, f64, usize, usize, i64, f64);

    /// A judge study shaped like a real one: `items` review comments' five drafts scored for
    /// closeness 1 to 5 by each judge, against the known order, through the real ranking.
    fn study(seed: u64, question: &str, judges: &[Judge], items: usize, broken: usize) -> Made {
        let mut rng = Seeded(seed);
        let item = |n: usize| format!("pr{}-r1", 61200 + n * 7);
        let shared: Vec<[f64; 5]> = (0..items)
            .map(|n| {
                [
                    if n < broken { 1.0 } else { 5.0 },
                    rng.pick(&[5.0, 5.0, 5.0, 5.0, 4.0, 4.0, 3.0]),
                    rng.pick(&[4.0, 4.0, 4.0, 3.0, 5.0, 3.0, 1.0]),
                    rng.pick(&[1.0, 1.0, 1.0, 2.0]),
                    rng.pick(&[1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 4.0]),
                ]
            })
            .collect();
        let mut steps = vec![
            json!({"name": "draft", "type": "draft", "provider": "devin", "model": "claude-sonnet-5-medium"}),
        ];
        for Judge(name, model, _, panel, ..) in judges {
            steps.push(if *panel > 1 {
                json!({"name": name, "type": "judge", "provider": "devin", "model": model, "judges": panel, "metrics": ["closeness"]})
            } else {
                json!({"name": name, "type": "custom", "provider": "devin", "model": model,
                       "prompt": "Score closeness from 1 (far from the real comment) to 5 (says what it says, the way it says it).\n\nReal comment: {{item.real}}\nDraft: {{draft.reply}}",
                       "schema": {"type": "object", "properties": {"closeness": {"type": "number"}}}})
            });
        }
        let plan_json = json!({
            "question": question, "dataset": "/nonexistent/golem-fixture", "split": "tune", "pilot_items": 2,
            "data_source": "your review comments on acme/api pull requests",
            "arms": ARMS.iter().map(|(id, words)| json!({"id": id, "description": words})).collect::<Vec<_>>(),
            "steps": steps, "primary_metric": "closeness",
            "compare": {"subject": "steps", "against": {"kind": "known_order", "order": [["verbatim", "paraphrase"], ["partial"], ["plausible"], ["offtopic"]]},
                        "metrics": ["pairwise_order", "exact_order"], "score_field": "closeness"},
        });
        let plan = Plan::parse(&plan_json).unwrap();
        let saved = plan_json.clone();
        let (mut calls, mut detail) = (Vec::new(), Vec::new());
        let mut failed_calls = 0;
        for Judge(name, _, slip, panel, failed, ms, flip) in judges {
            let failing: Vec<usize> = (0..*failed).map(|k| items - 1 - k * 3).collect();
            for (n, base) in shared.iter().enumerate() {
                if failing.contains(&n) {
                    failed_calls += 1;
                    detail.push(json!({"call_id": format!("{name}/{}", item(n)), "step": name, "item": item(n), "arm": null,
                                       "status": "failed", "attempt": 3, "duration_ms": ms, "finished_at": "2026-12-04T21:30:00Z"}));
                    continue;
                }
                let mut by_arm = serde_json::Map::new();
                for (at, (arm, _)) in ARMS.iter().enumerate() {
                    let draws: Vec<f64> = (0..*panel)
                        .map(|_| {
                            let mut v = base[at];
                            if !(at == 0 && n < broken) && rng.next() < *slip {
                                v += if rng.next() < 0.5 { -1.0 } else { 1.0 };
                            }
                            if at == 2 && rng.next() < *flip {
                                v = 5.0;
                            }
                            v.clamp(1.0, 5.0)
                        })
                        .collect();
                    by_arm.insert(
                        (*arm).into(),
                        json!(
                            (draws.iter().sum::<f64>() / draws.len() as f64 * 100.0).round()
                                / 100.0
                        ),
                    );
                }
                // A judge step scores every arm in one call; a custom step one call per arm.
                if *panel > 1 {
                    let scores: serde_json::Map<String, Value> = by_arm
                        .iter()
                        .map(|(a, v)| (a.clone(), json!({"closeness": v})))
                        .collect();
                    calls.push(CallResult {
                        step: (*name).into(),
                        item: item(n),
                        arm: None,
                        result: json!({"scores": scores}),
                        duration_ms: Some(*ms),
                    });
                } else {
                    for (arm, v) in &by_arm {
                        calls.push(CallResult {
                            step: (*name).into(),
                            item: item(n),
                            arm: Some(arm.clone()),
                            result: json!({"answer": {"closeness": v}}),
                            duration_ms: Some(*ms / 5),
                        });
                    }
                }
                detail.push(json!({"call_id": format!("{name}/{}", item(n)), "step": name, "item": item(n), "arm": null,
                                   "status": "succeeded", "attempt": 1, "duration_ms": ms, "finished_at": "2026-12-04T21:30:00Z"}));
            }
        }
        let total = items * ARMS.len() * (1 + judges.len());
        let result = json!({"base": "verbatim", "primary_metric": "closeness", "comparison": null, "rows": [],
                            "calls": {"total": total, "succeeded": total - failed_calls * ARMS.len(), "failed": failed_calls * ARMS.len()},
                            "ran_without": [], "skill_snapshots": {}});
        (plan, result, calls, detail, saved)
    }

    fn tie() -> Made {
        study(
            7,
            "Which judge orders my review ladder like I do?",
            &[
                Judge("judge", "claude-sonnet-5-medium", 0.35, 3, 0, 9000, 0.08),
                Judge(
                    "j_fable_med",
                    "claude-fable-5-2-medium",
                    0.04,
                    1,
                    0,
                    31000,
                    0.0,
                ),
                Judge(
                    "j_fable_high",
                    "claude-fable-5-2-high",
                    0.04,
                    1,
                    0,
                    34000,
                    0.0,
                ),
                Judge("j_astra", "gpt-6-astra-medium", 0.06, 1, 0, 17000, 0.02),
            ],
            40,
            2,
        )
    }

    fn clear() -> Made {
        study(
            11,
            "Which judge should score my review drafts?",
            &[
                Judge("j_opus", "claude-opus-5-5-high", 0.01, 1, 0, 41000, 0.0),
                Judge("j_astra", "gpt-6-astra-medium", 0.1, 1, 0, 17000, 0.05),
                Judge("j_haiku", "claude-haiku-5-low", 0.3, 1, 0, 4000, 0.25),
                Judge("j_neon", "gemini-4-neon", 0.4, 1, 3, 6000, 0.4),
            ],
            40,
            1,
        )
    }

    /// What experiment-results prints for an invented study, the parts the page's answer reads.
    fn served(made: Made) -> Value {
        let (plan, result, calls, detail, saved) = made;
        let ranked = rank(Some(&plan), &result, &calls, &Default::default());
        let run = Run {
            plan: Some(&plan),
            result: &result,
            calls: &detail,
            dates: Some(("2026-11-03T12:00:00Z".into(), "2026-12-02T12:00:00Z".into())),
        };
        let mut views: Vec<Value> = answer(&ranked, &run).into_iter().collect();
        views.extend(super::super::views::built(&ranked));
        let study = ranked.study.as_ref().unwrap();
        let step_scores: serde_json::Map<String, Value> = study
            .scores
            .iter()
            .map(|s| (s.id.clone(), json!(s.grid)))
            .collect();
        json!({"plan": saved, "question": plan.question, "calls": result["calls"], "calls_detail": detail, "compare": ranked.compare, "leaderboard": ranked.leaderboard,
               "ladder": ranked.ladder, "views": views, "step_scores": step_scores, "install_relevant": false})
    }

    fn sections(view: &Value) -> Vec<&Value> {
        view["data"]["views"].as_array().unwrap().iter().collect()
    }

    #[test]
    fn a_judge_study_answers_each_question_from_the_scores() {
        let served = served(tie());
        let view = &served["views"][0]["view"];
        assert!(check(&view.to_string()).is_ok());
        assert_eq!(view["kind"], "experiment");
        let ids: Vec<&str> = sections(view)
            .iter()
            .map(|s| text(&s["data"]["id"]))
            .collect();
        assert_eq!(
            ids,
            ["tested", "order", "mistakes", "agree", "items", "time"]
        );
        let tested = sections(view)[0];
        assert_eq!(tested["data"]["open"], "first_visit");
        assert_eq!(
            tested["summary"],
            "40 items · 5 drafts each · 4 judges · 1,000 of 1,000 calls"
        );
        let terms: Vec<String> = tested["data"]["terms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| format!("{} — {}", text(&t["term"]), text(&t["words"])))
            .collect();
        assert_eq!(
            terms[0],
            "Data — 40 items from your review comments on acme/api pull requests, Nov 3 – Dec 2."
        );
        assert_eq!(
            terms[1],
            "verbatim — your real comment, copied word for word"
        );
        assert_eq!(
            terms[6],
            "Right order — verbatim = paraphrase > partial > plausible > offtopic"
        );
        // The panel's score averages 3 calls, which the judges table says.
        assert_eq!(
            tested["data"]["views"][0]["data"]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r[2] == 3)
                .count(),
            1
        );
        // The outcome bars count each judge's 9 pairs per item, 360 in all.
        let mistakes = sections(view)[2];
        for row in mistakes["data"]["views"][0]["data"]["rows"]
            .as_array()
            .unwrap()
        {
            let counts = &row["counts"];
            assert_eq!(
                counts["right"].as_u64().unwrap()
                    + counts["tied"].as_u64().unwrap()
                    + counts["wrong"].as_u64().unwrap(),
                360
            );
        }
        // The two broken items are flagged, not blamed on a judge.
        let items = &sections(view)[4]["data"]["views"][0]["data"];
        let flagged: Vec<&str> = items["flagged"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| text(&f["id"]))
            .collect();
        assert_eq!(flagged, ["pr61200-r1", "pr61207-r1"]);
        assert_eq!(
            served["step_scores"]["judge"]["pr61200-r1"]["verbatim"],
            json!(1.0)
        );
    }

    #[test]
    fn failed_calls_say_how_many_items_a_judge_covers_and_a_single_judge_has_no_agreement() {
        let served = served(clear());
        let view = &served["views"][0]["view"];
        let tested = sections(view)[0];
        let calls = tested["data"]["terms"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["term"] == "Calls")
            .unwrap();
        assert_eq!(
            calls["words"],
            "1,000 of 1,000 succeeded; 15 failed, so gemini-4-neon covers 37 of 40 items."
                .replace("1,000 of 1,000", "985 of 1,000")
        );
        let (plan, result, calls, detail, _) = study(
            3,
            "One judge",
            &[Judge(
                "j_opus",
                "claude-opus-5-5-high",
                0.05,
                1,
                0,
                1000,
                0.0,
            )],
            6,
            0,
        );
        let ranked = rank(Some(&plan), &result, &calls, &Default::default());
        let run = Run {
            plan: Some(&plan),
            result: &result,
            calls: &detail,
            dates: None,
        };
        let one = answer(&ranked, &run).unwrap();
        let ids: Vec<&str> = sections(&one["view"])
            .iter()
            .map(|s| text(&s["data"]["id"]))
            .collect();
        assert_eq!(ids, ["tested", "order", "mistakes"]);
        assert_eq!(
            sections(&one["view"])[0]["data"]["terms"][0]["words"],
            "6 items from your review comments on acme/api pull requests."
        );
    }

    /// A Claude or Codex step shows the effort its calls recorded passing the CLI; one from before
    /// calls recorded it shows "—"; a Devin or Cursor step shows its model ID's level.
    #[test]
    fn each_step_shows_the_effort_its_calls_recorded_or_its_models_level() {
        let (plan, result, mut calls, detail, _) = study(
            5,
            "Which judge?",
            &[
                Judge("j_new", "gpt-6-sol", 0.1, 1, 0, 1000, 0.0),
                Judge("j_old", "claude-opus-5-5", 0.1, 1, 0, 1000, 0.0),
                Judge("j_devin", "claude-haiku-5-low", 0.1, 1, 0, 1000, 0.0),
            ],
            6,
            0,
        );
        for call in calls.iter_mut().filter(|call| call.step == "j_new") {
            call.result["effort"] = json!("high");
        }
        let ranked = rank(Some(&plan), &result, &calls, &Default::default());
        let run = Run {
            plan: Some(&plan),
            result: &result,
            calls: &detail,
            dates: None,
        };
        let one = answer(&ranked, &run).unwrap();
        let rows = &sections(&one["view"])[0]["data"]["views"][0]["data"]["rows"];
        let shown: BTreeMap<&str, &str> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (text(&row[0]), text(&row[1])))
            .collect();
        assert_eq!(
            shown,
            BTreeMap::from([
                ("gpt-6-sol", "high"),
                ("claude-opus-5-5", "—"),
                ("claude-haiku-5-low", "low"),
            ])
        );
    }

    /// An arm comparison answers from the judged rows: which arm beats the base, item by item,
    /// and the items an arm moved most; without the plan, its arms and data are not recorded.
    #[test]
    fn an_arm_comparison_answers_from_the_judged_rows() {
        let rows: Vec<Value> = (0..6)
            .flat_map(|n| {
                [("base", 2.0), ("labeled", 4.0 - f64::from(n % 2))].map(|(arm, v)| {
                    json!({"item": format!("i{n}"), "source": "slack", "arm": arm,
                           "scores": [{"reasoning": v}, {"reasoning": v}]})
                })
            })
            .collect();
        let result = json!({"base": "base", "primary_metric": "reasoning", "rows": rows,
                            "calls": {"total": 24, "succeeded": 24, "failed": 0}});
        let ranked = rank(None, &result, &[], &Default::default());
        let run = Run {
            plan: None,
            result: &result,
            calls: &[],
            dates: None,
        };
        let view = answer(&ranked, &run).unwrap()["view"].clone();
        assert!(check(&view.to_string()).is_ok());
        assert_eq!(view["title"], "labeled beats base");
        let ids: Vec<&str> = sections(&view)
            .iter()
            .map(|s| text(&s["data"]["id"]))
            .collect();
        assert_eq!(ids, ["tested", "order", "mistakes", "items"]);
        assert_eq!(
            sections(&view)[2]["summary"],
            "labeled scores above base on 6 of 6 items."
        );
        assert_eq!(
            sections(&view)[0]["data"]["terms"][1]["words"],
            "base and labeled; how each was made is not recorded."
        );
        let empty = json!({"base": "base", "primary_metric": "reasoning", "rows": [], "calls": {}});
        assert!(
            answer(
                &rank(None, &empty, &[], &Default::default()),
                &Run {
                    plan: None,
                    result: &empty,
                    calls: &[],
                    dates: None
                }
            )
            .is_none()
        );
    }

    #[test]
    fn a_study_with_no_scores_has_no_answer() {
        let (plan, result, _, detail, _) = tie();
        let ranked = rank(Some(&plan), &result, &[], &Default::default());
        assert!(
            answer(
                &ranked,
                &Run {
                    plan: Some(&plan),
                    result: &result,
                    calls: &detail,
                    dates: None
                }
            )
            .is_none()
        );
    }

    /// The invented studies as experiment-results serves them, for the page's dev fixtures and
    /// tests (`page/src/hillclimb/answer-studies.gen.json`); `GOLEM_WRITE_PAGE_TYPES=1` rewrites it,
    /// as the page's `npm run generate:types` does.
    #[test]
    fn page_types_answer_studies_are_current() {
        const FILE: &str = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../page/src/hillclimb/answer-studies.gen.json"
        );
        let fresh =
            serde_json::to_string_pretty(&json!({"tie": served(tie()), "clear": served(clear())}))
                .unwrap()
                + "\n";
        if std::env::var_os("GOLEM_WRITE_PAGE_TYPES").is_some() {
            std::fs::write(FILE, &fresh).unwrap();
        }
        assert!(
            std::fs::read_to_string(FILE).unwrap_or_default() == fresh,
            "page/src/hillclimb/answer-studies.gen.json is stale; run `npm run generate:types` in page/"
        );
    }
}
