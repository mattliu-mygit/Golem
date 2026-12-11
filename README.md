<h1 align="center">Golem</h1>

<p align="center">
  <b>Hill-climb your agent skills and judges with real experiments.</b><br>
  Chat with an agent that plans, runs, and scores experiments; read leaderboards with uncertainty;<br>
  evaluate recorded agent sessions in layers; review every proposed change before it lands.
</p>

<p align="center">
  <a href="https://github.com/mattliu-mygit/Golem/actions/workflows/lint.yml"><img alt="lint" src="https://github.com/mattliu-mygit/Golem/actions/workflows/lint.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/Rust-111?logo=rust&logoColor=DEA584">
  <img alt="Solid" src="https://img.shields.io/badge/Solid%202-111?logo=solid&logoColor=7FA4D8">
  <img alt="SQLite" src="https://img.shields.io/badge/SQLite-111?logo=sqlite&logoColor=74C0E3">
  <a href="https://github.com/mattliu-mygit/prompting-time"><img alt="Prompting Time plugin" src="https://img.shields.io/badge/Prompting%20Time-plugin-444"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-8a8f98"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/golem-hill-climb-chat-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/images/golem-hill-climb-chat-light.png">
    <img src="docs/images/golem-hill-climb-chat-light.png" alt="Golem's Hill climbs page: a chat where the agent judged a rung ladder with Opus at three thinking levels, and beside it a side panel with the result: the judges ranked by rung pairs ordered right, and each judge's mean closeness per rung.">
  </picture>
</p>

Ask a question such as "which judge should score my review drafts?" and Golem's agent builds a
dataset from your real past work, writes a plan, runs it, and answers with a leaderboard whose
ranges say how sure the answer is. The same engine scores and judges the Claude Code and Codex
sessions that [`weave-agent-adapter`](https://github.com/mattliu-mygit/Weave-Agent-Adapter)
records in CES, finds regressions, and proposes changes to your agent instructions that you review
and promote by hand.

Golem is one Rust binary with a Solid page. It runs as a plugin of
[Prompting Time](https://github.com/mattliu-mygit/prompting-time), and its commands work from a
terminal too.

## What it does

- 🧗 **Hill climbs, driven from a chat.** The Hill climbs tab hosts a live agent over
  [ACP](https://agentclientprotocol.com) (Devin by default; Claude Code, Codex, Cursor, or any
  command that speaks ACP). It follows the [`hill-climb`](skills/hill-climb/SKILL.md) skill:
  collect real items, fix a tune/dev/test split, write skill variants, start experiments, read the
  results, and start the next test. Messages sent while it works queue up or steer the turn.
- 🧪 **Experiments with safeguards on.** Every arm drafts every item, blind judges compare the
  drafts with your real answer, and a paired bootstrap compares each arm with the base. Answers stay
  hidden from the drafting model, the split never changes, and each item only sees context from
  before its answer was written. Turning a safeguard off needs a written reason, and the result says
  so.
- 📊 **Leaderboards with uncertainty.** A plan's `compare` block ranks arms against the base, or
  ranks judge models against a known quality order, labeled scores, or another judge. Each row has a
  95% range from resampling items and the ranks that range allows ("1–5" means it isn't clearly
  first). Golem computes every number; [Ditto](https://github.com/mattliu-mygit/solid-ditto) draws
  the charts, and the agent can attach its own.
- 💵 **Cost before you start.** A valid plan gets a low–high estimate of calls, tokens, and
  dollars per step, shown in the start confirmation and beside what the finished calls spent.
- 📦 **Install the winner, with a backup.** `skill-install` writes the winning arm's `SKILL.md`
  only after you confirm, copies the old skill to a dated backup first, and prints the undo command.
- 🔬 **Layered evaluation of agent sessions.** Deterministic scorers pull test, build, lint,
  install, Git, and command outcomes from each turn. Model judges review whole sessions in
  sliding windows, so a long session is never cut to its first part, and cite their evidence.
  Analysis compares only complete, compatible judgments.
- 📈 **Trends and regression alerts.** Recent score changes, every scorer's summary, scores by
  instruction configuration, and coaching, with deduplicated alerts to a webhook.
- ✍️ **Human-reviewed instruction changes.** An evaluation run pins its sessions and settings,
  scores and judges them, has a model write whole-bundle proposals, and checks the best one against
  the current instructions in two local microVMs. You pick a proposal, read and edit its diff, and
  Promote or Dismiss; Promote refuses when a managed file changed after evaluation.

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/golem-hill-climbs-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images/golem-hill-climbs-light.png">
        <img src="docs/images/golem-hill-climbs-light.png" alt="The Hill climbs list: experiments grouped by the chat that made them, each with its status and verdict, such as labeled vs base +0.22, beats base.">
      </picture>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/golem-run-review-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images/golem-run-review-light.png">
        <img src="docs/images/golem-run-review-light.png" alt="A run waiting for review: two proposals with predicted scores, the A/B check, a rejected attempt, and the selected proposal's diff above Promote, Edit, and Dismiss.">
      </picture>
    </td>
  </tr>
  <tr>
    <td><b>Hill climbs.</b> Each chat's experiments with their verdicts and ranges.</td>
    <td><b>Proposal review.</b> Predicted scores, the A/B check, and the diff you promote.</td>
  </tr>
  <tr>
    <td>
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/golem-trends-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images/golem-trends-light.png">
        <img src="docs/images/golem-trends-light.png" alt="Trends: a significant regression in outcome.tests_passed, every scorer's mean and 95% interval, scores by instruction configuration, and a coaching line.">
      </picture>
    </td>
    <td valign="top">
      <b>Trends.</b> Regressions, every scorer with its 95% interval, scores by instruction
      configuration, and coaching.<br><br>
      All screenshots are the plugin page drawn by its development host with invented data.
    </td>
  </tr>
</table>

## Quick start

You need [Rust](https://rustup.rs) (stable), Node.js `20.19.x` or `22.12+` with npm, and
[Prompting Time](https://github.com/mattliu-mygit/prompting-time). Session evaluation also needs
the CES Dataset that `weave-agent-adapter evaluations setup` created.

```bash
git clone https://github.com/mattliu-mygit/Golem.git && cd Golem
mkdir -p libexec && cargo build --release --locked && install -m 755 target/release/golem libexec/golem
npm --prefix page ci && npm --prefix page run build
cp targets.example.json targets.local.json
cp smol-runtime.example.json smol-runtime.local.json   # then set its workspace, image, and image_digest
```

Then, in Prompting Time, install a plugin from a folder and choose this repository. Prompting Time
starts Golem's daemon and shows its page. Set `WANDB_API_KEY` (or use the page's Providers tab),
and sign in to at least one of Claude, Codex, or Devin for judges and proposal writers.

Try a read-only command from the terminal:

```bash
bin/golem inspect --recent 5
```

The sections below cover each step in detail.

## Setup in detail

### 1. Prerequisites

- [Rust](https://rustup.rs) (stable, with `cargo`)
- Node.js `20.19.x` or `22.12+` and npm
- Apple Silicon macOS, or Linux with KVM, for local paired verification
- The self-contained [Smol CLI](https://smolmachines.com/docs/installation), version
  `1.6.13` or newer
- The CES Dataset that `weave-agent-adapter evaluations setup` created

### 2. Dependencies

From the repository root:

```bash
mkdir -p libexec && cargo build --release --locked && install -m 755 target/release/golem libexec/golem
npm --prefix page ci
```

The lockfiles (`Cargo.lock`, `page/package-lock.json`) provide the exact dependency versions used
by the project. Install and verify the local microVM runtime separately:

```bash
curl -sSL https://raw.githubusercontent.com/smol-machines/smol/main/scripts/install.sh | bash
smol --version
```

### 3. W&B access

Set `WANDB_API_KEY` in your shell or in a repo-root `.env` file, or save the key from the plugin
page's provider settings (`set-key`):

```dotenv
WANDB_API_KEY=your-key
```

Golem reads the nearest `.env` at or above the folder holding its binary (`libexec/`) and sets
only the variables your environment doesn't already have. If you already use the W&B CLI, its
`api.wandb.ai` entry in `~/.netrc` also works.

Golem finds the CES scope and Dataset in the adapter's `~/.weave-agent-adapter/evaluations.json`;
override them with `--ces-scope-ref`, `--ces-dataset-id`, and `--ces-url`, or the matching
`WEAVE_AGENT_SIGNALS_CES_*` env vars. The `--entity` and `--project` arguments of `judge` and
`reflect` only choose the W&B Inference project; by default it is the adapter's `project` from the
same file.

### 4. The instruction-target registry

The target registry defines the Markdown files Golem may read and update during reflection and
promotion. Start with the safe, repo-relative example:

```bash
cp targets.example.json targets.local.json
```

`targets.local.json` is ignored by Git. Edit it when you want to evaluate a different repository
or a larger set of instruction files. Do not add secrets or credentials to it. See
[Target registries](#target-registries) for the format.

### 5. The paired Smol Machines runtime

Every evaluation run verifies its provisional instruction proposal in two local microVMs. Copy the
runtime example and set its workspace, image, and exact image digest:

```bash
cp smol-runtime.example.json smol-runtime.local.json
```

The image may be an OCI `@sha256:` reference or an absolute local `.smolmachine` artifact whose
bytes match `image_digest`. A local artifact also supports offline/no-network evaluations. It must
contain the same Codex and/or Claude CLI, repository toolchain, and tools used by the recorded
agent. The service copies the source workspace into each VM without a live host mount.

Each arm's environment holds only the shell basics (`PATH`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TERM`,
`TZ`), the harness API keys (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `WANDB_API_KEY`) when the
server has them, the names listed in `passthrough_environment`, and the values in
`environment_overrides`, such as the guest `HOME` and `PWD`. Other server variables, such as cloud
or source-control tokens, stay on the host. Explicit host config or credential files may be copied
through `runtime_files`. Those files are written only inside each disposable VM; persisted evidence
contains their hashes, not their contents. Keep the runtime file local and never commit
credentials.

Golem drives the Smol CLI rather than its SDK, moves files through bounded, retried guest commands
rather than the CLI's stdin and copy paths, and detaches each deleted machine's disk image on
macOS. The reasons are in [docs/upstream-smol-issues.md](docs/upstream-smol-issues.md).

Golem names every machine it makes `golem-<owner>-<kind>-<random>`, where `<owner>` is eight hex
digits standing for the run database the daemon serves. A daemon killed mid-run leaves its
machines behind, so a daemon that starts with a sandbox runtime set deletes the machines with its
own owner (branches before the machine they came from), and any machine with the name older
Golem gave tool-using calls' machines, `hillclimb-<8 hex digits>`, and leaves every other machine
alone.

Managed instruction files inside the configured workspace stay under `/workspace`. Managed files
under the host home, such as `~/.codex/AGENTS.md`, are mirrored to the same relative location under
the guest home. Dependency and cache directories omitted from the frozen source are also omitted
from final artifact capture, so installs do not dominate comparison evidence.

The same runtime is used for coding and research tasks. Enable network only when the evaluated
agent should retain network access; forwarded credentials are reachable by the sandboxed agent
when network is enabled.

### 6. Install the plugin

1. Build the Rust binary as above.
2. Build the page. Its `solid-ditto` dependency is the [Ditto](https://github.com/mattliu-mygit/solid-ditto)
   component library on npm, pinned to an exact version in `page/package.json`:

   ```bash
   cd page && npm ci && npm run build
   ```

3. In Prompting Time, install a plugin from a folder and choose this repository.
4. In the plugin's settings, set the target registry and the sandbox runtime, and the run database
   if yours is not `~/.weave-agent-signals/runs.db`. Blank CES fields use the adapter's
   `~/.weave-agent-adapter/evaluations.json`. Restart the plugin to apply them.

`prompting-time-plugin.json` declares the plugin: Prompting Time starts `bin/golem-run`, which runs
Golem's daemon (`libexec/golem daemon`), the process that executes run stages, experiments, and
chat turns. It lists runs that failed, wait for review, or wait for Continue under Needs you, from
`bin/golem status`, and shows the page in `page/`.

The plugin keeps its settings, the last provider check and sign-in, each tool's last run, the
OpenAI key, and a file it rewrites when runs change in `$XDG_STATE_HOME/golem` (default
`~/.local/state/golem`), which Prompting Time watches. Only one daemon may use a run database, so
stop a `libexec/golem daemon` you started yourself before Prompting Time starts Golem on the same
database.

## The plugin page

The page draws its own tab sidebar, since Prompting Time folds its sidebar while a plugin page is
open:

- **Runs**: today's runs, or the last 7 days', the last 30 days', or all of them, with a search
  over titles, run IDs, and judges, as cards in one section per status: Run failed, Review needed,
  Waiting for you, Running, Done, then drafts. Each section's header counts its runs, folds, selects
  all of them, and offers the most useful action for that status with its count (`Rerun all 12`,
  `Continue all 3`, `Cancel all 2`, `Delete all 14`). Runs selected with checkboxes, x, Shift and a
  click, or ⌘A get one bar, such as `7 selected in 3 sections`, offering each action that fits any
  of them, such as `Rerun 5 of 7`. A run's page shows each stage in detail: scoring's turns,
  judging's activity, failed reviews and their cause, pinned windows, each judge's attempt, and
  reflection's proposals and A/B check. Rerun starts a new run with the old run's sessions and
  settings, so turns added to those sessions since join it. A run that doesn't continue
  automatically waits between stages ("Waiting to judge", "Waiting to reflect") under Needs you,
  with Continue on its card, its page, and its row in Prompting Time.
- **Hill climbs**: the experiments an agent drives, grouped by the chat that made them, with each
  one's status and verdict. An experiment's page shows its plan (editable while it is a draft), its
  cost estimate, its progress and event log, its result (Golem's chart views first, then each arm's
  difference from the base with its interval and the items the judges disagreed on most), and the
  suggestions waiting on you. The chat on the left talks to the agent, which the daemon hosts as a
  live ACP session in the harness the `chat_harness` setting names; its replies, tool calls,
  permission requests, and `ditto-view` charts appear in the chat. Delete chat, in the chat's ⋯
  menu, deletes its messages and folder, stopping a turn under way first; the experiments it made
  stay, listed under no chat.
- **Proposal review**, on a reflected run's page: choose which proposal to promote, read each
  changed file's diff against the current instructions, edit a draft of it, then Promote or
  Dismiss. Promote's confirmation lists each file it writes with its diff, and any warning: an
  edited draft no evaluator scored, or a proposal the A/B check didn't verify. Each change names the
  review revision the page read, so a change another window made first is refused.
- **Trends** (`/trends`): recent score changes, every scorer's summary, scores by instruction
  configuration, and coaching, read from CES when the tab first opens and on Read again.
- **New run** (`/new`, or `/new?from=<run id>` for Edit and rerun): sessions, judges, proposal
  writer and evaluator, and Continue automatically. Each model says whether it fits the chosen
  sessions, and hints name a chosen model that doesn't and models that share a family. Until you
  pick, a blank New run's models follow the catalog's recommendation: the most diverse panel that
  fits the chosen sessions.
- **Providers**: the last sign-in check; Sign in for Claude, Codex, and Devin, which runs the CLI's
  own login (for Codex, a device-code sign-in; starting either Codex login removes the current Codex
  login, even if you cancel); and fields for the W&B and OpenAI keys, checked with the free
  `GET /v1/models` before they're saved. The W&B key goes in the `api.wandb.ai` entry of
  `~/.netrc`; the OpenAI key goes in the plugin's state folder. The page hands a key to a
  `stage-key` action that holds it in a mode-600 file, so the key isn't in the process list while
  `set-key` checks it.
- **Tools**: `score`, `backfill`, `monitor` (posting to the alert webhook in the plugin's
  settings), and `analyze`'s subagent, judge-agreement, and segment insights, shown as tables.

Rerun, Continue, New run, Delete, Delete chat, Promote, Sign in, Score, Backfill, Check now, and starting,
resuming, or installing from an experiment run only after Prompting Time's confirmation, which for
several runs says how many; the page asks before it cancels more than one run. Chat messages are
the exception: confirming every message would make the chat unusable, so the agent asks in the chat
before anything its mode doesn't allow. Runs started while Golem isn't running wait until
Prompting Time starts it.

Page checks, from `page/`: `npm test`, `npm run typecheck`, `npm run build`, and
`npm run check:types`, which checks that `src/shared/api.gen.ts` matches the Rust page types
(`crates/golem/src/page_types.rs`, rendered by ts-rs; `npm run generate:types` rewrites it).
`npm run dev` serves the page with a fake host at http://localhost:5176/dev/index.html.

## Hill-climb a skill

An agent drives experiments with the [`hill-climb`](skills/hill-climb/SKILL.md) skill and the
`experiment-*` actions; every command prints JSON. The Hill climbs chat gives its agent the skill
and Ditto's chart guide, so asking there is the easiest way in. From any agent:

```bash
bin/golem experiment-new --question "Do labeled examples help drafts reach my point?"
# write data/items, data/answers, data/split.json and skills/<arm>/SKILL.md in the printed folder
bin/golem experiment-plan --item <id> --revision <plan_revision> '<plan JSON>'
bin/golem experiment-start --item <id> --revision <plan_revision> --print   # then --expect <fingerprint>
bin/golem experiment-status --item <id>
bin/golem experiment-results --item <id>
```

A plan names its arms, one `draft` step and one `judge` step (each on `cursor`, `claude`, `codex`,
or `devin`), the primary metric, and optionally a `compare` block that ranks judge models instead of
arms. Steps use no tools, except a Devin draft or custom step that sets `"tools": true`, which runs
each call in its own Smol machine with only that call's files and the model API reachable. The
experiment starts one warm machine per arm's skill folder and gives each call a copy-on-write
branch of it, deleted when the call ends, so a call starts in about a second rather than the tens
of seconds creating a machine from the image takes; this needs Smol CLI 1.35.0 or newer, the first release whose allowed-hosts limit holds for a machine made from the runtime. The skill has the full plan
format, the metrics each comparison supports, and when to stop and ask. When an experiment starts,
Golem copies each arm's skill folder into the experiment's `pinned-skills/`; a tool-using draft's
machine reads that copy, `experiment-results` names each copy's SHA-256 in `skill_snapshots`, and a
resumed experiment whose copy is gone fails rather than reading the live folder.

### Export experiments as OpenTelemetry traces

Golem can send each finished experiment (done, failed, or cancelled) to any OTLP backend, such as
W&B Weave, traceroot, or Jaeger. It is off by default. To turn it on, set **OpenTelemetry export**
to `on` in Golem's settings (`"otel_export": "on"` in `settings.json`) and put the standard
variables in the environment or the repository's `.env`:

```bash
OTEL_EXPORTER_OTLP_ENDPOINT=https://collector.example.com   # Golem posts to <endpoint>/v1/traces
OTEL_EXPORTER_OTLP_HEADERS=authorization=Bearer%20<token>   # comma-separated key=value pairs
OTEL_SERVICE_NAME=golem                                     # optional; golem by default
```

Golem sends OTLP over HTTP with protobuf; `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`,
`OTEL_EXPORTER_OTLP_TRACES_HEADERS`, and `OTEL_EXPORTER_OTLP_TIMEOUT` work too, and without an
endpoint it posts to `http://localhost:4318`. The setting applies when the daemon next starts.

Each experiment is one trace: an `experiment <id>` span with its status, primary metric, verdict,
and each arm's comparison with the base (`golem.comparison.<arm>.delta`, `.lo`, `.hi`, ...); a
`step <name>` span per step; and a span per call, named `chat <model>` or, for a tool-using call,
`invoke_agent <model>`. Call spans use the GenAI semantic conventions (`gen_ai.operation.name`,
`gen_ai.provider.name`, `gen_ai.request.model`, `gen_ai.usage.input_tokens`,
`gen_ai.usage.output_tokens`, and the cache token counts) plus `golem.call.id`, `golem.item.id`,
`golem.arm.id` or `golem.judge.number`, `golem.call.attempts`, `golem.call.status`, and
`golem.cost_usd` when the provider reported a cost. A failed call's span has an error status. A
judge call carries one `gen_ai.evaluation.result` event per arm and metric, with
`gen_ai.evaluation.name` and `gen_ai.evaluation.score.value`. Each span covers its call's last
attempt; step and experiment spans cover their calls. Evaluation runs are not exported.

Prompts and answers are not sent unless **OpenTelemetry prompts and answers** is also `on`
(`"otel_export_content": "on"`). Then each experiment call records its prompt, and its span
carries the prompt as `gen_ai.input.messages` and, when the call succeeded, its answer as
`gen_ai.output.messages`, each a JSON list of `{"role", "parts": [{"type": "text", "content"}]}`.
A judge's prompt holds the arms' drafts and the item's real answer, and a draft's holds the arm's
skill, so send them only to a backend you trust with your dataset. Calls that ran while it was off
have no recorded prompt, so their spans carry only the answer.

## Model-backed features

Deterministic scoring and trace inspection need only W&B access. Judging, reflection, and
experiments additionally need a usable model backend:

- W&B Inference (`wandb:` models) uses `WANDB_API_KEY` and requires inference credits.
- OpenAI inference uses `OPENAI_API_KEY`.
- Local Claude, Codex, or Devin inference requires an installed, authenticated `claude`, `codex`,
  or `devin` CLI on `PATH`. Devin judges run with their own home, `~/.devin-judge/home`, which links
  only Devin's stored login, so your Devin rules, config, and plugins don't reach them. Experiment
  steps can also run on Cursor's `agent` CLI.

One provider-qualified model catalog supplies proposal writers, judges, A/B verification judges,
and proposal evaluators. New run only offers local models whose provider executable it detects.

### Choosing the AI

A catalog model ID names the CLI or service, then the model: `devin:claude-sonnet-5-medium` runs
Claude Sonnet 5 through Devin's CLI, `claude:claude-sonnet-5` through Claude Code,
`codex:gpt-5.6-sol` through Codex, and `wandb:GLM-5.3` on W&B Inference. `bin/golem catalog` lists
them all with the roles each can fill. To change which models new runs start with, set `models` in
Golem's settings (Prompting Time's Settings tab, the page's Settings tab, or
`~/.local/state/golem/settings.json`):

```json
"models": {
  "judges": ["devin:claude-sonnet-5-medium", "codex:gpt-5.6-sol"],
  "ab_judges": ["devin:claude-sonnet-5-medium"],
  "proposal_writer": "codex:gpt-5.6-sol",
  "proposal_evaluator": "devin:claude-sonnet-5-medium"
}
```

`judges` and `ab_judges` take one to three models each; `ab_judges` defaults to the first judge. A
blank field, or a model whose CLI isn't on `PATH`, keeps the catalog's recommendation, and
`save-settings` refuses a model the catalog doesn't list or that can't fill the role, such as a
Devin model as proposal writer. The settings apply the next time New run opens and to `judge` and
`reflect` without model flags; New run still keeps one judge per model family and skips a model too
small for the selected sessions. Runs already created keep the models they pinned, and Rerun reuses
them.

The Hill climbs chat's agent is the `chat_harness` setting: `devin` (`devin acp`, the default),
`claude` and `codex` (their ACP adapters at versions Golem pins), `cursor` (`agent acp`), or
`custom` with `chat_harness_command`. `chat_harness_model` picks Devin's or Cursor's model. New
chats use it; existing chats keep the agent they started with.

Each catalog model pins its context capacity and four reading budgets, for one question, one raw
window, one whole-thread request, and one merge; a model may have no window or whole-thread budget.
Judging uses only the window budget today: it packs session turns into windows of up to that size,
and any turn larger than that still gets a window of its own when it fits the context left after
the model's reserved space and the other windows' digests. The question, whole-thread, and merge
budgets are pinned for reading plans that later versions add. A model with no window budget, such
as Llama 3.1 8B, cannot be a session judge.

## Try the CLI

Run a read-only inspection first:

```bash
bin/golem inspect --recent 5
```

Run `bin/golem COMMAND --help` for arguments and defaults. `score`, `backfill`, and `monitor` are
also plugin actions: Prompting Time passes `--print`/`--expect` for its confirmation; without them
they run in the terminal with their terminal options (`--since`, `--limit`, `--force`,
`--alert-webhook`, `--state-file`).

| Command | Purpose |
|---|---|
| `score` | Score recent turns and sessions deterministically |
| `backfill` | Paginate and score a historical date range |
| `judge` | Run sliding-window session model rubrics |
| `inspect` | Inspect recent sessions and their Scores |
| `analyze` | Summarize scores, cohorts, trends, and coaching |
| `monitor` | Alert on new significant regressions |
| `reflect` | Preview candidate instruction bundles and diffs |

Standalone `reflect` only previews output. Use an evaluation run in the plugin page to persist
candidates, edit a proposal, promote it, or retain a receipt. Displayed reflection scores are
predicted evaluator scores, not verification runs. The default proposal loop evaluates up to three
candidate bundles, then runs only the selected provisional B against A. Normal session judging
defaults to three recommended reviewers; the independently configured A/B verification panel
defaults to one for cost.

Commands exit 2 on a configuration error (missing CES settings or credentials, an unknown model
choice, a Dataset without `day`), 3 on a CES or API error, and 1 on any other error.

## Target registries

The starter registry allows updates to this repository's `AGENTS.md` and `CLAUDE.md` without
allowing new files:

```json
{
  "schema_version": "1",
  "targets": [
    {
      "kind": "markdown_root",
      "id": "this-repo",
      "description": "Repository-wide agent instructions. Update an existing file for behavior in its scope; create a focused Markdown file only for narrower directory-specific guidance.",
      "root": ".",
      "files": ["AGENTS.md", "CLAUDE.md"],
      "allow_create": false
    }
  ]
}
```

Paths are resolved relative to the registry file. Locators use
`markdown:<id>/<relative-path.md>`. A Markdown root can only access its explicit `files`; setting
`allow_create` to `true` additionally permits new `.md` files beneath that root. Paths cannot escape
the root, cross symlinks, enter dependency or cache directories, or target non-Markdown files. The
optional, concise `description` tells the proposal writer what the target contains and when it
should update or create instructions there.

## How evaluation is layered

1. Session reads rebuild turns and sessions from CES and write Scores to each turn's first Case or
   the session Trajectory.
2. Deterministic evaluation extracts high-precision outcome and process signals without inference,
   and measures completion, correction-free rate, and repeated-work efficiency.
3. Model evaluation pins a bounded sliding-window plan, gives every session turn raw coverage, and
   merges each reviewer's window findings into session scores and evidence-cited feedback.
4. Analysis admits only complete, context-compatible session judgments before comparing
   configurations or trends, and emits deduplicated regression alerts.
5. Evaluation runs pin their cohort and configuration, score and judge it, predict complete
   instruction-bundle improvements, then verify the provisional candidate against the current
   instructions in isolated paired executions.
6. Human review compares the current instructions, the verified proposal, and an optional edit
   before a drift-checked promotion.

Every persisted rating is a boolean or a finite number in `[0, 1]`, and higher always means better.
A score describes the evidence in the retained trace; it does not prove causality. Local SQLite
holds evaluation runs, experiments, chats, and review evidence. The full design is in
[specs/DESIGN.md](specs/DESIGN.md).

## Releases

Pushing a tag `v<version>`, where `<version>` is `prompting-time-plugin.json`'s, runs
`.github/workflows/release.yml`: after every gate in `lint.yml` passes, it builds
`golem-<version>.tar.gz` with `scripts/build-release` and attaches it and its SHA-256 to the tag's
GitHub release, which Prompting Time installs from, so the Mac needs neither Rust nor Node. The
archive holds one folder, `golem-<version>/`: the manifest, `bin/`, `schemas/`, `README.md`,
`LICENSE`, `libexec/golem` (universal: Apple silicon and Intel), and `page/dist`, the plugin's page,
with its fonts' license as `fonts-OFL.txt`. Run `scripts/build-release` to build the same archive
locally in `release/`. `page/package.json` may not install a `file:` package, which the workflow
checks.

## Development

Run Rust checks from the repository root:

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
bash -n bin/golem bin/golem-run scripts/build-release
```

Run page checks from the repository root:

```bash
npm --prefix page test
npm --prefix page run typecheck
npm --prefix page run build
npm --prefix page run check:types
```

Contributor conventions live in [AGENTS.md](AGENTS.md). Start the architecture tour in
[specs/DESIGN.md](specs/DESIGN.md), then the component specifications:
[CES I/O](specs/01-ces-io.md), [Evaluation](specs/02-evaluation.md),
[Analysis and monitoring](specs/03-analysis-monitoring.md), and
[Evaluation runs](specs/04-evaluation-runs.md).

Implementation is under `crates/` (`ces`: CES client, sessions, catalog, Score writes; `eval`:
scorers, judges, queries, statistics, analysis; `golem`: the binary, its actions, runs, reflection,
review, experiments, chat, and challenges; `ces-fake`: the CES stand-in tests use), and the plugin
page under `page/src/`. Rust tests live in each crate's `tests/` and beside the code, and page tests
beside the page's sources. Golden fixtures under `crates/*/tests/fixtures` hold the earlier Python
implementation's answers, so the behavior they pin stays as it was.

## Troubleshooting

- **`Configuration error: ...` (exit 2):** a setting is missing or wrong, such as the CES scope and
  Dataset, the W&B API key, or a model ID; the message says which.
- **`No W&B API key found`:** set `WANDB_API_KEY` or add an `api.wandb.ai` entry to `~/.netrc`.
- **A new or continued run stays waiting:** start Golem in Prompting Time; its daemon picks up
  waiting runs when it starts.
- **An experiment stays in `pilot` with no events:** Golem's daemon isn't running. Prompting Time
  starts it, or run `bin/golem-run`.
- **No proposal-writer model is available:** install and authenticate Claude, Codex, or Devin, then
  restart Golem so the model catalog is rebuilt.
- **Paired verification cannot start:** verify that the Smol runtime uses an immutable OCI
  `@sha256:` reference or digest-matching local `.smolmachine`, contains the pinned agent CLI and
  tools, and that every declared runtime file exists. Prepared task repositories additionally
  require host `git` access to their exact commit on GitHub, GitLab, Bitbucket, or Codeberg;
  bootstrap tasks require guest network access when cloning or pulling is part of the agent task.
- **W&B Inference returns HTTP 402:** inference credits are disabled for the configured project;
  choose another backend or enable credits.

## License

[MIT](LICENSE)
