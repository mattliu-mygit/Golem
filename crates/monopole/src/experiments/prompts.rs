//! The messages an experiment's calls send, and how their answers are read: a draft per item
//! and arm (the arm's skill, the situation, its context files), a custom step's rendered
//! template, and a judge per item that sees every arm's draft next to the real answer under
//! blind labels, rotated by item and judge so no arm keeps one position. A tool-using call gets
//! one prompt naming the folders its machine shares (`tools`).

use std::collections::BTreeMap;

use monopole_eval::judges::inference::{JsonSchemaSpec, Message};
use serde_json::{Map, Value, json};

use super::dataset::Item;
use super::plan::{PLACEHOLDER, schema_fields};

/// Each judge label and the arm it shows, in label order: A, B, ... rotated by item and judge
/// when judging is blind, else the arm IDs themselves in plan order.
pub fn labels(arms: &[String], item: usize, judge: usize, blind: bool) -> Vec<(String, String)> {
    if !blind {
        return arms.iter().map(|arm| (arm.clone(), arm.clone())).collect();
    }
    let rotation = (item + judge) % arms.len();
    (0..arms.len())
        .map(|k| {
            let label = char::from(b'A' + k as u8).to_string();
            (label, arms[(k + rotation) % arms.len()].clone())
        })
        .collect()
}

/// An answer as a judge reads it: a lone text field as its text, anything else as JSON.
pub fn display(answer: &Value) -> String {
    let lone = answer
        .as_object()
        .filter(|fields| fields.len() == 1)
        .and_then(|fields| fields.values().next());
    match lone.unwrap_or(answer) {
        Value::String(text) => text.clone(),
        _ => answer.to_string(),
    }
}

/// `template` with each `{{source.field}}` replaced by what `lookup` finds: text as it is,
/// anything else as JSON, nothing as empty.
pub fn render(template: &str, lookup: &dyn Fn(&str, &str) -> Option<Value>) -> String {
    PLACEHOLDER
        .replace_all(template, |found: &regex::Captures| {
            match lookup(&found[1], &found[2]) {
                Some(Value::String(text)) => text,
                Some(other) => other.to_string(),
                None => String::new(),
            }
        })
        .into_owned()
}

const JSON_ONLY: &str = "Answer with one JSON object and nothing else.";

/// A draft: the arm's skill, then the situation, its context files, and the step's extra
/// instructions.
pub fn draft(skill: Option<&str>, item: &Item, extra: &str) -> Vec<Message> {
    let mut system = format!(
        "You write the reply the person would send in the situation below, as that person: take a \
         position and answer directly, as someone who knows their own project would. Don't say \
         you lack context or can't decide. {JSON_ONLY}"
    );
    if let Some(skill) = skill {
        system.push_str(&format!(
            "\n\nFollow this skill:\n<skill>\n{skill}\n</skill>"
        ));
    }
    let mut user = format!("Situation:\n{}", item.text("situation"));
    for (path, text) in &item.context {
        user.push_str(&format!("\n\nFile {path}:\n{text}"));
    }
    if !extra.trim().is_empty() {
        user.push_str(&format!("\n\n{extra}"));
    }
    vec![Message::new("system", &system), Message::new("user", &user)]
}

/// A tool-using call's prompt. It runs in a machine with the item's files at /in, the arm's
/// skill at /skill (`skill`, draft steps only), and /out, where it writes its answer, because
/// its last message isn't read. A draft's task is the situation and its extra instructions
/// (`rendered`); a custom step's is its rendered template.
pub fn tools(item: &Item, draft: bool, rendered: &str, skill: bool, schema: &Value) -> String {
    let mut files = vec![format!("/in/items/{}.json", item.id)];
    files.extend(item.context.iter().map(|(path, _)| format!("/in/{path}")));
    let skill = if skill {
        "/skill holds the skill to follow, read-only. Read /skill/SKILL.md first and follow it."
    } else {
        "There is no skill to follow."
    };
    let mut task = if draft {
        format!(
            "Write the reply the situation below calls for.\n\nSituation:\n{}",
            item.text("situation")
        )
    } else {
        rendered.to_string()
    };
    if draft && !rendered.trim().is_empty() {
        task.push_str(&format!("\n\n{rendered}"));
    }
    let schema = serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string());
    format!(
        "You are working in a sandbox machine. Use your tools as the task needs.\n\n\
         Folders:\n\
         - /in holds this item's files, read-only: {}.\n\
         - {skill}\n\
         - /out is yours to write to.\n\n\
         Task:\n{task}\n\n\
         When you are done, write your answer to /out/answer.json: one JSON object that fits \
         this schema, and nothing else.\n{schema}",
        files.join(", ")
    )
}

/// A custom step: its rendered template.
pub fn custom(rendered: &str) -> Vec<Message> {
    vec![
        Message::new("system", JSON_ONLY),
        Message::new("user", rendered),
    ]
}

/// A judge of one item: the situation, the real answer, and each label's draft.
pub fn judge(
    item: &Item,
    real: &Value,
    answers: &[(String, String)],
    metrics: &[String],
    blind: bool,
) -> Vec<Message> {
    let labels: Vec<&str> = answers.iter().map(|(label, _)| label.as_str()).collect();
    let order = if blind {
        " The labels are in no particular order and say nothing about who wrote an answer."
    } else {
        ""
    };
    let system = format!(
        "You judge how close each of {} answers comes to the real answer, the reply the person \
         actually wrote. The answers are labeled {}.{order} Score every answer on every metric \
         ({}) from 1 (far from the real answer) to 5 (says what the real answer says, the way it \
         says it). {JSON_ONLY}",
        answers.len(),
        labels.join(", "),
        metrics.join(", ")
    );
    let mut user = format!(
        "Situation:\n{}\n\nReal answer:\n{}",
        item.text("situation"),
        display(real)
    );
    for (label, text) in answers {
        user.push_str(&format!("\n\nAnswer {label}:\n{text}"));
    }
    vec![Message::new("system", &system), Message::new("user", &user)]
}

/// The judge's answer schema: for each label, a 1 to 5 score per metric.
pub fn judge_schema(labels: &[String], metrics: &[String]) -> JsonSchemaSpec {
    let score = json!({"type": "number", "minimum": 1, "maximum": 5});
    let by_metric: Map<String, Value> = metrics
        .iter()
        .map(|metric| (metric.clone(), score.clone()))
        .collect();
    let scores = json!({
        "type": "object",
        "properties": by_metric,
        "required": metrics,
        "additionalProperties": false,
    });
    let by_label: Map<String, Value> = labels
        .iter()
        .map(|label| (label.clone(), scores.clone()))
        .collect();
    JsonSchemaSpec {
        name: "experiment_judgment".into(),
        schema: json!({
            "type": "object",
            "properties": by_label,
            "required": labels,
            "additionalProperties": false,
        }),
        examples: Vec::new(),
    }
}

/// Each arm's scores in a judge's answer, by metric, or why the answer doesn't fit the labels
/// it was shown and the metrics.
pub fn read_judgment(
    answer: &Map<String, Value>,
    shown: &[(String, String)],
    metrics: &[String],
) -> Result<BTreeMap<String, BTreeMap<String, f64>>, String> {
    let mut expected: Vec<&str> = shown.iter().map(|(label, _)| label.as_str()).collect();
    let mut found: Vec<&str> = answer.keys().map(String::as_str).collect();
    expected.sort_unstable();
    found.sort_unstable();
    if found != expected {
        return Err(format!(
            "judge label mapping inconsistent: the answer's labels {} don't match {}",
            found.join(", "),
            expected.join(", ")
        ));
    }
    let mut scores = BTreeMap::new();
    for (label, arm) in shown {
        let mut by_metric = BTreeMap::new();
        for metric in metrics {
            let score = answer
                .get(label.as_str())
                .and_then(|given| given.get(metric.as_str()))
                .and_then(Value::as_f64)
                .filter(|score| (1.0..=5.0).contains(score));
            let Some(score) = score else {
                return Err(format!(
                    "the judge's answer for {label} needs {metric} as a number from 1 to 5"
                ));
            };
            by_metric.insert(metric.clone(), score);
        }
        scores.insert(arm.clone(), by_metric);
    }
    Ok(scores)
}

/// Whether a draft or custom answer is one JSON object with every required field of `schema`
/// (every property when it requires none named). Types aren't checked; a plan that needs
/// them checked is the trigger for full JSON Schema validation.
pub fn check_fields(answer: &Map<String, Value>, schema: &Value) -> Result<(), String> {
    if answer.is_empty() {
        return Err("the answer is not one JSON object".into());
    }
    let required: Vec<String> = match schema["required"].as_array() {
        Some(names) => names
            .iter()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect(),
        None => schema_fields(schema),
    };
    let missing: Vec<&str> = required
        .iter()
        .filter(|field| !answer.contains_key(field.as_str()))
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "schema mismatch: the answer lacks {}",
            missing.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arms() -> Vec<String> {
        vec!["base".into(), "labeled".into(), "prior".into()]
    }

    fn item() -> Item {
        Item {
            id: "i1".into(),
            source: "slack".into(),
            fields: json!({"situation": "Should we ship?"})
                .as_object()
                .unwrap()
                .clone(),
            context: vec![("thread.txt".into(), "Earlier".into())],
        }
    }

    #[test]
    fn blind_labels_rotate_by_item_and_judge() {
        let shown = |item, judge| {
            labels(&arms(), item, judge, true)
                .into_iter()
                .map(|(label, arm)| format!("{label}={arm}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(0, 0), ["A=base", "B=labeled", "C=prior"]);
        assert_eq!(shown(1, 0), ["A=labeled", "B=prior", "C=base"]);
        assert_eq!(shown(1, 1), ["A=prior", "B=base", "C=labeled"]);
        let open = labels(&arms(), 1, 0, false);
        assert_eq!(open[0], ("base".to_string(), "base".to_string()));
    }

    #[test]
    fn a_judge_answer_must_use_exactly_the_labels_it_was_shown() {
        let shown = labels(&arms()[..2], 1, 0, true);
        let metrics = vec!["reasoning".to_string()];
        let answer = |value: Value| value.as_object().unwrap().clone();
        let scores = read_judgment(
            &answer(json!({"A": {"reasoning": 2}, "B": {"reasoning": 4.5}})),
            &shown,
            &metrics,
        )
        .unwrap();
        assert_eq!(scores["labeled"]["reasoning"], 2.0);
        assert_eq!(scores["base"]["reasoning"], 4.5);
        let error = read_judgment(
            &answer(json!({"A": {"reasoning": 2}, "C": {"reasoning": 4}})),
            &shown,
            &metrics,
        )
        .unwrap_err();
        assert!(
            error.starts_with("judge label mapping inconsistent"),
            "{error}"
        );
        let error = read_judgment(
            &answer(json!({"A": {"reasoning": 2}, "B": {"reasoning": 6}})),
            &shown,
            &metrics,
        )
        .unwrap_err();
        assert_eq!(
            error,
            "the judge's answer for B needs reasoning as a number from 1 to 5"
        );
    }

    #[test]
    fn a_judge_sees_the_real_answer_and_a_draft_never_does() {
        let drafted = draft(Some("Be brief."), &item(), "");
        let text = format!("{}\n{}", drafted[0].content, drafted[1].content);
        assert!(text.contains("<skill>\nBe brief.\n</skill>"));
        assert!(text.contains("Should we ship?") && text.contains("File thread.txt:\nEarlier"));
        assert!(!text.contains("Real answer"));
        let answers = vec![
            ("A".to_string(), "Yes".to_string()),
            ("B".to_string(), "No".to_string()),
        ];
        let judged = judge(
            &item(),
            &json!("Ship it"),
            &answers,
            &["reasoning".into()],
            true,
        );
        assert!(
            judged[0]
                .content
                .contains("labeled A, B. The labels are in no particular order")
        );
        assert!(
            judged[1]
                .content
                .contains("Real answer:\nShip it\n\nAnswer A:\nYes\n\nAnswer B:\nNo")
        );
    }

    #[test]
    fn a_tool_using_call_is_told_its_folders_and_where_its_answer_goes() {
        let schema = json!({"type": "object", "properties": {"reply": {"type": "string"}}});
        let prompt = tools(&item(), true, "Be brief.", true, &schema);
        assert!(prompt.contains(
            "/in holds this item's files, read-only: /in/items/i1.json, /in/thread.txt."
        ));
        assert!(prompt.contains("Read /skill/SKILL.md first"));
        assert!(prompt.contains("Situation:\nShould we ship?\n\nBe brief."));
        assert!(prompt.contains("write your answer to /out/answer.json"));
        assert!(prompt.contains("\"reply\""));
        assert!(
            !prompt.contains("Earlier"),
            "context files are at /in, not inline"
        );
        let custom = tools(&item(), false, "Grade: x", false, &schema);
        assert!(custom.contains("There is no skill to follow."));
        assert!(custom.contains("Task:\nGrade: x\n\n"));
        assert!(!custom.contains("Situation:"));
    }

    #[test]
    fn templates_render_text_as_text_and_the_rest_as_json() {
        let lookup = |source: &str, field: &str| match (source, field) {
            ("draft", "point") => Some(json!("ship")),
            ("item", "n") => Some(json!(3)),
            _ => None,
        };
        let rendered = render("Point: {{draft.point}} ({{item.n}}) {{x.y}}.", &lookup);
        assert_eq!(rendered, "Point: ship (3) .");
    }

    #[test]
    fn an_answer_needs_its_required_fields() {
        let schema = json!({"type": "object", "properties": {"reply": {}, "why": {}},
                            "required": ["reply"]});
        let answer = |value: Value| value.as_object().unwrap().clone();
        assert!(check_fields(&answer(json!({"reply": "x"})), &schema).is_ok());
        assert_eq!(
            check_fields(&answer(json!({"why": "x"})), &schema).unwrap_err(),
            "schema mismatch: the answer lacks reply"
        );
        assert!(check_fields(&Map::new(), &schema).is_err());
        assert_eq!(display(&json!({"reply": "Hello"})), "Hello");
        assert_eq!(display(&json!({"a": 1, "b": 2})), r#"{"a":1,"b":2}"#);
    }
}
