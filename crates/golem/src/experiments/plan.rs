//! The experiment plan: the one saved JSON object the daemon, the actions, and the page read. It
//! names the dataset and split, the arms (the first is the base every other arm is compared
//! with), and the steps every item goes through: one draft per item and arm, one judge step
//! whose calls see every arm's draft of an item side by side, and custom steps, prompt templates
//! whose `{{step.field}}` placeholders insert an earlier step's answer for the same item and arm.
//! A step depends on the steps its placeholders name, so a placeholder must name an earlier
//! step.
//!
//! Safeguards are on unless the plan turns one off with a written reason, which results report
//! as "ran without" it: drafters and custom steps never see `answers/<id>.json`
//! (`hidden_answers`), the split stays as it was fixed (`fixed_split`), every item carries the
//! time of its real answer (`item_at`), and judges see blind labels rotated by item and judge
//! (`blind_judging`).

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;

use golem_eval::judges::cli::Provider;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The safeguards a plan may turn off, each only with a written reason.
pub const SAFEGUARDS: [&str; 4] = ["hidden_answers", "fixed_split", "item_at", "blind_judging"];

/// Step and metric names, which placeholders and judge answers use as keys.
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_]{0,63}$").unwrap());
/// Arm and item IDs, which call IDs and file names use.
static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$").unwrap());
/// The names every JavaScript object has (`Object.prototype`'s members). IDs and names become
/// keys of the page's views, and Ditto's view validator refuses a key with one of these names.
const OBJECT_MEMBERS: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];
/// The end of the message refusing an ID or name.
pub const NOT_OBJECT_MEMBER: &str =
    "and not a name every JavaScript object has, such as constructor, toString, or valueOf";

/// Whether `text` may be an arm, item, or skill ID.
pub fn is_id(text: &str) -> bool {
    ID.is_match(text) && !OBJECT_MEMBERS.contains(&text)
}

/// Whether `text` may be a step, metric, or field name.
fn is_name(text: &str) -> bool {
    NAME.is_match(text) && !OBJECT_MEMBERS.contains(&text)
}
pub static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*([A-Za-z0-9_]+)\.([A-Za-z0-9_]+)\s*\}\}").unwrap());

/// One thing wrong with a plan or its dataset: a stable code an agent can act on, and what to
/// change.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub code: &'static str,
    pub message: String,
}

pub fn problem(code: &'static str, message: impl Into<String>) -> Problem {
    Problem {
        code,
        message: message.into(),
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub question: String,
    /// The dataset folder: an absolute path, or one starting with `~/`.
    pub dataset: String,
    /// Which list of `split.json` the experiment runs on: tune, dev, or test.
    pub split: String,
    pub arms: Vec<Arm>,
    pub steps: Vec<Step>,
    pub primary_metric: String,
    /// How many of the split's first items the pilot runs through every arm and step before
    /// the full run starts.
    pub pilot_items: usize,
    #[serde(default)]
    pub safeguards: Safeguards,
    /// What the result ranks, against what, by which metric; without it, each arm against the
    /// base arm on the primary metric.
    #[serde(default)]
    pub compare: Option<Compare>,
    /// Where the items came from, in words, such as "your review comments on acme/api pull
    /// requests"; the result's "What we tested" says it. Plans saved before it existed have none,
    /// and the result says it is not recorded.
    #[serde(default)]
    pub data_source: Option<String>,
}

/// The longest `data_source` and arm `description`: one line in "What we tested".
pub const DESCRIPTION_CHARS: usize = 300;

/// What a result ranks (`subject`: the arms, or the custom and judge steps that score them),
/// what it holds them against, and the metric. A judge study ranks steps: its arms are fixtures,
/// such as a quality ladder of canned drafts, and each custom step is one judge model under
/// test.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Compare {
    pub subject: Subject,
    /// Which arms or steps to rank; all of them when omitted (every arm but the base, or every
    /// custom and judge step that answers `score_field`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subjects: Option<Vec<String>>,
    pub against: Against,
    /// The default metric, which the leaderboard sorts by and verdicts use; the first of
    /// `metrics` when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<Metric>,
    /// The metrics the result computes, in the order a reader picks from; every metric the
    /// comparison supports when omitted, the default first. The user's goal decides them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Vec<Metric>>,
    /// The answer field a ranked step scores with (default `score`), or the judge metric arms
    /// are compared on (default the primary metric).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_field: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Arms,
    Steps,
}

/// The reference a ranked arm or step is measured against.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Against {
    /// The plan's first arm.
    BaseArm {},
    /// The arms' known order, best first; arms in one inner list tie.
    KnownOrder { order: Vec<Vec<String>> },
    /// The correct score in each item's `answers/<id>.json` field: a number for every arm, or an
    /// object from arm ID to number.
    Labels { field: String },
    /// Another custom or judge step's scores, such as a trusted judge or a replicate.
    Step { step: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    /// Arms: mean per-item difference from the base.
    MeanDiff,
    /// Share of the pairs of rungs the known order separates that a step orders the same way;
    /// a step's tie is not right.
    PairwiseOrder,
    /// Smallest score gap between adjacent rungs of the known order, per item, then averaged;
    /// negative when a step scores a lower rung higher.
    Separation,
    /// Kendall's tau-b between a step's scores and the known order across arms, per item.
    RankCorrelation,
    /// Share of items whose every pair of separated rungs a step orders right (arms in one rung
    /// may score anything).
    ExactOrder,
    /// Mean absolute distance from the reference's scores.
    MeanAbsError,
    /// Share of scores within 0.5 of the reference's.
    Agreement,
    /// Pearson's correlation with the reference's scores, over every item and arm.
    Correlation,
}

impl Metric {
    pub fn name(self) -> &'static str {
        match self {
            Metric::MeanDiff => "mean_diff",
            Metric::PairwiseOrder => "pairwise_order",
            Metric::Separation => "separation",
            Metric::RankCorrelation => "rank_correlation",
            Metric::ExactOrder => "exact_order",
            Metric::MeanAbsError => "mean_abs_error",
            Metric::Agreement => "agreement",
            Metric::Correlation => "correlation",
        }
    }

    /// Whether a higher value is better; only distance is better lower.
    pub fn higher_is_better(self) -> bool {
        self != Metric::MeanAbsError
    }
}

impl Against {
    pub fn kind(&self) -> &'static str {
        match self {
            Against::BaseArm {} => "base_arm",
            Against::KnownOrder { .. } => "known_order",
            Against::Labels { .. } => "labels",
            Against::Step { .. } => "step",
        }
    }
}

/// The metrics a comparison of `subject` against `against` can compute, in the order a result
/// lists them when the plan names none.
pub fn applicable(subject: Subject, against: &Against) -> &'static [Metric] {
    match (subject, against) {
        (Subject::Arms, Against::BaseArm {}) => &[Metric::MeanDiff],
        (Subject::Steps, Against::KnownOrder { .. }) => &[
            Metric::PairwiseOrder,
            Metric::Separation,
            Metric::RankCorrelation,
            Metric::ExactOrder,
        ],
        (Subject::Steps, Against::Labels { .. } | Against::Step { .. }) => {
            &[Metric::MeanAbsError, Metric::Agreement, Metric::Correlation]
        }
        _ => &[],
    }
}

/// The subject, reference, and metric combinations a result can compute.
const COMPARISONS: &str = "arms against base_arm by mean_diff; steps against known_order by \
                           pairwise_order, separation, rank_correlation, or exact_order; steps \
                           against labels or a step by mean_abs_error, agreement, or correlation";

impl Compare {
    /// The metrics the result computes, the plan's list or every applicable one with the default
    /// first; and the default.
    pub fn resolved_metrics(&self) -> (Vec<Metric>, Metric) {
        let all = applicable(self.subject, &self.against);
        let default = self
            .metric
            .or_else(|| self.metrics.as_ref().and_then(|m| m.first().copied()))
            .or_else(|| all.first().copied())
            .unwrap_or(Metric::MeanDiff);
        let list = match &self.metrics {
            Some(listed) if !listed.is_empty() => listed.clone(),
            _ => std::iter::once(default)
                .chain(all.iter().copied().filter(|m| *m != default))
                .collect(),
        };
        (list, default)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arm {
    pub id: String,
    /// A folder holding the arm's `SKILL.md`; none drafts without a skill.
    #[serde(default)]
    pub skill_dir: Option<String>,
    /// How this arm's drafts were made, in words, such as "your real comment, copied word for
    /// word" for a rung of a quality ladder or "adds two labeled examples" for a skill variant.
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Safeguards {
    #[serde(default)]
    pub exceptions: Vec<Exception>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Exception {
    pub safeguard: String,
    pub reason: String,
}

/// One step. `type` is draft, judge, or custom; `judges` and `metrics` belong to the judge
/// step, `prompt` and `schema` to draft and custom steps.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub tools: bool,
    pub judges: Option<usize>,
    #[serde(default)]
    pub metrics: Vec<String>,
    /// A custom step's template; a draft step's extra instructions after the situation.
    pub prompt: Option<String>,
    /// The answer's JSON schema; a draft without one answers `{"reply": "..."}`.
    pub schema: Option<Value>,
}

/// A draft step's answer when the plan gives it no schema.
pub fn default_draft_schema() -> Value {
    json!({
        "type": "object",
        "properties": {"reply": {"type": "string"}},
        "required": ["reply"],
    })
}

/// The fields an object schema's answer has.
pub fn schema_fields(schema: &Value) -> Vec<String> {
    schema["properties"]
        .as_object()
        .map(|properties| properties.keys().cloned().collect())
        .unwrap_or_default()
}

/// Each `{{source.field}}` in a template, in order.
pub fn placeholders(template: &str) -> Vec<(String, String)> {
    PLACEHOLDER
        .captures_iter(template)
        .map(|found| (found[1].to_string(), found[2].to_string()))
        .collect()
}

fn absolute(path: &str) -> bool {
    path.starts_with('/') || path.starts_with("~/")
}

impl Step {
    /// The answer's schema, whose `required` lists every field when the plan's leaves it out, as
    /// Golem reads such a schema (prompts::check_fields), so a provider that enforces the schema,
    /// such as Codex, reads it the same way.
    pub fn answer_schema(&self) -> Value {
        let mut schema = self.schema.clone().unwrap_or_else(default_draft_schema);
        if let Some(object) = schema.as_object_mut()
            && !object.contains_key("required")
            && let Some(Value::Object(properties)) = object.get("properties")
        {
            let names: Vec<Value> = properties.keys().cloned().map(Value::String).collect();
            object.insert("required".into(), Value::Array(names));
        }
        schema
    }

    pub fn fields(&self) -> Vec<String> {
        schema_fields(&self.answer_schema())
    }

    pub fn template(&self) -> &str {
        self.prompt.as_deref().unwrap_or_default()
    }
}

impl Plan {
    pub fn parse(value: &Value) -> Result<Plan, Problem> {
        serde_json::from_value(value.clone())
            .map_err(|error| problem("invalid_plan", error.to_string()))
    }

    /// Whether the plan turns `safeguard` off with a written reason.
    pub fn exception(&self, safeguard: &str) -> bool {
        self.safeguards
            .exceptions
            .iter()
            .any(|e| e.safeguard == safeguard && !e.reason.trim().is_empty())
    }

    pub fn draft(&self) -> Option<&Step> {
        self.steps.iter().find(|step| step.kind == "draft")
    }

    pub fn judge(&self) -> Option<&Step> {
        self.steps.iter().find(|step| step.kind == "judge")
    }

    /// The plan's comparison, or, without one, each arm against the base by mean difference.
    pub fn comparison(&self) -> Compare {
        self.compare.clone().unwrap_or(Compare {
            subject: Subject::Arms,
            subjects: None,
            against: Against::BaseArm {},
            metric: Some(Metric::MeanDiff),
            metrics: None,
            score_field: None,
        })
    }

    /// The field the comparison scores with: the plan's, else `score` for steps and the primary
    /// metric for arms.
    pub fn score_field(&self) -> String {
        let compare = self.comparison();
        compare
            .score_field
            .unwrap_or_else(|| match compare.subject {
                Subject::Arms => self.primary_metric.clone(),
                Subject::Steps => "score".to_string(),
            })
    }

    /// The fields a step answers that a comparison can score with: a custom step's schema
    /// fields, the judge step's metrics; none for the draft step.
    fn scored_fields(step: &Step) -> Vec<String> {
        match step.kind.as_str() {
            "custom" => step.fields(),
            "judge" => step.metrics.clone(),
            _ => Vec::new(),
        }
    }

    /// The arms or steps the comparison ranks, in plan order unless the plan lists them.
    pub fn compare_subjects(&self) -> Vec<String> {
        let compare = self.comparison();
        if let Some(listed) = compare.subjects {
            return listed;
        }
        let field = self.score_field();
        match compare.subject {
            Subject::Arms => self.arms.iter().skip(1).map(|arm| arm.id.clone()).collect(),
            Subject::Steps => self
                .steps
                .iter()
                .filter(|step| Self::scored_fields(step).contains(&field))
                .filter(|step| !matches!(&compare.against, Against::Step { step: s } if s == &step.name))
                .map(|step| step.name.clone())
                .collect(),
        }
    }

    pub fn dataset_dir(&self) -> PathBuf {
        crate::state::expand_user(&self.dataset)
    }

    /// Every problem the plan has by itself; the dataset's are `dataset::load`'s.
    pub fn check(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        if self.question.trim().is_empty() {
            problems.push(problem(
                "missing_question",
                "the plan needs the question it answers",
            ));
        }
        if self.pilot_items == 0 {
            problems.push(problem(
                "invalid_pilot_items",
                "pilot_items must be at least 1, so a pilot checks answers before the full run",
            ));
        }
        if !absolute(&self.dataset) {
            problems.push(problem(
                "relative_path",
                format!(
                    "dataset {:?} must be an absolute path or start with ~/",
                    self.dataset
                ),
            ));
        }
        self.check_arms(&mut problems);
        self.check_steps(&mut problems);
        self.check_exceptions(&mut problems);
        self.check_compare(&mut problems);
        self.check_descriptions(&mut problems);
        problems
    }

    /// `data_source` and each arm's `description`, when given, are one line of words.
    fn check_descriptions(&self, problems: &mut Vec<Problem>) {
        let named = std::iter::once(("data_source".to_string(), &self.data_source)).chain(
            self.arms
                .iter()
                .map(|arm| (format!("arm {}'s description", arm.id), &arm.description)),
        );
        for (what, text) in named {
            let Some(text) = text else { continue };
            if text.trim().is_empty() || text.contains('\n') {
                problems.push(problem(
                    "invalid_description",
                    format!("{what} must be one line of words, or left out"),
                ));
            } else if text.chars().count() > DESCRIPTION_CHARS {
                problems.push(problem(
                    "invalid_description",
                    format!("{what} must be at most {DESCRIPTION_CHARS} characters"),
                ));
            }
        }
    }

    /// The problems with the plan's `compare` block alone, which `experiment-compare` checks a
    /// finished experiment's new block with.
    pub fn compare_problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        self.check_compare(&mut problems);
        problems
    }

    fn check_compare(&self, problems: &mut Vec<Problem>) {
        let Some(compare) = &self.compare else {
            return;
        };
        let subject = match compare.subject {
            Subject::Arms => "arms",
            Subject::Steps => "steps",
        };
        let all = applicable(compare.subject, &compare.against);
        let named: Vec<Metric> = compare
            .metric
            .iter()
            .chain(compare.metrics.iter().flatten())
            .copied()
            .collect();
        if named.is_empty() {
            problems.push(problem(
                "missing_compare_metric",
                "compare needs metric or metrics: the measure the user's goal asks for",
            ));
        }
        let mut reported = HashSet::new();
        for metric in named.iter().filter(|metric| !all.contains(metric)) {
            if reported.insert(*metric) {
                problems.push(problem(
                    "compare_mismatch",
                    format!(
                        "compare ranks {subject} against {} by {}, which a result can't \
                         compute; it computes {COMPARISONS}",
                        compare.against.kind(),
                        metric.name()
                    ),
                ));
            }
        }
        if let Some(listed) = &compare.metrics {
            let unique: HashSet<&Metric> = listed.iter().collect();
            if listed.is_empty() || unique.len() != listed.len() {
                problems.push(problem(
                    "invalid_compare_metrics",
                    "compare metrics must list at least one metric, each once",
                ));
            }
            if let Some(metric) = compare.metric
                && !listed.contains(&metric)
            {
                problems.push(problem(
                    "invalid_compare_metrics",
                    format!(
                        "compare metric {} is the default, so metrics must list it",
                        metric.name()
                    ),
                ));
            }
        }
        let field = self.score_field();
        if !is_name(&field) {
            problems.push(problem(
                "unknown_score_field",
                format!(
                    "compare score_field {field:?} must be a lowercase field name, \
                     {NOT_OBJECT_MEMBER}"
                ),
            ));
        }
        let subjects = self.compare_subjects();
        if subjects.is_empty() {
            problems.push(problem(
                "no_compare_subjects",
                format!(
                    "compare ranks nothing: list subjects, or set score_field to a field the \
                     steps answer (it is {field})"
                ),
            ));
        }
        let mut seen = HashSet::new();
        for subject in &subjects {
            if !seen.insert(subject) {
                problems.push(problem(
                    "invalid_compare_subject",
                    format!("compare lists {subject} twice"),
                ));
            }
            match compare.subject {
                Subject::Arms => self.check_arm_subject(subject, problems),
                Subject::Steps => self.check_step_subject(subject, &field, problems),
            }
        }
        if compare.subject == Subject::Arms
            && let Some(judge) = self.judge()
            && !judge.metrics.contains(&field)
        {
            problems.push(problem(
                "unknown_score_field",
                format!(
                    "compare scores arms on {field}, which isn't one of the judge step's \
                     metrics: {}",
                    judge.metrics.join(", ")
                ),
            ));
        }
        match &compare.against {
            Against::BaseArm {} => {}
            Against::KnownOrder { order } => self.check_known_order(order, problems),
            Against::Labels { field } => {
                if !is_name(field) {
                    problems.push(problem(
                        "invalid_compare_reference",
                        format!(
                            "compare against labels needs the answers field holding each \
                             item's correct score; {field:?} is not a field name (lowercase, \
                             {NOT_OBJECT_MEMBER})"
                        ),
                    ));
                }
            }
            Against::Step { step } => {
                let scores = self
                    .steps
                    .iter()
                    .find(|s| &s.name == step)
                    .is_some_and(|s| Self::scored_fields(s).contains(&field));
                if !scores || subjects.contains(step) {
                    problems.push(problem(
                        "invalid_compare_reference",
                        format!(
                            "compare against step {step} needs a custom or judge step that \
                             answers {field} and isn't itself ranked"
                        ),
                    ));
                }
            }
        }
    }

    fn check_arm_subject(&self, subject: &str, problems: &mut Vec<Problem>) {
        let base = self.arms.first().map(|arm| arm.id.as_str());
        if Some(subject) == base {
            problems.push(problem(
                "invalid_compare_subject",
                format!("compare ranks arms against the base arm {subject}, so it can't rank it"),
            ));
        } else if !self.arms.iter().any(|arm| arm.id == subject) {
            problems.push(problem(
                "unknown_compare_subject",
                format!("compare lists {subject}, but there is no arm {subject}"),
            ));
        }
    }

    fn check_step_subject(&self, subject: &str, field: &str, problems: &mut Vec<Problem>) {
        let Some(step) = self.steps.iter().find(|step| step.name == subject) else {
            problems.push(problem(
                "unknown_compare_subject",
                format!("compare lists {subject}, but there is no step {subject}"),
            ));
            return;
        };
        if step.kind == "draft" {
            problems.push(problem(
                "invalid_compare_subject",
                format!("compare ranks steps that score arms; {subject} is the draft step"),
            ));
        } else if !Self::scored_fields(step).iter().any(|known| known == field) {
            problems.push(problem(
                "unknown_score_field",
                format!(
                    "compare scores step {subject} on {field}, but it answers only {}",
                    Self::scored_fields(step).join(", ")
                ),
            ));
        }
    }

    fn check_known_order(&self, order: &[Vec<String>], problems: &mut Vec<Problem>) {
        let listed: Vec<&String> = order.iter().flatten().collect();
        let unique: HashSet<&String> = listed.iter().copied().collect();
        let arms: HashSet<&String> = self.arms.iter().map(|arm| &arm.id).collect();
        let reason = if order.len() < 2 || order.iter().any(Vec::is_empty) {
            Some("needs at least two rungs, none empty".to_string())
        } else if unique.len() != listed.len() {
            Some("lists an arm twice".to_string())
        } else if let Some(unknown) = listed.iter().find(|arm| !arms.contains(*arm)) {
            Some(format!("lists {unknown}, which is no arm"))
        } else if unique.len() != arms.len() {
            Some("must list every arm once".to_string())
        } else {
            None
        };
        if let Some(reason) = reason {
            problems.push(problem(
                "invalid_known_order",
                format!(
                    "compare's known order, best first with tied arms in one list such as \
                     [[\"verbatim\", \"paraphrase\"], [\"partial\"]], {reason}"
                ),
            ));
        }
    }

    fn check_arms(&self, problems: &mut Vec<Problem>) {
        if self.arms.len() < 2 {
            problems.push(problem(
                "too_few_arms",
                "the plan needs a base arm and at least one arm to compare with it",
            ));
        }
        if self.arms.len() > 26 {
            problems.push(problem(
                "too_many_arms",
                "judges label answers A to Z, so a plan has at most 26 arms",
            ));
        }
        let mut seen = HashSet::new();
        for arm in &self.arms {
            if !is_id(&arm.id) {
                problems.push(problem(
                    "invalid_arm_id",
                    format!(
                        "arm id {:?} must be 1 to 128 letters, digits, _, ., or -, starting with \
                         a letter or digit, {NOT_OBJECT_MEMBER}",
                        arm.id
                    ),
                ));
            }
            if !seen.insert(arm.id.as_str()) {
                problems.push(problem(
                    "duplicate_arm",
                    format!("arm {} is listed twice", arm.id),
                ));
            }
            if let Some(dir) = &arm.skill_dir
                && !absolute(dir)
            {
                problems.push(problem(
                    "relative_path",
                    format!(
                        "arm {} skill_dir {dir:?} must be an absolute path or start with ~/",
                        arm.id
                    ),
                ));
            }
        }
    }

    fn check_steps(&self, problems: &mut Vec<Problem>) {
        let mut seen: Vec<&Step> = Vec::new();
        for step in &self.steps {
            self.check_step(step, &seen, problems);
            seen.push(step);
        }
        for kind in ["draft", "judge"] {
            let count = self.steps.iter().filter(|step| step.kind == kind).count();
            if count != 1 {
                problems.push(problem(
                    if kind == "draft" {
                        "draft_step_count"
                    } else {
                        "judge_step_count"
                    },
                    format!("the plan needs exactly one {kind} step; it has {count}"),
                ));
            }
        }
        let position = |kind: &str| self.steps.iter().position(|step| step.kind == kind);
        if let (Some(draft), Some(judge)) = (position("draft"), position("judge"))
            && judge < draft
        {
            problems.push(problem(
                "judge_before_draft",
                "the judge step judges the draft step's answers, so it must come after it",
            ));
        }
        if let Some(judge) = self.judge()
            && !judge.metrics.contains(&self.primary_metric)
        {
            problems.push(problem(
                "unknown_primary_metric",
                format!(
                    "primary_metric {:?} must be one of the judge step's metrics: {}",
                    self.primary_metric,
                    judge.metrics.join(", ")
                ),
            ));
        }
    }

    fn check_step(&self, step: &Step, earlier: &[&Step], problems: &mut Vec<Problem>) {
        let name = &step.name;
        if !is_name(name) || name == "item" || name == "answer" {
            problems.push(problem(
                "invalid_step_name",
                format!(
                    "step name {name:?} must be lowercase letters, digits, and _, starting with a \
                     letter, not item or answer, {NOT_OBJECT_MEMBER}"
                ),
            ));
        }
        if earlier.iter().any(|other| &other.name == name) {
            problems.push(problem(
                "duplicate_step",
                format!("step {name} is listed twice"),
            ));
        }
        if !matches!(step.kind.as_str(), "draft" | "judge" | "custom") {
            problems.push(problem(
                "unknown_step_type",
                format!(
                    "step {name} has type {:?}; use draft, judge, or custom",
                    step.kind
                ),
            ));
        }
        if Provider::parse(&step.provider).is_none() {
            problems.push(problem(
                "unknown_provider",
                format!(
                    "step {name} provider {:?} must be claude, codex, devin, or cursor",
                    step.provider
                ),
            ));
        }
        if step.model.trim().is_empty() {
            problems.push(problem(
                "missing_model",
                format!("step {name} needs the model its provider runs"),
            ));
        }
        // A tool-using step runs each call in a Smol machine; `super::check` checks the sandbox
        // runtime it needs.
        if step.tools && step.kind == "judge" {
            problems.push(problem(
                "tools_not_for_judge",
                format!(
                    "step {name}: judges run tool-free; only draft and custom steps may set \
                     \"tools\": true"
                ),
            ));
        }
        if step.tools
            && Provider::parse(&step.provider)
                .is_some_and(|provider| !super::vm::supports(provider))
        {
            problems.push(problem(
                "tools_provider_unsupported",
                format!(
                    "step {name} uses tools with {}; tool-using steps run only devin in a Smol VM \
                     for now, so use provider devin or set \"tools\": false",
                    step.provider
                ),
            ));
        }
        if step.kind == "judge" {
            if step.prompt.is_some() || step.schema.is_some() {
                problems.push(problem(
                    "field_not_for_step",
                    format!("step {name}: a judge step builds its own prompt and schema"),
                ));
            }
            if step.judges.unwrap_or(0) == 0 {
                problems.push(problem(
                    "invalid_judges",
                    format!(
                        "step {name} needs judges: how many judge calls each item gets, at least 1"
                    ),
                ));
            }
            let unique: HashSet<&String> = step.metrics.iter().collect();
            if step.metrics.is_empty()
                || unique.len() != step.metrics.len()
                || step.metrics.iter().any(|metric| !is_name(metric))
            {
                problems.push(problem(
                    "invalid_metrics",
                    format!(
                        "step {name} needs metrics: distinct lowercase names such as reasoning, \
                         {NOT_OBJECT_MEMBER}"
                    ),
                ));
            }
        } else if step.judges.is_some() || !step.metrics.is_empty() {
            problems.push(problem(
                "field_not_for_step",
                format!("step {name}: judges and metrics belong to the judge step"),
            ));
        }
        if step.kind == "custom" {
            if step.template().trim().is_empty() {
                problems.push(problem(
                    "missing_prompt",
                    format!("custom step {name} needs a prompt"),
                ));
            }
            if step.schema.is_none() {
                problems.push(problem(
                    "invalid_schema",
                    format!("custom step {name} needs the schema of its answer"),
                ));
            }
        }
        if let Some(schema) = &step.schema
            && schema_fields(schema).is_empty()
        {
            problems.push(problem(
                "invalid_schema",
                format!("step {name} schema must be an object schema with at least one property"),
            ));
        }
        for (source, field) in placeholders(step.template()) {
            self.check_placeholder(name, &source, &field, earlier, problems);
        }
    }

    fn check_placeholder(
        &self,
        name: &str,
        source: &str,
        field: &str,
        earlier: &[&Step],
        problems: &mut Vec<Problem>,
    ) {
        let found = earlier.iter().find(|step| step.name == source);
        let (code, message) = match (source, found) {
            ("item", _) => return,
            ("answer", _) if self.exception("hidden_answers") => return,
            ("answer", _) => (
                "answer_before_judging",
                format!(
                    "step {name} uses {{{{answer.{field}}}}}, but only judge steps see \
                     answers/<id>.json; add a hidden_answers exception with a reason to allow it"
                ),
            ),
            (_, None) if self.steps.iter().any(|step| step.name == source) => (
                "placeholder_not_earlier",
                format!(
                    "step {name} uses {{{{{source}.{field}}}}}, but step {source} comes after it"
                ),
            ),
            (_, None) => (
                "unknown_placeholder",
                format!("step {name} uses {{{{{source}.{field}}}}}, but there is no step {source}"),
            ),
            (_, Some(step)) if step.kind == "judge" => (
                "placeholder_names_judge",
                format!(
                    "step {name} uses {{{{{source}.{field}}}}}, but a judge step's answer covers \
                     every arm; name a draft or custom step"
                ),
            ),
            (_, Some(step)) if !step.fields().iter().any(|known| known == field) => (
                "unknown_placeholder_field",
                format!(
                    "step {name} uses {{{{{source}.{field}}}}}, but step {source} answers only {}",
                    step.fields().join(", ")
                ),
            ),
            (_, Some(_)) => return,
        };
        problems.push(problem(code, message));
    }

    fn check_exceptions(&self, problems: &mut Vec<Problem>) {
        let mut seen = HashSet::new();
        for exception in &self.safeguards.exceptions {
            let safeguard = exception.safeguard.as_str();
            if !SAFEGUARDS.contains(&safeguard) {
                problems.push(problem(
                    "unknown_safeguard",
                    format!(
                        "{safeguard:?} is not a safeguard a plan may turn off; those are {}",
                        SAFEGUARDS.join(", ")
                    ),
                ));
            }
            if exception.reason.trim().is_empty() {
                problems.push(problem(
                    "exception_without_reason",
                    format!("the exception to {safeguard} needs a written reason"),
                ));
            }
            if !seen.insert(safeguard) {
                problems.push(problem(
                    "duplicate_exception",
                    format!("{safeguard} has more than one exception"),
                ));
            }
        }
    }

    /// Each arm's `SKILL.md` text, or none for an arm without a skill.
    pub fn read_skills(&self) -> Result<BTreeMap<String, Option<String>>, Vec<Problem>> {
        let mut skills = BTreeMap::new();
        let mut problems = Vec::new();
        for arm in &self.arms {
            let Some(dir) = &arm.skill_dir else {
                skills.insert(arm.id.clone(), None);
                continue;
            };
            let path = crate::state::expand_user(dir).join("SKILL.md");
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    skills.insert(arm.id.clone(), Some(text));
                }
                Err(error) => problems.push(problem(
                    "missing_skill",
                    format!("arm {} has no readable {}: {error}", arm.id, path.display()),
                )),
            }
        }
        if problems.is_empty() {
            Ok(skills)
        } else {
            Err(problems)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_schema_with_no_required_requires_every_field_as_golem_reads_it() {
        let step: Step = serde_json::from_value(json!({
            "name": "closeness", "type": "custom", "provider": "codex", "model": "m",
            "schema": {"type": "object", "properties": {"closeness": {"type": "number"}}},
        }))
        .unwrap();
        assert_eq!(step.answer_schema()["required"], json!(["closeness"]));
        // So Codex's strict schema keeps it a number, not a field it may leave null.
        let strict = golem_eval::judges::inference::codex_strict_schema(&step.answer_schema());
        assert_eq!(strict["properties"]["closeness"]["type"], json!("number"));
    }

    fn valid() -> Value {
        json!({
            "question": "Do labeled examples help drafts reach the point?",
            "dataset": "/data",
            "split": "tune",
            "arms": [
                {"id": "base", "skill_dir": "/skills/base"},
                {"id": "labeled", "skill_dir": "~/skills/labeled"},
            ],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m"},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 2, "metrics": ["reasoning", "wording"]},
                {"name": "grade", "type": "custom", "provider": "claude", "model": "m",
                 "prompt": "Point: {{draft.reply}} in {{item.situation}}",
                 "schema": {"type": "object", "properties": {"asks": {"type": "boolean"}}}},
            ],
            "primary_metric": "reasoning",
            "pilot_items": 1,
        })
    }

    /// The valid plan with each `(JSON pointer, value)` set.
    fn with(edits: &[(&str, Value)]) -> Value {
        let mut plan = valid();
        for (pointer, value) in edits {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            match plan.pointer_mut(parent).unwrap() {
                Value::Object(map) => {
                    map.insert(key.to_string(), value.clone());
                }
                Value::Array(items) => items[key.parse::<usize>().unwrap()] = value.clone(),
                _ => panic!("{pointer} is inside a scalar"),
            }
        }
        plan
    }

    fn codes(plan: &Value) -> Vec<&'static str> {
        Plan::parse(plan)
            .unwrap()
            .check()
            .into_iter()
            .map(|found| found.code)
            .collect()
    }

    fn step(name: &str, kind: &str) -> Value {
        json!({"name": name, "type": kind, "provider": "devin", "model": "m"})
    }

    fn judge() -> Value {
        json!({"name": "judge", "type": "judge", "provider": "devin", "model": "m",
               "judges": 1, "metrics": ["reasoning"]})
    }

    #[test]
    fn a_valid_plan_has_no_problems() {
        assert_eq!(codes(&valid()), Vec::<&str>::new());
    }

    /// Where the items came from and how each arm was made are optional one-line words, so plans
    /// saved before they existed still load.
    #[test]
    fn the_data_source_and_arm_descriptions_are_one_line_when_given() {
        let described = with(&[
            ("/data_source", json!("your review comments on acme/api")),
            ("/arms/0/description", json!("the skill as installed")),
        ]);
        let plan = Plan::parse(&described).unwrap();
        assert_eq!(
            plan.data_source.as_deref(),
            Some("your review comments on acme/api")
        );
        assert_eq!(
            plan.arms[0].description.as_deref(),
            Some("the skill as installed")
        );
        assert_eq!(codes(&described), Vec::<&str>::new());
        assert!(Plan::parse(&valid()).unwrap().data_source.is_none());
        let blank = with(&[
            ("/data_source", json!("  ")),
            ("/arms/1/description", json!("a\nb")),
        ]);
        assert_eq!(
            codes(&blank),
            ["invalid_description", "invalid_description"]
        );
        let long = with(&[(
            "/arms/1/description",
            json!("x".repeat(DESCRIPTION_CHARS + 1)),
        )]);
        assert_eq!(codes(&long), ["invalid_description"]);
    }

    #[test]
    fn cursor_drafts_and_judges_but_not_with_tools() {
        let cursor = with(&[
            ("/steps/0/provider", json!("cursor")),
            ("/steps/0/model", json!("gemini-4-neon")),
            ("/steps/1/provider", json!("cursor")),
        ]);
        assert_eq!(codes(&cursor), Vec::<&str>::new());
        let tools = with(&[
            ("/steps/0/provider", json!("cursor")),
            ("/steps/0/tools", json!(true)),
        ]);
        assert_eq!(codes(&tools), ["tools_provider_unsupported"]);
    }

    #[test]
    fn ids_and_names_every_javascript_object_has_are_refused() {
        for member in OBJECT_MEMBERS {
            assert!(!is_id(member) && !is_name(member), "{member}");
        }
        assert!(is_id("toStrings") && is_id("Constructor") && is_name("constructors"));
        for (code, plan) in [
            ("invalid_arm_id", with(&[("/arms/1/id", json!("toString"))])),
            ("invalid_arm_id", with(&[("/arms/1/id", json!("valueOf"))])),
            (
                "invalid_step_name",
                with(&[("/steps/2/name", json!("constructor"))]),
            ),
            (
                "invalid_metrics",
                with(&[("/steps/1/metrics", json!(["reasoning", "constructor"]))]),
            ),
        ] {
            let found = Plan::parse(&plan).unwrap().check();
            assert_eq!(
                found.iter().map(|p| p.code).collect::<Vec<_>>(),
                [code],
                "{found:?}"
            );
            assert!(found[0].message.contains(NOT_OBJECT_MEMBER), "{found:?}");
        }
    }

    #[test]
    fn an_unknown_key_or_a_wrong_type_is_an_invalid_plan() {
        let found = Plan::parse(&with(&[("/arms/0/skill", json!("x"))])).unwrap_err();
        assert_eq!(found.code, "invalid_plan");
        assert!(found.message.contains("unknown field `skill`"), "{found}");
        let found = Plan::parse(&with(&[("/pilot_items", json!(-1))])).unwrap_err();
        assert_eq!(found.code, "invalid_plan");
    }

    #[test]
    fn each_problem_has_its_own_code() {
        let custom = |prompt: &str| {
            json!({"name": "grade", "type": "custom", "provider": "devin", "model": "m",
                   "prompt": prompt, "schema": {"type": "object", "properties": {"x": {}}}})
        };
        let cases: Vec<(&str, Value)> = vec![
            ("missing_question", with(&[("/question", json!(" "))])),
            ("invalid_pilot_items", with(&[("/pilot_items", json!(0))])),
            ("relative_path", with(&[("/dataset", json!("data"))])),
            (
                "relative_path",
                with(&[("/arms/1/skill_dir", json!("skills/x"))]),
            ),
            ("too_few_arms", with(&[("/arms", json!([{"id": "base"}]))])),
            (
                "too_many_arms",
                with(&[(
                    "/arms",
                    json!(
                        (0..27)
                            .map(|n| json!({"id": format!("a{n}")}))
                            .collect::<Vec<_>>()
                    ),
                )]),
            ),
            ("invalid_arm_id", with(&[("/arms/1/id", json!("../up"))])),
            ("duplicate_arm", with(&[("/arms/1/id", json!("base"))])),
            (
                "invalid_step_name",
                with(&[("/steps/2/name", json!("Grade"))]),
            ),
            (
                "invalid_step_name",
                with(&[("/steps/2/name", json!("item"))]),
            ),
            ("duplicate_step", with(&[("/steps/2/name", json!("judge"))])),
            (
                "unknown_step_type",
                with(&[("/steps/2/type", json!("vote"))]),
            ),
            (
                "unknown_provider",
                with(&[("/steps/0/provider", json!("wandb"))]),
            ),
            ("missing_model", with(&[("/steps/0/model", json!(""))])),
            (
                "tools_not_for_judge",
                with(&[("/steps/1/tools", json!(true))]),
            ),
            (
                "tools_provider_unsupported",
                with(&[("/steps/2/tools", json!(true))]),
            ),
            ("draft_step_count", with(&[("/steps", json!([judge()]))])),
            (
                "draft_step_count",
                with(&[(
                    "/steps",
                    json!([step("draft", "draft"), step("again", "draft"), judge()]),
                )]),
            ),
            (
                "judge_step_count",
                with(&[("/steps", json!([step("draft", "draft")]))]),
            ),
            (
                "judge_before_draft",
                with(&[("/steps", json!([judge(), step("draft", "draft")]))]),
            ),
            ("invalid_judges", with(&[("/steps/1/judges", json!(0))])),
            ("invalid_metrics", with(&[("/steps/1/metrics", json!([]))])),
            (
                "invalid_metrics",
                with(&[("/steps/1/metrics", json!(["reasoning", "reasoning"]))]),
            ),
            (
                "unknown_primary_metric",
                with(&[("/primary_metric", json!("tone"))]),
            ),
            ("field_not_for_step", with(&[("/steps/0/judges", json!(2))])),
            (
                "field_not_for_step",
                with(&[("/steps/1/prompt", json!("x"))]),
            ),
            ("missing_prompt", with(&[("/steps/2/prompt", json!(" "))])),
            (
                "invalid_schema",
                with(&[("/steps/2/schema", json!({"type": "object"}))]),
            ),
            (
                "unknown_placeholder",
                with(&[("/steps/2", custom("{{nope.x}}"))]),
            ),
            (
                "unknown_placeholder_field",
                with(&[("/steps/2", custom("{{draft.point}}"))]),
            ),
            (
                "placeholder_names_judge",
                with(&[("/steps/2", custom("{{judge.reasoning}}"))]),
            ),
            (
                "placeholder_not_earlier",
                with(&[(
                    "/steps",
                    json!([custom("{{draft.reply}}"), step("draft", "draft"), judge()]),
                )]),
            ),
            (
                "answer_before_judging",
                with(&[("/steps/2", custom("{{answer.real}}"))]),
            ),
            (
                "answer_before_judging",
                with(&[("/steps/0/prompt", json!("The point is {{answer.real}}"))]),
            ),
            (
                "unknown_safeguard",
                with(&[(
                    "/safeguards",
                    json!({"exceptions": [{"safeguard": "vm", "reason": "r"}]}),
                )]),
            ),
            (
                "exception_without_reason",
                with(&[(
                    "/safeguards",
                    json!({"exceptions": [{"safeguard": "fixed_split", "reason": " "}]}),
                )]),
            ),
            (
                "duplicate_exception",
                with(&[(
                    "/safeguards",
                    json!({"exceptions": [{"safeguard": "item_at", "reason": "a"},
                                          {"safeguard": "item_at", "reason": "b"}]}),
                )]),
            ),
        ];
        for (code, plan) in cases {
            let found = codes(&plan);
            assert!(found.contains(&code), "expected {code}, found {found:?}");
        }
    }

    /// A judge study: three fixture arms, a quality ladder, scored by two custom judge steps
    /// and the judge step, all on `closeness`.
    fn study(compare: Value) -> Value {
        let judge_step = |name: &str| {
            json!({"name": name, "type": "custom", "provider": "devin", "model": name,
                   "prompt": "Score {{draft.reply}}",
                   "schema": {"type": "object", "properties": {"closeness": {}, "why": {}}}})
        };
        with(&[
            (
                "/arms",
                json!([{"id": "worst"}, {"id": "best"}, {"id": "same"}, {"id": "mid"}]),
            ),
            (
                "/steps",
                json!([
                    step("draft", "draft"),
                    {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                     "judges": 1, "metrics": ["closeness"]},
                    judge_step("j_a"),
                    judge_step("j_b"),
                ]),
            ),
            ("/primary_metric", json!("closeness")),
            ("/compare", compare),
        ])
    }

    fn ladder() -> Value {
        json!({"kind": "known_order", "order": [["best", "same"], ["mid"], ["worst"]]})
    }

    #[test]
    fn a_plan_without_compare_ranks_arms_against_the_base() {
        let plan = Plan::parse(&valid()).unwrap();
        assert_eq!(plan.comparison().subject, Subject::Arms);
        assert_eq!(plan.comparison().against, Against::BaseArm {});
        assert_eq!(
            plan.comparison().resolved_metrics(),
            (vec![Metric::MeanDiff], Metric::MeanDiff)
        );
        assert_eq!(plan.score_field(), "reasoning");
        assert_eq!(plan.compare_subjects(), ["labeled"]);
    }

    #[test]
    fn a_judge_study_ranks_every_step_that_answers_the_score_field() {
        let compare = json!({"subject": "steps", "against": ladder(),
                             "metric": "pairwise_order", "score_field": "closeness"});
        let plan = Plan::parse(&study(compare)).unwrap();
        assert_eq!(plan.check(), Vec::<Problem>::new());
        assert_eq!(plan.compare_subjects(), ["judge", "j_a", "j_b"]);
        let against_j_b = json!({"subject": "steps", "against": {"kind": "step", "step": "j_b"},
                                 "metric": "agreement", "score_field": "closeness"});
        let plan = Plan::parse(&study(against_j_b)).unwrap();
        assert_eq!(plan.check(), Vec::<Problem>::new());
        assert_eq!(plan.compare_subjects(), ["judge", "j_a"]);
    }

    #[test]
    fn the_goal_picks_the_metrics_and_without_a_list_every_applicable_one_is_computed() {
        let only = json!({"subject": "steps", "against": ladder(), "metric": "separation",
                          "score_field": "closeness"});
        let plan = Plan::parse(&study(only)).unwrap();
        assert_eq!(plan.check(), Vec::<Problem>::new());
        assert_eq!(
            plan.comparison().resolved_metrics(),
            (
                vec![
                    Metric::Separation,
                    Metric::PairwiseOrder,
                    Metric::RankCorrelation,
                    Metric::ExactOrder
                ],
                Metric::Separation
            )
        );
        let listed = json!({"subject": "steps", "against": {"kind": "labels", "field": "gold"},
                            "metrics": ["agreement", "mean_abs_error"],
                            "score_field": "closeness"});
        let plan = Plan::parse(&study(listed)).unwrap();
        assert_eq!(plan.check(), Vec::<Problem>::new());
        assert_eq!(
            plan.comparison().resolved_metrics(),
            (
                vec![Metric::Agreement, Metric::MeanAbsError],
                Metric::Agreement
            )
        );
    }

    #[test]
    fn each_compare_problem_has_its_own_code() {
        let steps = |against: Value, metric: &str, extra: &[(&str, Value)]| {
            let mut compare = json!({"subject": "steps", "against": against, "metric": metric,
                                     "score_field": "closeness"});
            for (key, value) in extra {
                compare[key] = value.clone();
            }
            study(compare)
        };
        let order = |order: Value| json!({"kind": "known_order", "order": order});
        let cases: Vec<(&str, Value)> = vec![
            (
                "compare_mismatch",
                steps(json!({"kind": "base_arm"}), "mean_diff", &[]),
            ),
            ("compare_mismatch", steps(ladder(), "agreement", &[])),
            (
                "compare_mismatch",
                steps(json!({"kind": "labels", "field": "gold"}), "mean_diff", &[]),
            ),
            (
                "compare_mismatch",
                steps(
                    ladder(),
                    "separation",
                    &[("metrics", json!(["separation", "correlation"]))],
                ),
            ),
            (
                "missing_compare_metric",
                study(json!({"subject": "steps", "against": ladder(), "score_field": "closeness"})),
            ),
            (
                "invalid_compare_metrics",
                steps(
                    ladder(),
                    "separation",
                    &[("metrics", json!(["pairwise_order", "pairwise_order"]))],
                ),
            ),
            (
                "invalid_compare_metrics",
                steps(
                    ladder(),
                    "separation",
                    &[("metrics", json!(["pairwise_order"]))],
                ),
            ),
            (
                "compare_mismatch",
                study(json!({"subject": "arms", "against": ladder(), "metric": "pairwise_order"})),
            ),
            (
                "unknown_compare_subject",
                steps(ladder(), "pairwise_order", &[("subjects", json!(["j_c"]))]),
            ),
            (
                "invalid_compare_subject",
                steps(
                    ladder(),
                    "pairwise_order",
                    &[("subjects", json!(["draft"]))],
                ),
            ),
            (
                "invalid_compare_subject",
                steps(
                    ladder(),
                    "pairwise_order",
                    &[("subjects", json!(["j_a", "j_a"]))],
                ),
            ),
            (
                "invalid_compare_subject",
                study(json!({"subject": "arms", "subjects": ["worst"],
                             "against": {"kind": "base_arm"}, "metric": "mean_diff"})),
            ),
            (
                "unknown_compare_subject",
                study(json!({"subject": "arms", "subjects": ["nope"],
                             "against": {"kind": "base_arm"}, "metric": "mean_diff"})),
            ),
            (
                "unknown_score_field",
                study(json!({"subject": "arms", "against": {"kind": "base_arm"},
                             "metric": "mean_diff", "score_field": "tone"})),
            ),
            (
                "unknown_score_field",
                steps(
                    ladder(),
                    "pairwise_order",
                    &[
                        ("subjects", json!(["j_a"])),
                        ("score_field", json!("why_not")),
                    ],
                ),
            ),
            (
                "no_compare_subjects",
                steps(
                    ladder(),
                    "pairwise_order",
                    &[("score_field", json!("score"))],
                ),
            ),
            (
                "invalid_known_order",
                steps(
                    order(json!([["best", "same", "mid", "worst"]])),
                    "pairwise_order",
                    &[],
                ),
            ),
            (
                "invalid_known_order",
                steps(
                    order(json!([["best"], [], ["same", "mid", "worst"]])),
                    "pairwise_order",
                    &[],
                ),
            ),
            (
                "invalid_known_order",
                steps(
                    order(json!([["best", "same"], ["mid", "best"], ["worst"]])),
                    "pairwise_order",
                    &[],
                ),
            ),
            (
                "invalid_known_order",
                steps(
                    order(json!([["best", "same"], ["mid"], ["nope"]])),
                    "pairwise_order",
                    &[],
                ),
            ),
            (
                "invalid_known_order",
                steps(
                    order(json!([["best", "same"], ["mid"]])),
                    "pairwise_order",
                    &[],
                ),
            ),
            (
                "invalid_compare_reference",
                steps(
                    json!({"kind": "labels", "field": "Real Score"}),
                    "agreement",
                    &[],
                ),
            ),
            (
                "invalid_compare_reference",
                steps(json!({"kind": "step", "step": "draft"}), "agreement", &[]),
            ),
            (
                "invalid_compare_reference",
                steps(
                    json!({"kind": "step", "step": "j_b"}),
                    "agreement",
                    &[("subjects", json!(["j_a", "j_b"]))],
                ),
            ),
        ];
        for (code, plan) in cases {
            let found = codes(&plan);
            assert!(
                found.contains(&code),
                "expected {code}, found {found:?} in {plan}"
            );
        }
        let unknown = study(json!({"subject": "steps", "against": ladder(),
                                   "metric": "pairwise_order", "by": "x"}));
        assert_eq!(Plan::parse(&unknown).unwrap_err().code, "invalid_plan");
        let unknown_kind = steps(json!({"kind": "vibes"}), "agreement", &[]);
        assert_eq!(Plan::parse(&unknown_kind).unwrap_err().code, "invalid_plan");
        let extra_key = steps(
            json!({"kind": "base_arm", "arm": "worst"}),
            "mean_diff",
            &[],
        );
        assert_eq!(Plan::parse(&extra_key).unwrap_err().code, "invalid_plan");
    }

    #[test]
    fn devin_draft_and_custom_steps_may_use_tools() {
        let plan = with(&[
            ("/steps/0/tools", json!(true)),
            ("/steps/2/provider", json!("devin")),
            ("/steps/2/tools", json!(true)),
        ]);
        assert_eq!(codes(&plan), Vec::<&str>::new());
    }

    #[test]
    fn a_written_exception_lets_a_step_see_answers_and_a_blank_one_doesnt() {
        let oracle = |reason: &str| {
            with(&[
                ("/steps/0/prompt", json!("The point is {{answer.real}}")),
                (
                    "/safeguards",
                    json!({"exceptions": [{"safeguard": "hidden_answers", "reason": reason}]}),
                ),
            ])
        };
        assert_eq!(codes(&oracle("oracle test")), Vec::<&str>::new());
        let plan = Plan::parse(&oracle("")).unwrap();
        assert!(!plan.exception("hidden_answers"));
        assert_eq!(
            codes(&oracle("")),
            ["answer_before_judging", "exception_without_reason"]
        );
    }

    #[test]
    fn skills_are_read_from_each_arms_folder_and_a_missing_one_is_named() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("labeled")).unwrap();
        std::fs::write(folder.path().join("labeled/SKILL.md"), "Label it.\n").unwrap();
        let root = folder.path().display();
        let plan = Plan::parse(&with(&[(
            "/arms",
            json!([{"id": "base"}, {"id": "labeled", "skill_dir": format!("{root}/labeled")}]),
        )]))
        .unwrap();
        let skills = plan.read_skills().unwrap();
        assert_eq!(skills["base"], None);
        assert_eq!(skills["labeled"].as_deref(), Some("Label it.\n"));
        let plan = Plan::parse(&with(&[(
            "/arms/1/skill_dir",
            json!(format!("{root}/gone")),
        )]))
        .unwrap();
        let problems = plan.read_skills().unwrap_err();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().all(|p| p.code == "missing_skill"));
    }
}
