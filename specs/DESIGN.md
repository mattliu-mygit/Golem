# Golem design

Golem hill-climbs agent skills. A user asks a question in the Hill climbs chat, such as "do
labeled examples help my drafts?"; the chat's agent builds a dataset from the user's real past
work, writes skill variants and a plan, and starts an experiment; Golem runs every arm on every
item, has blind judges compare each draft with the real answer, and reports each arm against the
base with a 95% range. The user installs a winning skill only after confirming.

## Product model

```mermaid
flowchart LR
    U["User"] --> C["Hill climbs chat (ACP agent)"]
    C -->|"experiment-* actions"| E["Experiment: dataset, arm skills, plan"]
    E --> D["Daemon: pilot, then every item × arm × step"]
    D --> M["Model calls through eevee: local CLIs (Smol machine when tools: true), or a provider's environments"]
    M --> R["Judged rows, paired bootstrap, verdict, leaderboard"]
    R --> C
    R --> I["skill-install (confirmed, with backup)"]
```

Golem runs as a Prompting Time plugin: Prompting Time starts the daemon (`bin/golem-run`), shows
the page, runs the plugin actions the page and the chat's agent call, and lists signed-out
providers under Needs you through `status`.

Two stores hold different kinds of authority:

- The run database (SQLite) is the source of truth for experiments, their calls and events, and
  chats.
- The state folder (`$XDG_STATE_HOME/golem`) holds settings, the last provider check and sign-in,
  confirmation requests, each experiment's dataset, arm skills, and draft transcripts, each ended
  experiment's archive, and each chat's working folder.

Golem neither reads nor writes the CoreWeave Evaluations service.

## Parts

- **Plugin actions** (`bin/golem <action>`) read and write local state only and never start paid
  work. Paid, destructive, and file-installing actions (`experiment-start`, `experiment-resume`,
  `skill-install`, `chat-delete`, `sign-in`), and loosening a chat's agent to `full`
  (`chat-level`), go through Prompting Time's confirmation, which binds the request's fingerprint;
  chat messages are the exception, since confirming every message would make the chat unusable.
- **The daemon** claims waiting experiments (at most three at a time) and hosts each chat that has
  a message waiting. It is the only process that calls models or starts an agent. One daemon serves
  a run database and a state folder.
- **Experiments** pin the plan and copies of each arm's skill folder when they start, record every
  call as it ends, and on resume rerun only the calls that hadn't succeeded. A step with
  `"tools": true` runs each call in a copy-on-write branch of a warm Smol machine that sees only the
  call's files and reaches only its provider's API hosts and the servers its stored login names in `api_server_url`,
  `devin_webapp_host`, and `devin_api_url`.
- **Where calls run**: each kind of experiment call (drafts, judges, tool-using calls) runs on the
  Mac unless the eevee config names an execution provider for it, which then runs each call in an
  environment of its own made from Golem's image and deleted when the call ends. Golem runs every
  CLI, environment, and chat session through eevee (`github.com/mattliu-mygit/rust-eevee`). An
  experiment's estimate says where each kind runs and puts no price on a provider's environment
  time. Environments carry this install's random `owner` id (`<state>/provider-owner`) and
  `product=golem`, so the daemon's start lists the ones an earlier daemon's dead calls left, and
  only those, before it claims any experiment, then deletes them while experiments run; another
  Mac sharing the provider account, even with the same run database path, is never touched. A
  kind with no `[golem]` setting follows the config's top-level `default`, which applies to every
  product. A resumed experiment's tool-using calls stay where it pinned them (Smol and its image,
  or a provider and its image), since that is part of what it tests; drafts and judges follow the
  config as it is now. Measured on CoreWeave (exp-1c8dc6dd, 2026-12-18): an environment took
  about 10–23 s from create to ready (12–15 s for a tool call's on a new image), and a Codex judge
  call 25–32 s end to end, environment included.
- **Chats** run on eevee-chat, eevee's chat layer, with the agent the `chat_harness` setting
  names; the agent drives experiments with the `hill-climb` skill and Golem's actions as its tools,
  and its `experiment_new` tool links the experiments it creates to the chat. A chat on Devin,
  Claude, or Codex keeps eevee-chat's choice of model, effort, and the context size its agent
  compacts at, which the chat's picker (model, effort) and its context ring's popover (the size)
  change, and on Devin and Claude its own level, which its chip's menu switches; each change
  applies from the chat's next message. The chat's history lists
  past chats, newest activity first.
- **Transcripts and archives**: every CLI run of a draft call leaves its transcript as an ATIF
  file in the experiment's `transcripts/` folder, failed runs included. When an experiment ends
  (done, failed, or cancelled), the daemon packs its run database rows, folder, transcripts, and a
  copy of its dataset into `archives/<id>.tar.xz` and removes the loose transcripts; an archive
  written again after a resume keeps the earlier transcripts. Tools outside Golem read archives,
  for example to upload drafts and scores elsewhere.
- **Telemetry**, off by default, exports each finished experiment as one OTLP trace.
- **Where Golem runs**: on a Mac, or on Prompting Time's Linux x86_64 cloud instance, each from its
  own release archive with the same start command. The cloud has no Keychain, so no read-only
  GitHub token, and no Smol, so tool-using steps there need an execution provider; everything
  else works the same.

## Trust boundaries and limits

- The page is sandboxed and acts only through the manifest's actions.
- Experiment steps' CLIs run with only platform essentials and stored credential locations, with
  tools denied, except tool-using steps, which run inside a Smol machine instead.
  On a provider, a call's CLI signs in from the provider's secret, never the Mac's login, and its
  output comes back only through eevee's redaction of that login.
- A chat's agent works with its own tools and sign-in in its chat folder. By default
  (`chat_level` full) a Devin or Claude agent runs without asking, refused only what Golem's deny
  list names: other users, pushes and gh's named GitHub writes, credentials and the Mac's
  settings, global installs, and writes to the user's keys, configs, and agent settings, installed
  skills, and Golem's state but its experiment and chat folders. At `chat_level` ask it asks in
  the chat before anything its mode doesn't allow. A Codex agent, which takes no deny list, runs at
  `auto` at both settings, in its workspace sandbox with the network on, so it can push (with the
  user's git login) and reach another machine over `ssh` without asking; its `gh` writes fail when
  the stored GitHub token is read-only. A Cursor or custom agent asks at both settings. Golem's own
  actions run without asking on every agent. No agent can confirm a
  paid start, a resume, or an install itself; the user does those on the page. Its `gh` reads
  GitHub as the read-only token the user stored with `set-github-token` (`GH_TOKEN`); without one
  it uses the user's own login, which can write, and the daemon warns once per start.
- Judges are models: a verdict says how sure the comparison is over the items run, not that the
  winning skill is better in general.

## Current-contract policy

This is a pre-release product. The run database is disposable state and is never migrated: a
database another schema wrote is refused. Golem reads only the formats it writes; data an older
Golem left is converted once, outside the code.
