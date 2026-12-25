<h1 align="center">Golem</h1>

<p align="center">
  <b>Hill-climb your agent skills and judges with real experiments.</b><br>
  Chat with an agent that plans, runs, and scores experiments; read leaderboards with uncertainty;<br>
  install the winning skill only after you confirm.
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


Ask a question such as "which judge should score my review drafts?" and Golem's agent builds a
dataset from your real past work, writes a plan, runs it, and answers with a leaderboard whose
ranges say how sure the answer is. When an arm wins, `skill-install` writes its `SKILL.md` after you
confirm, with a backup and an undo command.

Golem is one Rust binary with a Solid page. It runs as a plugin of
[Prompting Time](https://github.com/mattliu-mygit/prompting-time), on a Mac or on Prompting Time's
Linux cloud instance ([below](#run-on-prompting-times-cloud-instance)).

## What it does

- 🧗 **Hill climbs, driven from a chat.** The Hill climbs tab hosts a live agent (Devin by
  default; Claude Code, Codex, Cursor, or any command that speaks
  [ACP](https://agentclientprotocol.com)), with its experiments beside the chat. It follows the
  [`hill-climb`](skills/hill-climb/SKILL.md) skill: collect real items, fix a tune/dev/test split,
  write skill variants, plan experiments you start, read the results, and plan the next test.
  Messages sent while it works queue up or steer the turn.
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

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/golem-hill-climbs-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/images/golem-hill-climbs-light.png">
    <img src="docs/images/golem-hill-climbs-light.png" width="60%" alt="The Hill climbs list: experiments grouped by the chat that made them, each with its status and verdict, such as labeled vs base +0.22, beats base.">
  </picture><br>
  Screenshots are the plugin page drawn by its development host with invented data.
</p>

## Quick start

You need [Rust](https://rustup.rs) (stable), Node.js `20.19.x` or `22.12+` with npm, and
[Prompting Time](https://github.com/mattliu-mygit/prompting-time).

```bash
git clone https://github.com/mattliu-mygit/Golem.git && cd Golem
mkdir -p libexec && cargo build --release --locked && install -m 755 target/release/golem libexec/golem
npm --prefix page ci && npm --prefix page run build
```

Then, in Prompting Time, install a plugin from a folder and choose this repository. Prompting Time
starts Golem's daemon (`bin/golem-run`) and shows its page. Sign in to at least one of Claude,
Codex, Devin, or Cursor on the page's Providers tab; experiment steps call those CLIs. The Hill
climbs tab's chat runs the agent the **Chat agent** setting names (Devin by default).

After you build and install a new `libexec/golem`, run `pkill -USR1 -f 'golem-run daemon'` to
restart Golem onto the new build without Stop and Start in Prompting Time. The daemon re-executes
in place once no experiment or chat turn runs, and reads its settings again.

## Settings and state

The settings live in `$XDG_STATE_HOME/golem/settings.toml` (default `~/.local/state/golem`), which
Prompting Time's Settings tab and the page's Settings tab both edit, keeping your comments; a
setting left out takes its default in `schemas/plugin-settings.json`, which checks every read and
save:

- **Run database**: the SQLite file that holds experiments and chats. Blank uses `GOLEM_RUN_DB`,
  else `<state>/runs.db`.
- **Sandbox runtime**: the runtime document whose image runs tool-using steps in Smol machines.
  Copy `examples/smol-runtime.example.json`, set its image and `image_digest`, and install the
  [Smol CLI](https://smolmachines.com/docs/installation), 1.35.0 or newer.
- **OpenTelemetry export** and **OpenTelemetry prompts and answers**, below.
- **Chat agent**, **Chat agent model**, and **Chat agent command**: the agent new chats run. Claude
  and Codex run at high effort; Devin's and Cursor's model names carry theirs. In a devin, claude,
  or codex chat, the picker by Send chooses the model and effort, and the context ring's popover
  beside it the size the agent compacts at, from the chat's next message; the picker also starts a
  chat on another AI. A new devin chat starts on Chat agent model, and the picker's Default row,
  "Golem's chat model", runs it too, so a chat on Default follows the setting from its next
  session. A cursor or custom chat shows its agent's name where the picker goes.
- **Chat agent permissions** (`chat_level`): `full`, the default, or `ask`. See below.

`examples/` holds a scrubbed example of each file you write to configure Golem, with what each
field does in `examples/README.md`:

- `settings.example.toml`: the settings above, in `<state>/settings.toml`.
- `smol-runtime.example.json`: the sandbox runtime document.
- `eevee-config.example.toml`: the eevee config's `[golem]` table and a provider, under "Run calls
  on an execution provider" below.
- `golem.env.example`: the `.env` variables, such as the OpenTelemetry collector and its token.

### What the chat's agent may not do

At `chat_level = "full"`, the default, the chat's agent runs commands and edits files without
asking you, as Wooper's reviews and fixes do, and the daemon warns once per start on its error
output. The devin agent runs in Devin's bypass mode with the list below in its config, and the
claude agent in Claude Code's bypassPermissions mode with the list as its disallowed tools. The
codex agent runs in its workspace sandbox at both settings, and asks only before what the sandbox
doesn't allow. Codex can't deny a command by name, and the sandbox has the network on, which the
agent reads GitHub and downloads with, so a codex chat can run `git push` (with your git login) and
`ssh` without asking; `gh` writes fail when the GitHub token you stored (below) is read-only.
Cursor, which has no such mode, and a custom agent ask at both settings. At `"ask"` the devin and
claude agents ask in the chat before anything their mode needs permission for, and the deny list
still applies to them; you answer in the chat, and Prompting Time asks you to confirm each answer,
since it lets the agent run what it asked to. Golem's own actions, as the agent's tools, run
without asking on every agent, and read-only commands such as `ls`, `git status`, and
`gh pr view` run without asking on devin and claude. A new devin or claude chat keeps the
setting as its own level. Saving Ask, in Settings or with the chip in a chat's composer, makes
every chat ask from its next message; saving Full in Settings changes only new chats. The chip,
after Prompting Time asks you to confirm, takes its own chat to Full and saves Full in Settings
too, so new chats start at Full.

The devin and claude agents are refused, at every level; a codex chat isn't, and cursor and a
custom agent ask before any of it:

- **Another user**: `sudo`, `su`, `doas`.
- **Pushes and gh's named GitHub writes**: `git push`, `git remote add`, `git remote set-url`,
  `git config --global`; `gh pr` `create`, `merge`, `comment`, `review`, `edit`, `close`, `reopen`,
  `ready`; `gh issue` `create`, `comment`, `edit`, `close`, `reopen`, `delete`, `transfer`; `gh
  release`, `gh secret`, `gh variable`, `gh label`, `gh auth`; `gh repo` `create`, `delete`,
  `edit`, `rename`, `archive`, `fork`; `gh workflow` `run`, `enable`, `disable`; `gh run`
  `cancel`, `rerun`, `delete`; `gh gist` `create`, `edit`, `delete`; and `gh api -X` and
  `--method`. Reading GitHub with `gh` to build datasets runs. Without a read-only token (below),
  the agent holds your gh login, and `gh api <path> -f ...`, which posts without naming its method first, still runs, because a
  rule matches only a command's first words and refusing all of `gh api` would refuse the reads of
  review comments that datasets come from.
- **Credentials, other machines, and the Mac**: `security` (the Keychain), `ssh`, `scp`, `sftp`,
  `osascript`, `launchctl`, `defaults write`, `crontab`, `chown`, and `pkill` and `killall`, which
  stop processes the agent didn't start.
- **Deleting your home folder or the disk**: `rm -rf /`, `rm -rf ~`, `rm -rf ~/`, `rm -rf $HOME`.
- **Global installs**: `brew`, `npm install -g` (and `--global`, `npm i -g`), `pip install --user`,
  `pip3 install --user`.
- **Writes to your files**: `~/.ssh`, `~/.config`, `~/Library`, `~/.gitconfig`, the shells' startup
  files, the agent CLIs' settings, hooks, and instructions (`~/.claude/settings.json`,
  `settings.local.json`, `CLAUDE.md`, `hooks`, `agents`, `commands`, `plugins`, `~/.claude.json`,
  `~/.codex`, `~/.cursor`), which load in every later session, and `~/.claude/skills`, which only
  `skill-install` writes.
- **Writes to Golem's state**: every entry of the state folder but `experiments`, where the agent
  writes datasets and plans, and `chat-work`, which holds each chat's working folder: `chats`
  among them, which holds the sessions' transcripts and Devin's data folder; and the run database,
  where the chats and your answers are, with its `-wal`, `-shm`, and lock files.

A refused call doesn't end the devin agent's turn: Golem gives Devin the list as eevee's reject
rules, a hook Devin runs before each call that tells the agent the call isn't allowed, naming the
rule, so it goes on without it. They are deny rules too, so a call the hook misses still ends the
turn rather than running.

A command rule matches the words a command starts with, so `Exec(git push)` refuses `git push
origin main` but not `git -C dir push`. Path rules hold for the CLI's file-editing tools only; a
shell command such as `rm -rf ~/.ssh` is stopped only when its words match a command rule. The list
is meant to stop a mistake or an injected instruction that names the harm plainly, not an agent set
on getting around it.

Starting, resuming, and installing are never the agent's: it asks you to press Start, Resume, or
Install on the experiment beside the chat, where Prompting Time shows what you confirm.

### Give the chat's agent a read-only GitHub token

The agent reads pull requests and review comments with `gh` to build datasets. Give it a token
that can only read, so its `gh`, `gh api` with fields included, can't write as you:

1. Create a [fine-grained personal access token](https://github.com/settings/personal-access-tokens/new)
   with access to the repositories to mine and only these repository permissions, read-only:
   Contents, Pull requests, and Issues.
2. Copy it and store it in the macOS Keychain (service `golem.github-read`, account `token`). Only
   macOS has the Keychain: elsewhere both commands below refuse, and the agent's `gh` uses whatever
   login it finds.
   `set-github-token` reads it from stdin, never from an argument, so no process list or shell
   history shows it:

   ```bash
   pbpaste | ~/golem/bin/golem set-github-token
   ~/golem/bin/golem github-token-status   # whose token it is, by `gh api user` with it
   ```

3. Run `pkill -USR1 -f 'golem-run daemon'`, so chats whose agent is running start it again.

A chat's agent then gets the token as `GH_TOKEN` when it starts, and `gh` uses it before your own
login. Without one, the agent uses your gh login, which can write, and the daemon warns once per
start. A stored token Golem can't read, such as from a locked Keychain, stops the chat's agent from
starting, with the reason in the chat. Golem doesn't log the token or put it in transcripts, but it is in the agent's environment,
so a command the agent runs, such as `env`, can show it in the chat. The agent could still reach
your own login on purpose, by running `gh` without `GH_TOKEN`: the token stops mistakes, not an
agent set on getting around it.

The daemon reads the run database, sandbox runtime, and export settings when it starts, and the
chat agent permissions when a chat's agent starts, so a change
to them applies after Golem restarts (or after `pkill -USR1 -f 'golem-run daemon'`). Each
experiment's dataset and arm skills live in `<state>/experiments/<id>/`, and each chat's working
folder in `<state>/chat-work/<id>/`. An ended
experiment is packed into `<state>/archives/<id>.tar.xz`, which holds every prompt and transcript,
so only you can read it; its `experiment.json` says `dataset_changed: true` when the dataset it copies
no longer matches the one the experiment pinned. One that ended while no daemon ran, such as one
cancelled then, is packed when a daemon starts.

Only one daemon may use a run database, so stop a `libexec/golem daemon` you started yourself
before Prompting Time starts Golem on the same database.

Golem used to keep the CLIs' homes for its calls and checks in your home, as `~/.codex-judge`,
`~/.devin-judge`, and `~/.cursor-judge`. Each call and check now gets a temporary home of its own
that is removed when it ends, so an existing install may still have those folders: Golem no
longer uses them, and they are safe to delete by hand.

## Hill-climb a skill

An agent drives experiments with the [`hill-climb`](skills/hill-climb/SKILL.md) skill and the
`experiment-*` actions; every command prints JSON. The Hill climbs chat gives its agent the skill,
Ditto's chart guide, and the actions as its tools, so asking there is the easiest way in. From any agent:

```bash
bin/golem experiment-new --question "Do labeled examples help drafts reach my point?"
# write data/items, data/answers, data/split.json and skills/<arm>/SKILL.md in the printed folder
bin/golem experiment-plan --item <id> --revision <plan_revision> '<plan JSON>'
bin/golem experiment-start --item <id> --revision <plan_revision> --print   # then the user confirms Start on the page
bin/golem experiment-status --item <id>
bin/golem experiment-results --item <id>
```

A plan names its arms, one `draft` step and one `judge` step (each on `cursor`, `claude`, `codex`,
or `devin`), the primary metric, and optionally a `compare` block that ranks judge models instead of
arms. Steps use no tools, except a Devin draft or custom step that sets `"tools": true`, which runs
each call in its own Smol machine with only that call's files reachable, and only its provider's API
hosts and the servers its stored login names in `api_server_url`, `devin_webapp_host`, and
`devin_api_url`. The
experiment starts one warm machine per arm's skill folder and gives each call a copy-on-write
branch of it, deleted when the call ends, so a call starts in about a second rather than the tens
of seconds creating a machine from the image takes; this needs Smol CLI 1.35.0 or newer, the first release whose allowed-hosts limit holds for a machine made from the runtime. The skill has the full plan
format, the metrics each comparison supports, and when to stop and ask. When an experiment starts,
Golem copies each arm's skill folder into the experiment's `pinned-skills/`; a tool-using draft's
machine reads that copy, `experiment-results` names each copy's SHA-256 in `skill_snapshots`, and a
resumed experiment whose copy is gone fails rather than reading the live folder.

Golem ships two skills for agents in `skills/`: [`hill-climb`](skills/hill-climb/SKILL.md), how to
design, run, and read experiments, and [`use-golem`](skills/use-golem/SKILL.md), how to drive
Golem's chats, experiments, settings, and daemon from the command line and what only you confirm.
Link either folder into `~/.agents/skills` or `~/.claude/skills` so agents outside the chat load it.

### Export experiments as OpenTelemetry traces

Golem can send each finished experiment (done, failed, or cancelled) to any OTLP backend, such as
W&B Weave, traceroot, or Jaeger. It is off by default. To turn it on, set **OpenTelemetry export**
to `on` in Golem's settings (`otel_export = "on"` in `settings.toml`) and put the standard
variables in the environment or the repository's `.env`:

```bash
OTEL_EXPORTER_OTLP_ENDPOINT=https://collector.example.com   # Golem posts to <endpoint>/v1/traces
OTEL_EXPORTER_OTLP_HEADERS=authorization=Bearer%20<token>   # comma-separated key=value pairs
OTEL_SERVICE_NAME=golem                                     # optional; golem by default
```

Golem sends OTLP over HTTP with protobuf; `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`,
`OTEL_EXPORTER_OTLP_TRACES_HEADERS`, and `OTEL_EXPORTER_OTLP_TIMEOUT` work too (though every
export stops after 10 s, so a larger timeout gives a slow collector no more time), and without an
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
attempt; step and experiment spans cover their calls.

Prompts and answers are not sent unless **OpenTelemetry prompts and answers** is also `on`
(`"otel_export_content": "on"`). Then each experiment call records its prompt, and its span
carries the prompt as `gen_ai.input.messages` and, when the call succeeded, its answer as
`gen_ai.output.messages`, each a JSON list of `{"role", "parts": [{"type": "text", "content"}]}`.
A judge's prompt holds the arms' drafts and the item's real answer, and a draft's holds the arm's
skill, so send them only to a backend you trust with your dataset. Calls that ran while it was off
have no recorded prompt, so their spans carry only the answer.

### Run calls on an execution provider

The eevee config (`~/.config/eevee/config.toml`, or
`$EEVEE_CONFIG`) can run an experiment's draft and judge calls in a provider's
environments instead of on the Mac:

```toml
[golem]
draft_calls = "coreweave"
judge_calls = "coreweave"
calls_image = "<registry>/golem-calls:<tag>"
```

Each call runs in an environment of its own made from `calls_image`, which may reach only its
CLI's API hosts and is deleted when the call ends. Creating the environment (pulling its image
included), signing in, and sending its files may take up to 10 minutes, eevee's setup budget, before
the CLI's run gets its own 360 seconds, so a slow image pull never eats into the call's time; the
environment lives at most those two plus 5 minutes. A setup that runs out of its 10 minutes fails the
call saying so, with eevee's reason after, such as a provider that kept refusing for quota; a draft or
judge call tries once more, two attempts in all, since its CLI never started. The provider needs no snapshots. Logins come from the provider's
secrets, never from the Mac: `CLAUDE_CODE_OAUTH_TOKEN`, `CODEX_AUTH_JSON` (the text of Codex's
`auth.json`), `DEVIN_CREDS` (the text of Devin's `credentials.toml`), and `CURSOR_API_KEY`.

`sandbox/calls.Dockerfile` builds the image, with each CLI at a pinned version. Build it for the
provider's architecture and push it to a registry the provider can pull from:

```sh
docker buildx build --platform linux/amd64 -f sandbox/calls.Dockerfile \
  -t <registry>/golem-calls:<tag> --push sandbox
```

Change a CLI's version with `--build-arg`, such as `--build-arg CODEX_VERSION=<version>`, and give
the new image a new tag, so experiments already running keep theirs.

Steps with `"tools": true` run on a provider too when `tool_calls` names one:

```toml
[golem]
tool_calls = "coreweave"
tools_image = "<registry>/golem-tools:<tag>"
```

They then ignore the Smol runtime, set or not. Each call runs through eevee, as Devin at level
`full` in an environment of its own made from `tools_image`, which may reach only Devin's hosts
(and the servers the Mac's Devin login names, when the Mac has one), with the skill read-only at `/skill`, only its
item's files, read-only, at `/in`, and an empty `/out` for its answer, and is deleted when the
call ends. Creating the environment, signing in, and sending its files may take up to 10 minutes,
and then Devin's run may take 30, with 4 GiB of memory, in the image's own environment; the
environment lives at most 45 minutes. A setup that runs out of its 10 minutes gets one more
environment, as a draft or judge call does, since Devin never started.
A transcript, answer, or output file over 64 MiB fails the call, since eevee reads back no file
larger. So does a call whose files, the item's files and the skill folder packed with the prompt
as one tar, come to over 64 MiB, eevee's limit for what one call puts into its environment. Devin's login is the provider secret `DEVIN_CREDS`. Golem gets a call's transcript, answer,
and agent output, or a draft's Devin export, only as perl in the environment prints them
without that login, so it never leaves the environment; both images have perl.
`sandbox/tools.Dockerfile` builds the image:

```sh
docker buildx build --platform linux/amd64 -f sandbox/tools.Dockerfile \
  -t <registry>/golem-tools:<tag> --push sandbox
```

Give each build a new tag, or name the image by digest (`<registry>/golem-tools@sha256:<digest>`):
a resumed experiment compares `tools_image`'s reference, not the digest it points at, so pushing
a new image under the same tag mid-experiment mixes two images in one comparison.

A kind with no setting of its own follows `[golem] default`, then the config's top-level
`default`, which applies to every product reading the config, so a top-level `default` that names
a provider moves Golem's calls there too; set `[golem] default = "local"` to keep them on the Mac.
A kind whose setting is `local`, or that nothing places, runs on the Mac. Errors name the setting
the provider came from. A resumed experiment's tool-using calls run where they started: when the
config has moved them since (between Smol and a provider, or to another provider or image), the
resume fails until the config is restored. Drafts and judges follow the config as it is when the
experiment resumes. An experiment's cost estimate says
where each kind of call runs, such as "drafts and judges on coreweave, tool-using calls on this
Mac", and gives no dollar figure for what the provider charges for its environments' time.

Every environment is labeled `owner` with this install's id, 16 random hex digits made once in
`<state>/provider-owner`, and `product=golem`. The id is random, not derived from a path, so two
Macs with the same username and run database path that share a provider account never mistake
each other's environments for their own.

A call deletes its environment when it ends. One whose provider or daemon died mid-call keeps
running until its lifetime ends, so the daemon's start deletes the environments an earlier daemon
of this install left: on each provider the config names for a kind of Golem call, it lists the
environments labeled with this install's `owner` id and `product=golem` and deletes each. Other
installs' and products' environments are left alone. The daemon claims no experiment until every
list is read, so a list never names an environment of its own calls; chats start at once. The
providers are listed at once, so experiments wait for the slowest: at most 60 seconds for it to
start, 10 to list, and 5 for one that failed to exit. A setting that can't be used, or a provider
that fails to start, list, or delete, is logged to the daemon's stderr and skipped; the daemon
serves anyway.

## Run on Prompting Time's cloud instance

Prompting Time's cloud instance runs each plugin on Linux x86_64 as a user of its own, with
`HOME` a folder of its own, its state under `/data`, which is snapshotted, and the network limited
to the hosts its sandbox allows. Install `golem-<version>-linux-x86_64.tar.gz` there from its
release URL; the start command and actions are the same as on the Mac.

What works and what doesn't there:

- **Works:** the page, settings, experiments, chats, and archives. Chats and steps run the CLIs
  in Prompting Time's image (Claude Code, Codex, and Devin; there is no Cursor), signed in from
  the Providers tab into the plugin's own `HOME`. A CLI prints its sign-in link, and the page shows
  it to open in your own browser, since the instance has none.
- **Tool-using steps** (`"tools": true`) need `tool_calls` on an execution provider: the instance
  has no Smol CLI or virtualization, so with Smol a plan reports `missing_sandbox_runtime`.
- **No read-only GitHub token:** there is no Keychain, and Prompting Time keeps its own GitHub
  login from plugins, so the chat's agent's `gh` has no login and reads public repositories only.
- **`skill-install`** writes into `~/.claude/skills/` of the plugin's own `HOME`, which no agent
  on your Mac reads.

Golem keeps what must survive in its state folder, `$XDG_STATE_HOME/golem`: the run database,
settings, experiment and chat folders, archives, and Devin's chat sessions, which a resumed chat
needs. The chat picker's model lists, which it reads from the CLIs again, go in its cache folder,
`$XDG_CACHE_HOME/golem` (default `~/.cache/golem`), which the cloud doesn't snapshot. A call's CLI
home is a temporary folder in `/tmp`, removed when the call ends.

The hosts it reaches: each CLI's API and sign-in hosts for the CLIs you use (`api.anthropic.com`
for Claude; `chatgpt.com` and `api.openai.com` for Codex, and `auth.openai.com` to sign in;
`api.devin.ai` and `app.devin.ai` for Devin, and the servers a Devin login names in
`api_server_url`, `devin_webapp_host`, and `devin_api_url`), `api.github.com` for the agent's `gh`,
the execution provider's API (`api.cwsandbox.com` for CoreWeave) when the eevee config places calls
on one, and the OpenTelemetry endpoint when the export is on.

## Releases

A release is two archives, each with its SHA-256, attached to the GitHub release of the tag
`v<version>`, where `<version>` is `prompting-time-plugin.json`'s: `golem-<version>.tar.gz` for the
Mac, whose `libexec/golem` is universal (Apple silicon and Intel), and
`golem-<version>-linux-x86_64.tar.gz` for Prompting Time's cloud instance. Prompting Time installs
one, so the machine needs neither Rust nor Node. Each holds one folder, `golem-<version>/`: the
manifest, `bin/`, `schemas/`, `README.md`, `LICENSE`, `libexec/golem`, and `page/dist`, the
plugin's page, with its fonts' license as `fonts-OFL.txt`.

GitHub Actions are off for this repository, so releases are built on a Mac with Docker, which
builds the Linux binary as linux/amd64 in Debian trixie's Rust image, the Debian release Prompting
Time's image runs. After the checks under Development pass, at the tagged commit:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
git tag v<version> && git push origin v<version>
scripts/build-release v<version>
gh release create v<version> --verify-tag --title "Golem <version>" --generate-notes \
  release/golem-<version>.tar.gz release/golem-<version>.tar.gz.sha256 \
  release/golem-<version>-linux-x86_64.tar.gz release/golem-<version>-linux-x86_64.tar.gz.sha256
```

`GOLEM_RELEASE_PLATFORMS=linux-x86_64` (or `macos`) builds one archive. `page/package.json` may
not install a `file:` package. `.github/workflows/release.yml` does the same steps if Actions are
turned back on, building the Linux archive on an Ubuntu runner.

## Development

Golem builds against eevee, which runs its CLIs and provider calls, as a git dependency pinned by
revision on [github.com/mattliu-mygit/rust-eevee](https://github.com/mattliu-mygit/rust-eevee)
(`crates/eval/Cargo.toml` and `crates/golem/Cargo.toml` name the same `rev`). To take a new eevee,
follow AGENTS.md's "Taking a new eevee or Ditto".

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
npm --prefix page run check:layout
```

Contributor conventions live in [AGENTS.md](AGENTS.md); the design is in
[specs/DESIGN.md](specs/DESIGN.md). Implementation is under `crates/` (`golem`: the binary, its
actions, the daemon, experiments, chat, and the Smol machines; `eval`: canonical JSON, the CLI
clients experiment steps call, token counting, and the hill-climb statistics), and the plugin page
under `page/src/`.

## Troubleshooting

- **An experiment stays in `pilot` with no events:** Golem's daemon isn't running. Prompting Time
  starts it, or run `bin/golem-run`.
- **A plan reports `missing_sandbox_runtime`:** a step sets `"tools": true` but no sandbox runtime
  is set; set it in Settings and restart Golem.
- **A step's calls fail with a sign-in error:** check its CLI on the Providers tab.

## License

[MIT](LICENSE)
