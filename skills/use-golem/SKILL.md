---
name: use-golem
description: Use when asked to check, read, or drive Golem from a terminal or another agent session: a Golem chat, a hill-climb experiment's status or results, resuming or installing from one, Golem's settings or telemetry export, its daemon, or where Golem keeps its state.
---

# Use Golem from the command line

Golem is a Prompting Time plugin that hill-climbs agent skills. Its page has a chat with an agent
and the experiments that agent plans. Everything the page does is an action of one binary,
`bin/golem` in Golem's folder (the checkout or the release Prompting Time installed), and every
action prints JSON. `bin/golem --help` lists them, and `bin/golem <action> --help` gives the flags.

To design an experiment (dataset, split, plan, reading results), follow the
[`hill-climb`](../hill-climb/SKILL.md) skill. It names the chat agent's tools; each tool is the
action of the same name with dashes, such as `experiment_plan` and `bin/golem experiment-plan`.

## The rules that keep the user safe

- **Confirmed actions are the user's.** `experiment-start`, `experiment-resume`, `skill-install`,
  `chat-level`, `chat-approve`, `chat-delete`, and `sign-in` spend money, write files, or let an
  agent act. Each takes `--print` or `--expect <fingerprint>` as its last arguments. You may run
  `--print`, which saves the request in the state folder and prints the file's path and
  `fingerprint: <64 hex digits>`; it runs nothing. Then ask the user to press Start, Resume,
  Install, or the chat's buttons on Golem's page, where Prompting Time shows the request and asks
  them to confirm. Never run `--expect` yourself: it runs only when Prompting Time runs it after
  the user confirms, and from your shell it refuses with exit 1 ("only Prompting Time's
  confirmation runs this; nothing ran", or "an agent started this" in a Golem chat).
- **Never edit Golem's state by hand.** The run database (`runs.db` and its `-wal`, `-shm`, and
  lock files), `settings.toml`, and the `*-request.json` files are written by actions and the
  daemon only. Change settings with `save-settings`, and experiments and chats with their actions.
  A database another schema wrote is refused, not migrated.
- **Don't run `sign-in` to test.** Starting `codex login` deletes the user's Codex login, even if
  it is cancelled. `check-providers` checks sign-in without calling a model or spending.

## Chats

A chat holds one agent (Devin by default) that follows hill-climb with Golem's actions as tools.
The daemon runs its turns; the actions only write the database.

```bash
bin/golem chat-new --ai claude            # devin, claude, or codex at its CLI's default model;
                                          # without --ai, the chat_harness setting's agent
bin/golem chat-send --item chat-1a2b3c4d "Which judge should score my review drafts?"
bin/golem chat-read --item chat-1a2b3c4d  # messages, tool calls, approvals, queue, experiments
bin/golem chat-read --item chat-1a2b3c4d --limit 20   # only the newest 20 items
bin/golem chat-list --query review        # a page of chats, newest activity first
```

- `chat-read`'s `chat.status` is `idle`, `waiting` (the daemon hasn't started the turn),
  `running`, `needs_you`, or `stopping`. Poll it every minute or so; a chat stuck at `waiting`
  means no daemon runs.
- A long chat reads in windows: `--limit N` gives the newest N items, oldest first, with
  `chat.first_seq` (the first one's place in the chat, from 0), `has_older`, `has_newer`, and
  `total`; `--before <first_seq>` gives the N before those, and `--after <seq>` the items added
  after one. An item keeps its seq as it changes.
- A message sent during a turn waits in `chat.queue`. `chat-steer` stops the turn and sends its
  message next; `chat-cancel` stops the turn and holds the queue until `chat-queue-resume`.
- `chat-send` and `chat-steer` are not confirmed, though each turn spends on the agent's
  account. Send only what the user asked you to send.
- At `needs_you`, an item with `kind` `approval` or `question` and `status` `waiting` holds what
  the agent asks. Its answer is `chat-approve --item <chat> --request <item id> --option <option
  id>` (or `--answer <text>` per question), which is confirmed: show the user the request and let
  them answer on the page.
- `chat-choices <ai>` lists models; `chat-choose --item <chat> '{"ai": "devin", "model": "<model>"}'`
  picks one from the chat's next message, on the chat's own AI only.

### Levels: what `chat_level` means

Each devin or claude chat runs at a level of its own, which it takes from the `chat_level` setting
when it is made:

- `full` (the default): the agent runs commands and edits files without asking; Golem's deny list
  (sudo, pushes and GitHub writes through `gh`, the Keychain, ssh, global installs, writes to the
  user's configs, agent settings, installed skills, and Golem's state) is all that stops it.
- `ask`: the agent asks in the chat before anything but Golem's tools and read-only commands, and
  each answer is confirmed.

Codex runs in its workspace sandbox at both levels; Cursor and a custom agent always ask. The
chip in a chat's composer changes the level: saving `ask` (`save-settings '{"chat_level":
"ask"}'`) takes every chat to ask from its next message, with no confirmation; going to `full` is
`chat-level --item <chat> full`, confirmed, which also saves `full` so new chats start there.
`save-settings` refuses `chat_level` from a chat's agent.

## Experiments

```bash
bin/golem experiments                         # every experiment, newest first, with its verdict
bin/golem experiment-status --item exp-1a2b3c4d   # status, progress, events, error, cost
bin/golem experiment-results --item exp-1a2b3c4d  # comparison, verdict, accepted, leaderboard, views
bin/golem experiment-calls --item exp-1a2b3c4d    # every model call: step, item, arm, status, duration
bin/golem experiment-cancel --item exp-1a2b3c4d   # not confirmed; the daemon stops its calls
```

- `status` is `draft`, `pilot`, `running`, `done`, `failed`, or `cancelled`. One that stays at
  `pilot` with no events means no daemon runs.
- A `failed` one names its cause in `error`. After an outage or spend cap, the user resumes it:
  you run `bin/golem experiment-resume --item <id> --print` to show what the calls left may cost,
  and they press Resume. Succeeded calls are kept. A wrong plan or skill needs a new experiment,
  since both freeze at start.
- `skill-install --item <id> --arm <arm> --name <folder> --label <label>` writes a `done`
  experiment's arm to `~/.claude/skills/<folder>/SKILL.md` after backing up the old folder to
  `~/.claude/skill-backups/<date>-before-<label>/`. Suggest the arguments; the user installs.

Exit codes: 1 an error or refusal, 2 a configuration error, 10 the plan changed since you read
it (read it again), 13 a confirmed request changed since `--print` (print it again).

## Settings

```bash
bin/golem get-settings
bin/golem save-settings '{"otel_export": "on"}'   # only the keys that change
```

`schemas/plugin-settings.json` describes each key: `run_db`, `sandbox_runtime`, `otel_export`,
`otel_export_content`, `chat_harness`, `chat_harness_model`, `chat_harness_command`, and
`chat_level`, with the default a missing key takes; `examples/settings.example.toml` shows them.
`save-settings` refuses a value the schema doesn't allow, naming the key.

Telemetry: `otel_export` `on` sends each finished experiment as an OTLP trace to
`OTEL_EXPORTER_OTLP_ENDPOINT` (default `http://localhost:4318`) with `OTEL_EXPORTER_OTLP_HEADERS`,
from the environment or the repository's `.env`. `otel_export_content` `on` adds every call's
prompt and answer, which hold the user's dataset and skills, so turn it on only when the user asks.

## The daemon

Prompting Time starts the daemon with `bin/golem-run`; it runs experiments and chat turns. Only
one daemon may use a run database, so don't start a second with `bin/golem daemon`. The daemon
reads `run_db`, `sandbox_runtime`, and the telemetry settings when it starts, and a chat's agent
reads `chat_level` when it starts. After changing them, or installing a new `libexec/golem`,
restart it in place:

```bash
pkill -USR1 -f 'golem-run daemon'   # re-executes once no experiment or chat turn runs
```

## Where state lives

`$XDG_STATE_HOME/golem`, by default `~/.local/state/golem`:

- `settings.toml`, `runs.db` (unless `run_db` or `GOLEM_RUN_DB` names another), `run.lock`
- `experiments/<id>/`: the dataset, arm skills, the copies of them frozen at start
  (`pinned-skills/`), and transcripts; an ended experiment is packed into
  `archives/<id>.tar.xz`
- `chat-work/<id>/`: each chat's working folder; `chats/`: the agents' sessions
- `<action>-request.json`: what the last `--print` saved

The chat picker's model lists live in `$XDG_CACHE_HOME/golem` (default `~/.cache/golem`).

## Common mistakes

- Running `--expect` after `--print` because "the user asked to start it". The user confirms in
  Prompting Time; tell them what to press.
- Reading `runs.db` with `sqlite3` to answer a question an action answers. Use `experiments`,
  `experiment-status`, `chats`, or `chat-read`.
- Expecting a setting to apply at once. Restart the daemon with SIGUSR1.
- Passing a plan or view as several arguments. Each is one JSON argument, quoted.

More: README's "Settings and state", "What the chat's agent may not do", and "Export
experiments as OpenTelemetry traces"; `prompting-time-plugin.json` for each action's description.
