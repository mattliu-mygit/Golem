---
name: hill-climb
description: Improve a skill by testing variants against the user's real past answers with Golem experiments. Use when asked to hill-climb a skill, or to make agents write or act more like the user, from their GitHub, Slack, or agent history.
---

# Hill-climb a skill with Golem

Golem runs each experiment in its daemon: every arm drafts every item, blind judges compare
the drafts with the real answer, and a paired bootstrap compares each arm with the base. You
build the dataset, write plans, read results, and choose the next test.

`golem` below means the Golem plugin's `bin/golem`. Every command prints JSON.

## 1. Build the dataset and fix the split first

1. Run `golem experiment-new --question "<what this tests>"`. Keep `experiment_id` and
   `folder`.
2. Collect real items with your own tools (`gh`, local transcripts): a situation the
   user faced, and what they actually wrote.
3. Write them under `<folder>/data/`:
   - `items/<id>.json`: `{"id", "source", "at", "situation", "context_files": [...]}`. `at` is
     when the real answer was written (RFC 3339). `context_files` are paths inside `data/`,
     never under `answers/`. Include only context from before `at`.
   - `answers/<id>.json`: `{"id", "real"}`. Only judges see these.
   - `split.json`: `{"tune": [ids], "dev": [ids], "test": [ids], "fixed_at", "sha256"}`, where
     `sha256` is the hex SHA-256 of
     `json.dumps({"tune": ..., "dev": ..., "test": ...}, sort_keys=True, separators=(",", ":"))`.
4. Fix the split before any test and never change it. Tune variants on `tune`, accept them on
   `dev`, and run finalists once on `test`.
5. Later experiments reuse this data: set their `dataset` to this folder's absolute `data` path.

## 2. Write the plan

1. Copy the current skill to `<folder>/skills/base/SKILL.md`, and each variant to
   `<folder>/skills/<arm>/SKILL.md`. Variants may edit the skill or be new skills.
2. Read the plan with `golem experiment-plan --item <id>`. Replace it with
   `golem experiment-plan --item <id> --revision <plan_revision> '<plan JSON>'`. Relative
   paths resolve under the experiment's folder.
3. Fix every entry in `problems` until `valid` is true. Exit 10 means the plan changed since you
   read it: read it again.

```json
{
  "question": "Do labeled examples help drafts reach the user's point?",
  "dataset": "data",
  "split": "dev",
  "arms": [{"id": "base", "skill_dir": "skills/base"}, {"id": "labeled", "skill_dir": "skills/labeled"}],
  "steps": [
    {"name": "draft", "type": "draft", "provider": "cursor", "model": "gemini-4-neon"},
    {"name": "judge", "type": "judge", "provider": "cursor", "model": "gemini-4-neon", "judges": 2,
     "metrics": ["reasoning", "wording", "shape", "believable"]}
  ],
  "primary_metric": "reasoning",
  "pilot_items": 2
}
```

- The first arm is the base. A plan has one `draft` step and one `judge` step after it; a
  `custom` step adds a `prompt` with `{{step.field}}` placeholders and a `schema`.
- `provider` is `cursor`, `claude`, `codex`, or `devin`; `model` is that provider's model name
  (`provider_model` in `golem catalog`; `agent models` lists Cursor's). Steps never use tools.
- Draft and judge with Cursor's Gemini 4 Neon, `provider: "cursor"` and
  `model: "gemini-4-neon"`, unless the user asks for another model. If `agent models` names it
  differently, use its name there.
- Run Claude models through Devin: `provider: "devin"` with Devin's Claude names, such as
  `claude-opus-5-5-medium` or `claude-sonnet-5-medium`. Use `provider: "claude"` only when the user
  asks for the `claude` CLI.
- To rank something other than arms against the base, add a `compare` block. A judge study,
  whose arms are fixtures such as a quality ladder of canned drafts and whose custom steps are
  the judge models under test, ranks steps:

  ```json
  "compare": {
    "subject": "steps",
    "against": {"kind": "known_order", "order": [["verbatim", "paraphrase"], ["partial"], ["plausible"], ["offtopic"]]},
    "metric": "pairwise_order",
    "score_field": "closeness"
  }
  ```

  - `subject`: `arms` (default without the block) or `steps`. `subjects` lists which ones;
    omitted, every arm but the base, or every custom and judge step that answers `score_field`.
  - `against`: `{"kind": "base_arm"}`; `{"kind": "known_order", "order": [[best arms], ...]}`,
    best first, arms in one list tie; `{"kind": "labels", "field": "<answers field>"}`, each
    item's correct score (a number, or an object from arm to number); or
    `{"kind": "step", "step": "<step>"}`, another step such as a trusted judge or a replicate.
  - `metric`: `mean_diff` (arms: difference from the base; steps: mean distance from the
    reference, lower is better), `pairwise_order` (share of strictly ordered pairs of arms a step
    orders the same way; a tie is not right), `rank_correlation` (Kendall tau-b per item), or
    `agreement` (share of equal scores). Arms take only `base_arm` with `mean_diff`; a known order
    takes `pairwise_order` or `rank_correlation`.
  - `score_field`: the answer field a ranked step scores with (default `score`), or the judge
    metric arms are compared on (default `primary_metric`).
- Safeguards are on: hidden answers, fixed split, item times, blind judging. Turn one off only
  for a test about that safeguard, with a written reason:
  `"safeguards": {"exceptions": [{"safeguard": "hidden_answers", "reason": "oracle test"}]}`.
  The result then reports that it ran without it.

## 3. Run and read

1. Start: `golem experiment-start --item <id> --revision <plan_revision> --print`, then run
   it again with `--expect <fingerprint>` from the last line. Exit 13 means the plan or data
   changed: print again. When you start a test, tell the user `cost_estimate.summary` from
   `experiment-plan`; it is an estimate, never a limit.
2. Poll `golem experiment-status --item <id>` every minute or two for `status`, `progress`,
   and `events`. If it stays `pilot` with no events, Golem's daemon isn't running: Prompting
   Time starts it, or run `bin/golem-run`.
3. A failed pilot names its cause in `error`. Plans freeze at start, so fix the plan in a new
   experiment. After a passing failure (an outage, a spend cap), run `experiment-resume` with
   `--print` and `--expect`; succeeded calls are kept.
4. Read `golem experiment-results --item <id>`: the `verdict`, each arm's `delta` and
   interval against the base, `accepted` (arms whose interval on the primary metric is above
   zero), and `disagreements` (items the judges split on; check their answers). `leaderboard`
   ranks what `compare` names, best first, each row with its `value`, 95% `interval`, `n`, and
   `verdict`; `ladder` gives each ranked step's mean score per arm, which shows why a step leads.
   When steps are ranked, `install_relevant` is false and nothing is accepted: the arms are
   fixtures.
5. Golem draws the leaderboard as chart `views`. To show the user another chart, attach one with
   `golem experiment-view-add --item <id> '<view JSON>'` (Ditto's view format: `ditto_view` 1, a
   `kind` of ranking, intervals, ladder, heatmap, series, scatter, or table, `title`, a one-sentence
   `summary`, `data`, and optional `metric` and `note`). Fix the problems it names and retry;
   `experiment-view-remove --item <id> --view <view_id>` removes one.

## 4. Keep iterating on your own judgment

- Start the next test without asking: refine the best arm from what the judges missed.
- Stop after 2 tests in a row where no arm is accepted on `dev`, and report.
- Also stop and ask when the gap needs something only the user knows, when a failure you can't
  fix happens, or when a winner is ready to install.

## 5. Suggestions and installs

- Always ask before installing. Show the verdict, the interval, and what changed in the skill.
  Once the user approves, run
  `golem skill-install --item <id> --arm <arm> --name <skill folder> --label <short label> --print`,
  then `--expect <fingerprint>`, and tell the user the `backup` and the `undo` command.
- Act on obvious fixes, such as a malformed item or a typo in a variant, and say so in chat.
- Ask about nuanced ones, such as dropping a category of items, removing answers that look
  wrong, adding a rule, or pausing the work.
