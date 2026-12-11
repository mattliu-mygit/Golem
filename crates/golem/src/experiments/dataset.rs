//! The dataset folder an agent writes for an experiment, and its checks. Answers sit apart from
//! items so drafters never receive them:
//!
//! ```text
//! data/
//! ├── items/<id>.json     {"id", "source", "at", "situation", "context_files": [...]}
//! ├── answers/<id>.json   {"id", "real"}            judges only
//! └── split.json          {"tune": [ids], "dev": [ids], "test": [ids], "fixed_at", "sha256"}
//! ```
//!
//! `context_files` are paths inside the folder whose text a draft prompt includes; `at` is when
//! the real answer was written. `sha256` is the hex SHA-256 of the three lists as Python's
//! `json.dumps({"tune": ..., "dev": ..., "test": ...}, sort_keys=True, separators=(",", ":"))`
//! prints them, written when the split was fixed at `fixed_at`, so a split changed later fails
//! the check.

use std::collections::BTreeMap;
use std::path::Path;

use golem_eval::canonical_json;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::plan::{NOT_OBJECT_MEMBER, Plan, Problem, is_id, placeholders, problem};

pub const SPLITS: [&str; 3] = ["tune", "dev", "test"];

/// One item of the experiment's split: its JSON, and the text of its context files.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub source: String,
    pub fields: Map<String, Value>,
    pub context: Vec<(String, String)>,
}

impl Item {
    pub fn text(&self, key: &str) -> &str {
        self.fields
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// The experiment's split, in `split.json`'s order, with each item's answer and a digest of
/// both, which a resumed experiment compares with the one it pinned.
#[derive(Debug, Clone)]
pub struct Dataset {
    pub items: Vec<Item>,
    pub answers: BTreeMap<String, Map<String, Value>>,
    pub sha256: String,
}

/// The digest `split.json` carries in `sha256`.
pub fn split_sha256(split: &Value) -> String {
    let lists = json!({
        "tune": split["tune"].clone(),
        "dev": split["dev"].clone(),
        "test": split["test"].clone(),
    });
    hex::encode(Sha256::digest(canonical_json::to_string(&lists).as_bytes()))
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{} is not JSON: {error}", path.display()))
}

fn timestamp(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| text.parse::<jiff::Timestamp>().is_ok())
}

/// Loads the plan's split, or every problem the folder has.
pub fn load(plan: &Plan) -> Result<Dataset, Vec<Problem>> {
    let root = plan.dataset_dir();
    let split = read_json(&root.join("split.json"))
        .map_err(|message| vec![problem("missing_dataset", message)])?;
    let mut problems = Vec::new();
    let mut lists: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for name in SPLITS {
        let ids = split[name].as_array().and_then(|ids| {
            ids.iter()
                .map(|id| id.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
        });
        match ids {
            Some(ids) => {
                lists.insert(name, ids);
            }
            None => problems.push(problem(
                "invalid_split_file",
                format!("split.json needs {name}: a list of item ids"),
            )),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut owner: BTreeMap<&str, &str> = BTreeMap::new();
    for (name, ids) in &lists {
        for id in ids {
            if !is_id(id) {
                problems.push(problem(
                    "invalid_item_id",
                    format!(
                        "item id {id:?} must be 1 to 128 letters, digits, _, ., or -, \
                         {NOT_OBJECT_MEMBER}"
                    ),
                ));
                continue;
            }
            match owner.insert(id, name) {
                Some(other) if other == *name => problems.push(problem(
                    "split_overlap",
                    format!("item {id} is listed twice in {name}"),
                )),
                Some(other) => problems.push(problem(
                    "split_overlap",
                    format!("item {id} is in both {other} and {name}"),
                )),
                None => {}
            }
            if !root.join("items").join(format!("{id}.json")).is_file() {
                problems.push(problem(
                    "missing_item",
                    format!("split.json lists {id}, but there is no items/{id}.json"),
                ));
            }
        }
    }
    if !plan.exception("fixed_split") {
        let fixed_at = split["fixed_at"].as_str().unwrap_or_default();
        if !timestamp(split.get("fixed_at")) || !split["sha256"].is_string() {
            problems.push(problem(
                "split_not_fixed",
                "split.json needs fixed_at, when the split was fixed, and sha256, its digest then",
            ));
        } else if split["sha256"].as_str() != Some(split_sha256(&split).as_str()) {
            problems.push(problem(
                "split_changed",
                format!(
                    "split.json's lists no longer match the sha256 written when the split was \
                     fixed at {fixed_at}; restore the split, or fix a new one"
                ),
            ));
        }
    }
    let Some(selected) = lists.get(plan.split.as_str()) else {
        problems.push(problem(
            "unknown_split",
            format!("split {:?} must be tune, dev, or test", plan.split),
        ));
        return Err(problems);
    };
    if selected.is_empty() {
        problems.push(problem(
            "empty_split",
            format!("split {} has no items", plan.split),
        ));
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.clone());
    let mut items = Vec::new();
    let mut answers = BTreeMap::new();
    for id in selected {
        match load_item(&root, &canonical_root, id, plan) {
            Ok(item) => items.push(item),
            Err(found) => problems.extend(found),
        }
        match read_json(&root.join("answers").join(format!("{id}.json"))) {
            Ok(Value::Object(answer)) if answer.get("real").is_some_and(|r| !r.is_null()) => {
                answers.insert(id.clone(), answer);
            }
            Ok(_) => problems.push(problem(
                "missing_answer",
                format!("answers/{id}.json needs real, the real answer judges compare with"),
            )),
            Err(message) => problems.push(problem("missing_answer", message)),
        }
    }
    check_fields(plan, &items, &answers, &mut problems);
    if !problems.is_empty() {
        return Err(problems);
    }
    let content = json!({
        "items": items.iter().map(|item| json!({"fields": item.fields, "context": item.context})).collect::<Vec<_>>(),
        "answers": answers,
    });
    let sha256 = hex::encode(Sha256::digest(
        canonical_json::to_string(&content).as_bytes(),
    ));
    Ok(Dataset {
        items,
        answers,
        sha256,
    })
}

/// Each `{{item.field}}` and `{{answer.field}}` a step uses must be in every item or answer.
fn check_fields(
    plan: &Plan,
    items: &[Item],
    answers: &BTreeMap<String, Map<String, Value>>,
    problems: &mut Vec<Problem>,
) {
    for step in &plan.steps {
        for (source, field) in placeholders(step.template()) {
            let (code, lacking): (&'static str, Vec<&str>) = match source.as_str() {
                "item" => (
                    "unknown_item_field",
                    items
                        .iter()
                        .filter(|item| !item.fields.contains_key(&field))
                        .map(|item| item.id.as_str())
                        .collect(),
                ),
                "answer" => (
                    "unknown_answer_field",
                    answers
                        .iter()
                        .filter(|(_, answer)| !answer.contains_key(&field))
                        .map(|(id, _)| id.as_str())
                        .collect(),
                ),
                _ => continue,
            };
            if !lacking.is_empty() {
                problems.push(problem(
                    code,
                    format!(
                        "step {} uses {{{{{source}.{field}}}}}, which {} lack",
                        step.name,
                        lacking.join(", ")
                    ),
                ));
            }
        }
    }
}

fn load_item(
    root: &Path,
    canonical_root: &Path,
    id: &str,
    plan: &Plan,
) -> Result<Item, Vec<Problem>> {
    let fields = match read_json(&root.join("items").join(format!("{id}.json"))) {
        Ok(Value::Object(fields)) => fields,
        Ok(_) => {
            return Err(vec![problem(
                "invalid_item",
                format!("items/{id}.json must be a JSON object"),
            )]);
        }
        Err(message) => return Err(vec![problem("invalid_item", message)]),
    };
    let mut problems = Vec::new();
    let text = |key: &str| nonblank(&fields, key);
    if text("id") != Some(id) {
        problems.push(problem(
            "invalid_item",
            format!("items/{id}.json must have \"id\": \"{id}\""),
        ));
    }
    let source = text("source").map(str::to_string);
    if source.is_none() {
        problems.push(problem(
            "invalid_item",
            format!("items/{id}.json needs source, where its real answer came from"),
        ));
    }
    if text("situation").is_none() {
        problems.push(problem(
            "invalid_item",
            format!("items/{id}.json needs situation, what the drafter answers"),
        ));
    }
    if !plan.exception("item_at") && !timestamp(fields.get("at")) {
        problems.push(problem(
            "item_missing_at",
            format!(
                "items/{id}.json needs at, when its real answer was written, as an RFC 3339 time"
            ),
        ));
    }
    let not_paths = || {
        problem(
            "invalid_item",
            format!("items/{id}.json context_files must be a list of paths"),
        )
    };
    let files = match fields.get("context_files") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(files)) => files.clone(),
        Some(_) => {
            problems.push(not_paths());
            Vec::new()
        }
    };
    let mut context = Vec::new();
    for file in &files {
        let Some(relative) = file.as_str() else {
            problems.push(not_paths());
            continue;
        };
        match read_context(root, canonical_root, relative, plan) {
            Ok(text) => context.push((relative.to_string(), text)),
            Err(found) => problems.push(found),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(Item {
        id: id.to_string(),
        source: source.unwrap_or_default(),
        fields,
        context,
    })
}

fn read_context(
    root: &Path,
    canonical_root: &Path,
    relative: &str,
    plan: &Plan,
) -> Result<String, Problem> {
    let unreadable = |error: std::io::Error| {
        problem(
            "missing_context_file",
            format!("cannot read context file {relative}: {error}"),
        )
    };
    let resolved = root.join(relative).canonicalize().map_err(unreadable)?;
    if !resolved.starts_with(canonical_root) {
        return Err(problem(
            "context_file_outside_dataset",
            format!("context file {relative} is outside the dataset folder"),
        ));
    }
    if resolved.starts_with(canonical_root.join("answers")) && !plan.exception("hidden_answers") {
        return Err(problem(
            "context_file_reads_answers",
            format!(
                "context file {relative} is under answers/, which only judges see; add a \
                 hidden_answers exception with a reason to give it to drafters"
            ),
        ));
    }
    std::fs::read_to_string(resolved).map_err(unreadable)
}

fn nonblank<'a>(fields: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder {
        dir: tempfile::TempDir,
    }

    impl Folder {
        /// Items i1 to i3 in tune, i4 in dev, i5 in test, each with its answer, and a fixed split.
        fn new() -> Folder {
            let folder = Folder {
                dir: tempfile::tempdir().unwrap(),
            };
            for n in 1..=5 {
                folder.write(
                    &format!("items/i{n}.json"),
                    &json!({"id": format!("i{n}"), "source": "slack",
                            "at": format!("2026-11-0{n}T12:00:00Z"),
                            "situation": format!("Question {n}"), "context_files": []}),
                );
                folder.write(
                    &format!("answers/i{n}.json"),
                    &json!({"id": format!("i{n}"), "real": format!("Reply {n}")}),
                );
            }
            folder.split(json!({"tune": ["i1", "i2", "i3"], "dev": ["i4"], "test": ["i5"]}));
            folder
        }

        fn root(&self) -> &Path {
            self.dir.path()
        }

        fn write(&self, relative: &str, value: &Value) {
            let path = self.root().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, value.to_string()).unwrap();
        }

        /// Writes `lists` as a fixed split.
        fn split(&self, mut lists: Value) {
            lists["sha256"] = json!(split_sha256(&lists));
            lists["fixed_at"] = json!("2026-12-01T00:00:00Z");
            self.write("split.json", &lists);
        }

        fn plan(&self, edits: Value) -> Plan {
            let mut plan = json!({
                "question": "q", "dataset": self.root().display().to_string(), "split": "tune",
                "arms": [{"id": "base"}, {"id": "labeled"}],
                "steps": [
                    {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                    {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                     "judges": 1, "metrics": ["reasoning"]},
                ],
                "primary_metric": "reasoning", "pilot_items": 1,
            });
            for (key, value) in edits.as_object().unwrap() {
                plan[key] = value.clone();
            }
            Plan::parse(&plan).unwrap()
        }

        fn codes(&self, edits: Value) -> Vec<&'static str> {
            match load(&self.plan(edits)) {
                Ok(_) => Vec::new(),
                Err(problems) => problems.into_iter().map(|p| p.code).collect(),
            }
        }
    }

    fn exception(safeguard: &str) -> Value {
        json!({"safeguards": {"exceptions": [{"safeguard": safeguard, "reason": "a test"}]}})
    }

    #[test]
    fn the_split_loads_in_order_with_its_answers() {
        let folder = Folder::new();
        let dataset = load(&folder.plan(json!({}))).unwrap();
        let ids: Vec<&str> = dataset.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["i1", "i2", "i3"]);
        assert_eq!(dataset.items[0].source, "slack");
        assert_eq!(dataset.items[0].text("situation"), "Question 1");
        assert_eq!(dataset.answers["i2"]["real"], "Reply 2");
        assert_eq!(dataset.sha256.len(), 64);
        let dev = load(&folder.plan(json!({"split": "dev"}))).unwrap();
        assert_eq!(dev.items[0].id, "i4");
    }

    #[test]
    fn the_digest_changes_when_an_answer_does() {
        let folder = Folder::new();
        let before = load(&folder.plan(json!({}))).unwrap().sha256;
        folder.write(
            "answers/i1.json",
            &json!({"id": "i1", "real": "Another reply"}),
        );
        assert_ne!(load(&folder.plan(json!({}))).unwrap().sha256, before);
    }

    #[test]
    fn a_missing_folder_is_named() {
        let folder = Folder::new();
        std::fs::remove_file(folder.root().join("split.json")).unwrap();
        assert_eq!(folder.codes(json!({})), ["missing_dataset"]);
    }

    #[test]
    fn split_lists_must_be_lists_of_ids_that_exist_once() {
        let folder = Folder::new();
        folder.write("split.json", &json!({"tune": "i1", "dev": [], "test": []}));
        assert_eq!(folder.codes(json!({})), ["invalid_split_file"]);
        folder.split(json!({"tune": ["i1", "i2"], "dev": ["i2"], "test": []}));
        assert_eq!(folder.codes(json!({})), ["split_overlap"]);
        folder.split(json!({"tune": ["i1", "i9"], "dev": [], "test": []}));
        assert_eq!(folder.codes(json!({})), ["missing_item"]);
        folder.split(json!({"tune": ["../i1"], "dev": [], "test": []}));
        assert_eq!(folder.codes(json!({})), ["invalid_item_id"]);
        folder.split(json!({"tune": ["toString"], "dev": [], "test": []}));
        assert_eq!(folder.codes(json!({})), ["invalid_item_id"]);
    }

    #[test]
    fn a_changed_split_fails_unless_the_plan_excepts_it() {
        let folder = Folder::new();
        let mut split: Value = serde_json::from_str(
            &std::fs::read_to_string(folder.root().join("split.json")).unwrap(),
        )
        .unwrap();
        split["test"] = json!([]);
        split["dev"] = json!(["i4", "i5"]);
        folder.write("split.json", &split);
        assert_eq!(folder.codes(json!({})), ["split_changed"]);
        assert!(folder.codes(exception("fixed_split")).is_empty());
        folder.write(
            "split.json",
            &json!({"tune": ["i1"], "dev": [], "test": []}),
        );
        assert_eq!(folder.codes(json!({})), ["split_not_fixed"]);
    }

    #[test]
    fn the_plan_must_name_a_split_with_items() {
        let folder = Folder::new();
        assert_eq!(folder.codes(json!({"split": "holdout"})), ["unknown_split"]);
        folder.split(json!({"tune": [], "dev": ["i4"], "test": ["i5"]}));
        assert_eq!(folder.codes(json!({})), ["empty_split"]);
    }

    #[test]
    fn items_need_their_fields_and_at_unless_the_plan_excepts_it() {
        let folder = Folder::new();
        folder.write(
            "items/i2.json",
            &json!({"id": "i2", "source": "slack", "situation": "Q"}),
        );
        assert_eq!(folder.codes(json!({})), ["item_missing_at"]);
        assert!(folder.codes(exception("item_at")).is_empty());
        folder.write(
            "items/i2.json",
            &json!({"id": "i2", "at": "2026-11-02T00:00:00Z", "situation": "Q"}),
        );
        assert_eq!(folder.codes(json!({})), ["invalid_item"]);
        folder.write("items/i2.json", &json!(["not", "an", "object"]));
        assert_eq!(folder.codes(json!({})), ["invalid_item"]);
    }

    #[test]
    fn every_item_needs_a_real_answer() {
        let folder = Folder::new();
        std::fs::remove_file(folder.root().join("answers/i3.json")).unwrap();
        assert_eq!(folder.codes(json!({})), ["missing_answer"]);
        folder.write("answers/i3.json", &json!({"id": "i3"}));
        assert_eq!(folder.codes(json!({})), ["missing_answer"]);
    }

    #[test]
    fn context_files_are_read_from_inside_the_folder_but_never_from_answers() {
        let folder = Folder::new();
        std::fs::create_dir_all(folder.root().join("context")).unwrap();
        std::fs::write(folder.root().join("context/thread.txt"), "Earlier messages").unwrap();
        let with_context = |files: Value| {
            folder.write(
                "items/i1.json",
                &json!({"id": "i1", "source": "slack", "at": "2026-11-01T00:00:00Z",
                        "situation": "Q", "context_files": files}),
            );
        };
        with_context(json!(["context/thread.txt"]));
        let dataset = load(&folder.plan(json!({}))).unwrap();
        assert_eq!(
            dataset.items[0].context,
            [(
                "context/thread.txt".to_string(),
                "Earlier messages".to_string()
            )]
        );
        with_context(json!(["answers/i1.json"]));
        assert_eq!(folder.codes(json!({})), ["context_file_reads_answers"]);
        assert!(folder.codes(exception("hidden_answers")).is_empty());
        std::os::unix::fs::symlink("/etc/hosts", folder.root().join("context/hosts")).unwrap();
        with_context(json!(["context/hosts"]));
        assert_eq!(folder.codes(json!({})), ["context_file_outside_dataset"]);
        with_context(json!(["context/gone.txt"]));
        assert_eq!(folder.codes(json!({})), ["missing_context_file"]);
    }

    #[test]
    fn item_and_answer_placeholders_must_name_fields_every_item_has() {
        let folder = Folder::new();
        let steps = |prompt: &str| {
            json!({"steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m",
                 "prompt": prompt},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 1, "metrics": ["reasoning"]},
            ]})
        };
        assert!(folder.codes(steps("Topic: {{item.situation}}")).is_empty());
        assert_eq!(
            folder.codes(steps("{{item.topic}}")),
            ["unknown_item_field"]
        );
        let mut oracle = steps("{{answer.point}}");
        oracle["safeguards"] = exception("hidden_answers")["safeguards"].clone();
        assert_eq!(folder.codes(oracle), ["unknown_answer_field"]);
    }
}
