# Golem

Golem hill-climbs agent skills as a Prompting Time plugin: the Hill climbs
page's chat hosts an agent that builds datasets from the user's past work,
writes skill variants, and drives experiments that compare them, and
`skill-install` installs a winner after the user confirms. The package, binary,
and plugin are all `golem`. Golem does not read or write CES.

## Communication

For direct questions, answer concisely—usually one or two sentences plus only
the minimum useful elaboration. Let follow-up questions drive deeper
explanation instead of preemptively expanding into a full walkthrough.

## Engineering proportionality

Optimize guarantees and architecture for the service's actual product goals and
risk level. A service does not need to be perfect when the implementation,
operational, or maintenance cost of stronger guarantees is substantially larger
than their practical benefit. For meaningful design choices, compare the
benefits, costs, failure modes, and reversibility explicitly, then choose the
simplest design whose tradeoffs are acceptable. Do not preserve complexity only
because it provides a theoretically stronger guarantee.

Match planning and documentation effort to the size of the change. Small,
localized changes normally need only a concise implementation outline in the
task; do not create standalone design or plan documents unless the behavior,
architecture, or tradeoffs are genuinely complex or the user requests one.

## Setup

Golem is one Rust binary, `libexec/golem` (crate `crates/golem`), which
`bin/golem` and `bin/golem-run` run; `crates/eval` is its library (canonical
JSON, the CLI clients experiment steps call, token counting, and the hill-climb
statistics). It builds against eevee, which runs every CLI call, provider environment, and chat
session, as a git dependency on github.com/mattliu-mygit/rust-eevee pinned by revision.
Use the lockfiles rather than ad hoc installs:

```bash
cargo build --release --locked && mkdir -p libexec && install -m 755 target/release/golem libexec/golem
cd page && npm ci
```

After installing a new `libexec/golem`, `pkill -USR1 -f 'golem-run daemon'`
restarts the running daemon onto the new build without Prompting Time's Stop
and Start: it re-executes in place once no experiment or chat turn runs.

## Verification

Run the Rust gates from the repository root (`cargo test` includes
`page_types_are_current`):

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
bash -n bin/golem bin/golem-run scripts/build-release
```

Run the Prompting Time plugin page's gates from `page/`, whose
`solid-ditto` dependency is the Ditto component library on npm:

```bash
npm test
npm run typecheck
npm run build
npm run check:layout
```

To try an unpublished Ditto, run `npm pack` in its checkout and `npm install --no-save
<path to solid-ditto-x.y.z.tgz>` in `page/`; after the release is on npm, `npm install
solid-ditto@x.y.z` updates the lockfile.

`check:layout` opens the page's routes with the fake host in the installed
Google Chrome, wide and as narrow as Prompting Time's plugin pane, and fails
when the page is taller or wider than the window, which happens when something
escapes the app's own scrollers, when a narrow window keeps the sidebar open
beside the tab, or when the chat's experiment panel scrolls sideways.

`scripts/build-release` (no tag) builds the release archives in `release/`, the Mac's and,
in Docker as linux/amd64, the Linux x86_64 one Prompting Time's cloud instance installs;
`GOLEM_RELEASE_PLATFORMS=linux-x86_64` (or `macos`) builds one. Delete `release/` afterwards.

Golem runs on macOS and on Linux x86_64, Prompting Time's cloud instance, where each plugin runs
as a user of its own with no Keychain, Smol, Docker, or Cursor, and only its own folders and
`/tmp` writable (README's "Run on Prompting Time's cloud instance"). Keep anything macOS-only
behind `cfg!(target_os = "macos")` with a stated fallback, as `github_token::KEYCHAIN` is, and
don't run a program Prompting Time's image (`deploy/Dockerfile` in prompting-time) lacks, such
as `xz`, which is why archives are packed in process.

Golden fixtures hold the retired Python implementation's answers: canonical JSON
(`crates/eval/tests/fixtures/canonical-golden.json`) and the CLI judge clients
(`cli-providers-golden.json`, through the stand-in CLI
`crates/eval/tests/fixtures/fake-judge-cli`). They pin behavior: change one only
when the behavior is meant to change, and say so. `crates/golem/data/prices.json`
holds the API list prices experiment cost estimates read. Black-box tests in
`crates/golem/tests/` run the binary against a temporary state folder and a run
database the binary made.

`page_types_are_current`, which `cargo test` runs (and `npm run check:types` runs
alone), checks that `page/src/shared/api.gen.ts` matches the Rust page types
(`crates/golem/src/page_types.rs`, rendered by ts-rs); `npm run generate:types`
rewrites it.

Prefer focused tests while iterating, then run all gates before declaring
completion.

## Taking a new eevee or Ditto

Prompting Time and its plugins (Golem, Rotom, Whooper, Trubbish) move to the same eevee commit
and the same Ditto version in one pass, so each lockfile has one `eevee-os` and one Ditto.

- **eevee:** read `git log --oneline <old>..<new>` in rust-eevee; a subject with `!` changes
  something Golem calls, and its message says what to do instead. Set the new rev on every eevee
  crate in `crates/golem/Cargo.toml` (normal and dev dependencies) and `crates/eval/Cargo.toml`,
  run `cargo update -p eevee -p eevee-sandbox -p eevee-chat -p eevee-os`, and pin
  `prompting-time-plugin` at a Prompting Time commit whose `eevee-os` is the same rev, so
  `Cargo.lock` holds one `eevee-os`. The chat tests' stand-in agents (`eevee::fake`) and
  `golem-fake-provider` (`eevee_sandbox::fake::serve_main`) come with it; nothing is copied.
- **Ditto:** read the release commits' messages in solid-ditto for breaking changes, then set
  `solid-ditto` in `page/package.json` and run `npm install` in `page/`. The page's link to
  Prompting Time and its fake host's protocol come from `solid-ditto/plugin-page`.
- Then run the checks above.

## Architecture map

- [`specs/DESIGN.md`](specs/DESIGN.md) — product purpose, parts, and boundaries
- [`skills/hill-climb/SKILL.md`](skills/hill-climb/SKILL.md) — the workflow the
  chat's agent follows, with the plan format
- [`skills/use-golem/SKILL.md`](skills/use-golem/SKILL.md) — for an agent outside the
  chat: the CLI actions, what only the user confirms, settings, the daemon, and state; it can
  be linked into `~/.agents/skills` or `~/.claude/skills`, as `hill-climb` can
- `crates/golem/` — the binary: plugin actions (`main.rs`), the daemon
  (`daemon`), the run database (`db`), skill hill-climb experiments the daemon
  runs from a saved plan (`experiments/`, with cost estimates in
  `experiments/cost.rs` and prices in `data/prices.json`), the Hill climbs
  page's chat on eevee-chat, eevee's chat layer, whose host the daemon runs over
  the run database's chat tables, with the agent the `chat_harness` setting
  names and Golem's actions as its tools (`chat/`), the Smol CLI and runtime document
  tool-using steps run in (`smol/`), provider checks and sign-in (`providers`,
  `signin`), settings, the optional OTLP trace export of finished experiments
  (`telemetry`), and the page types
- `crates/eval/` — canonical JSON, the CLI judge clients (`judges/cli.rs`),
  token counting, and paired statistics (`hillclimb`)
- `page/` — the page Prompting Time shows; its tests sit beside `page/src/`

Specifications describe product intent, observable behavior, boundaries,
invariants, tradeoffs, and current architecture. Do not duplicate class/function
inventories, schemas, route tables, algorithms, or framework details that an
agent can read from source, CLI help, or tests.

## Current commands

The entry point is `bin/golem` (the binary `libexec/golem`). Use command
`--help` for arguments and defaults.

- the JSON plugin actions Prompting Time runs, as `prompting-time-plugin.json`
  declares them, and `daemon`, which `bin/golem-run` starts
- the `experiment-*` actions and `skill-install`, which an agent drives with the
  skill `skills/hill-climb/SKILL.md`; each experiment's dataset, arm skills,
  and draft transcripts (`transcripts/`, ATIF) live in
  `<state>/experiments/<id>/`, and an ended experiment is packed into
  `<state>/archives/<id>.tar.xz`, which replaces its loose transcripts
- the `chat*` actions, the page's chat with that agent, which are eevee-chat's actions on
  the run database's chat tables (`chat::ChatStore` implements eevee-chat's `Store` over them,
  with no schema change; `chat/mod.rs` says how each table maps): they only write the
  database, and the daemon's eevee-chat host runs each turn on an eevee session of the chat's
  agent in its working folder, `<state>/chat-work/<id>/`, outside `<state>/chats/`, which
  eevee-chat's deny list refuses the agent's file tools. A message sent during a turn is queued
  (`chat-queue-edit`, `chat-queue-remove`) and runs when the turn ends; `chat-steer` stops the
  turn and runs its message next; `chat-cancel` stops it and holds the queue. `chat-list` pages the
  chats for the chat's history (eevee-chat's list, with Golem's ids; each head's summary is made
  from the rows, not kept); `chat-read` prints the whole chat, or with `--limit`, `--before`, or
  `--after` a window of its items by seq (eevee-chat's `read_window`, which `ChatStore` answers
  from only the window's rows); `chat-choices` and `chat-choose` are the picker's models and the chat's
  choice of them; `chat-level` (confirmed) takes a chat to full and `save-settings` with
  `chat_level` ask takes every chat to ask, from its next message (eevee-chat's `set_setting`). `chat-approve` (confirmed) answers
  what the agent waits on. `chat-delete` (confirmed) deletes a chat no host holds at once and
  marks a held one deleting, and the host stops its turn and session before deleting it;
  experiments stay, unlinked. `mcp` serves the agent Golem's tools (`chat/tools.rs`), which the
  agent's CLI starts: `experiment_new`, which links the experiment to the chat, and the plan,
  status, results, and view actions; never a confirmed action. Chat tests run eevee's stand-in
  agents, from `eevee::fake` (a dev-dependency on `eevee` with its `fake` feature)
- `set-github-token` and `github-token-status`, which the user runs by hand: the chat agent's
  read-only GitHub token in the Keychain (`github_token.rs`), which each chat's session gets as
  `GH_TOKEN`; on Linux, which has no Keychain, both refuse and no token is stored. Tests put the stand-in `crates/golem/tests/fixtures/fake-security`
  first on `PATH` for every daemon and action that reads it; never touch the real Keychain

Commands exit 2 on a configuration error and 1 on any other error.

## Prompting Time plugin

- The plugin side of Prompting Time's contract comes from Prompting Time's crate
  `prompting-time-plugin`, pinned by rev: the confirmation (`confirm`), status format 2
  (`status`), `get-settings` and `save-settings` over `<state>/settings.toml`, checked against
  `schemas/plugin-settings.json` and Golem's own checks (`settings`, with `settings.rs`'s `tidy`),
  and the schemas Golem's tests check against (`schemas`).
  `prompting-time-plugin.json` must fit its manifest schema, which rejects unknown keys.
- Each action declares `timeout_seconds`, how long Prompting Time lets it run
  before it kills the action's process group: 120 for actions that only read or
  write local state, longer for `sign-in`. A child in a process group of its
  own, such as `sign-in`'s login CLI, survives that kill, so the action must
  stop it first. `crates/golem/tests/manifest.rs` checks every action declares
  one.
- Only one daemon may use a run database: each holds an
  exclusive lock on `<db>.daemon-lock`, and `bin/golem-run` allows one daemon
  per state folder. Actions hand experiments to the daemon through
  `experiments.stage_claim` (NULL = waiting) and chat turns through
  `chats.claim`; never run paid work or start an agent in an action.
- Plugin state (settings, provider check and sign-in, the provider owner id, confirmation requests,
  experiment and chat folders, experiment archives, and the `runs-changed` file
  Prompting Time watches) lives in
  `$XDG_STATE_HOME/golem`, default `~/.local/state/golem` (`eevee_os::dirs::state_dir`, which
  ignores a relative `XDG_STATE_HOME` and refuses to guess without `HOME`); tests point
  `XDG_STATE_HOME` at a temporary folder. The chat picker's model lists, which the CLIs give
  again, live in `$XDG_CACHE_HOME/golem/chat-choices` (`state::cache_dir`) instead. The run lock, signals, whole-file writes, and the
  Smol CLI's time-limited commands, which stop everything a command started, come from
  `eevee-os` too. Each whole-file write names its file's mode: 0o600 for everything in the state
  folder, which holds sign-in codes and private work; only an installed `SKILL.md` is 0o644.
- An action marked `confirm: true` must accept `--print`, which only saves and
  fingerprints its request, and `--expect <sha256>`, which runs only when the
  request rebuilt now, never the saved file, still has that fingerprint. `main` takes the
  flag off the end of the arguments (`prompting_time_plugin::confirm::parse`) for each
  action in its `CONFIRMED` list, which a test checks against the manifest, and refuses
  arguments that hold either flag elsewhere. Mark
  paid, file-installing, and destructive actions confirm. Chats are the exception:
  `chat-send` and `chat-steer` start a paid agent turn without confirmation, because
  confirming every message would make the chat unusable. `chat-approve` is confirmed: an
  answer lets the agent run what it asked to, so `--print` saves eevee-chat's text for it
  (the chat, its context, what the agent asks, the answer, and the guidance) and `--expect`
  records the answer with that text's fingerprint, which the host checks against the request
  it holds before it answers the agent. The agent runs at its chat's own level, which a new chat
  takes from the `chat_level` setting (a chat from before runs at the setting): `full`, the
  default, where nothing asks and the deny list is all that stops it, or `ask`, where it asks in
  the chat before anything its mode doesn't allow. Going to `full` on a chat is `chat-level`,
  confirmed; saving `chat_level` full in Settings changes only new chats, and saving ask, with no
  confirmation, makes every chat ask. `save-settings` refuses `chat_level` from a process the
  chat's agent started.
- The chat's agent runs at `full` by default because Matt approved it as Whooper's
  reviews and fixes do (Whooper ruling W11): "probably never ask unless it's
  harmful". `full` is Devin's bypass mode with the deny list as eevee's `reject` rules
  (`DevinOptions::reject`: a hook that refuses the call and lets the turn go on, where a
  deny rule alone ends the turn with no answer), and Claude Code's bypassPermissions mode
  with the list as `--disallowedTools`. Codex runs at `auto`, its workspace sandbox, at both
  settings, since it has no rules by name; with the network on that the agent reads with, it can
  run `git push` (with the user's git login) and `ssh` without asking, and `gh` writes fail only
  when the stored GitHub token is read-only. Matt decided on 2026-12-23 that Codex chats stay at
  `auto` and may push rather than ask at every command. Cursor, which has no such mode, and a
  custom command ask.
  The list is eevee-chat's (`eevee_chat::deny`) with Golem's state, of which only
  `experiments` stays writable, and the run database (`chat/spec.rs`); Golem renders it for
  Devin and Claude itself, since eevee-chat refuses a chat with its list on an agent that takes
  no rules. Its path rules bind only the CLI's file tools, not shell commands. The daemon
  warns once per start, as the first session at `full` opens.
- The chat's agent gets Golem's actions as tools (`chat/tools.rs`, served by `golem mcp`),
  which run without asking at every level (on Codex because eevee-chat sets
  `approved_mcp_servers` for them), and on Devin and Claude eevee-chat's read-only commands
  (`du`, `ls`, `git status`, `gh pr view`, …), which run without asking at `ask` too; Codex takes
  no such list, and its sandbox decides. A confirmed action is
  never a tool: the agent asks the user to press Start, Resume, or Install on the page, where
  Prompting Time asks them to confirm. Since an agent at `full` could run `golem ... --print`
  and then `--expect` from its shell, every confirmed action refuses `--expect` (exit 1) in a
  process the chat's agent started (eevee-chat's host sets `EEVEE_CHAT_AGENT` in each session's
  environment) and in any process whose parent isn't Prompting Time, such as an agent's shell
  in a terminal; `prompting_time_plugin::confirm::confirm` checks both, and `bin/golem` `exec`s
  the binary so Prompting Time stays its parent. They stop an agent that tries by mistake or
  because a text told it to; one set on getting around them, which runs as the user, isn't
  stopped, so they aren't a boundary. Black-box tests run as Prompting Time would by setting
  `PROMPTING_TIME_PLUGIN_TEST_CONFIRM=1` (`tests/common`), which only a debug build reads, so
  install Golem from a release build.
- A refused action prints its reason to stderr and exits 1, or 13 when a
  confirmed request changed, so Prompting Time previews it again and asks.
- `experiment-plan` and `experiment-start` name the plan revision the caller
  read (`--revision`) and exit 10 when the store's compare-and-swap refuses
  them, so the page or agent reads the experiment again.
- Never run a real provider login command in tests; use fake CLIs on a temporary
  `PATH`. Starting a real `codex login` deletes the user's Codex login.
- Tests that place calls on an execution provider point `EEVEE_CONFIG` at a config in their
  temporary folder whose provider command is `golem-fake-provider` (`src/bin`, eevee-sandbox's
  fake provider, feature `fake`), with its state in `FAKE_PROVIDER_STATE`; never a real provider.
  Their `PATH` holds only stand-in CLIs and `/usr/bin:/bin`.
- eevee runs `<cli> --version` before each local call and refuses a version below its minimum
  (`eevee::registry::Cli::minimum_version`), so a stand-in CLI answers `--version` with the
  CLI's last tested version in its real format, without recording it as a call.

## Code conventions

- Every child process, tests' included, starts under eevee-os's spawn lock
  (`eevee_os::spawn::Spawn`'s `spawn_locked`, `output_locked`, `status_locked`), which eevee
  takes for the agents it starts in the same process; otherwise a child can inherit another's
  pipes on macOS and keep its reader waiting. `clippy.toml` refuses std's own `spawn`,
  `output`, and `status`.
- A local CLI provider is one `Provider` variant in `crates/eval/src/judges/cli.rs`
  holding its retries and answer parsing. Draft and judge calls run each attempt through
  eevee (`eevee::once::run_once`, level `none`, `settings: none`), which owns the CLI's
  command line, isolated home, minimal environment, Devin's session cleanup, and the
  transcript; Golem adds `WANDB_MODE=disabled` and `WEAVE_AGENT_ADAPTER_DISABLE=1` and gives
  each attempt an empty folder of its own. Every run streams, and Golem reads the answer
  from the CLI's output as it printed it. A CLI a signal ended reports exit minus the signal
  locally and `128 +` the signal on a provider. A draft call asks for transcripts: Devin's
  `--export` is kept as is, and the others' events become ATIF through eevee
  (`crates/eval/src/judges/atif.rs` re-exports `eevee::atif`).
- Provider checks (`providers.rs`) are eevee's sign-in check (`eevee::once::signed_in`), run in
  the home and environment each CLI's calls get (`eevee::once::status_env`): eevee's isolated
  home with level `none`'s files, so Devin's first-run banner stays off stdout and Cursor sees
  the user's `cli-config.json`.
- Experiment steps' CLIs receive only platform essentials and stored
  credential locations, never arbitrary parent secrets or token/proxy variables.
  Claude is tool-disabled. Codex uses a deny-by-default filesystem profile with
  an isolated `HOME`; only its empty workspace and minimal runtime paths are
  readable, and network, web search, apps, login shells, customizations, and
  persistence are disabled.
  Devin, which runs Claude models without the `claude` CLI, can't turn its tools
  off. It runs with an isolated `HOME` that links only Devin's stored login, so
  the user's rules, config, and plugins don't load, and with an explicit
  `--config` in that home that denies every tool (read, edit, grep, glob, exec,
  fetch, MCP), and its prompt opens by saying it has no tools, because a denied
  tool request ends the turn with no answer. It starts from an empty workspace folder of its
  own with the prompt in a file outside it, and each call's session is deleted when the call
  ends, a call a timeout or cancel kills included. Devin still loads plugins its account's team
  manages and offers tools the deny rules can't name, such as `skill` and
  `ask_user_question`, so the config also turns subagents and personal plugins off and a
  `PreToolUse` hook rejects every tool call.
  A draft or judge call placed on an execution provider runs through eevee
  (`experiments/placement.rs`, `Placement::for_calls`): the same command line in an environment
  of its own that reaches only its CLI's hosts, with no stored login from the Mac, signed in from
  a provider secret, its output read back only through eevee's redaction. Creating the
  environment (pulling its image included), the login, and the `put` have eevee's setup budget
  (`ProviderPlacement::setup_timeout`, `DEFAULT_SETUP_TIMEOUT`, 10 minutes), so a slow image pull
  never eats a call's time: the call's timeout (360 s for a draft or judge call, 30 minutes for a
  tool-using call) covers only the CLI, and the environment lives the setup budget plus the
  call's timeout plus 5 minutes. A tool-using
  call placed there runs through eevee too (`experiments/vm.rs`, `Sandbox::from_placement`):
  Devin at level `full` in an environment of its own made from `tools_image`, with the skill
  folder and the item's files mounted read-only at `/skill` and `/in`, an empty `/out`, and
  `/out/answer.json` its answer file. Golem never sees a secret's value: what comes back from an
  environment (a Devin export, a tool call's transcript, answer, and output, which goes to
  files there rather than streaming) comes only through eevee's redaction there, which reads
  each file once and prints it without the login, never by `get`, and a path holding anything
  but a plain file, or a file over eevee's 64 MiB cap, fails the call. Golem makes no snapshot
  on a provider. Every environment carries the labels `owner` (this install's random id in
  `<state>/provider-owner`, `placement::provider_owner`; Smol machines keep the run database's
  tag), `product=golem`, `experiment`, `kind`, and `job`; the daemon's start deletes the ones labeled
  with its owner and product on every provider the config names for Golem
  (`daemon::remove_leftover_environments`), listing them before it claims any experiment so it
  never deletes its own calls' environments. Estimates say where each kind of call runs, with
  no dollar figure for a provider's environment time.
  Cursor's `agent`, for experiment steps only, runs `agent -p` in read-only ask
  mode with auto-update off and a `HOME` and empty workspace of the call's own: the home links only
  Cursor's stored login and holds the user's `cli-config.json` with permissions
  denying every tool, the prompt opens with the same no-tools line, and the
  call's folder is deleted when the call ends.

## Data compatibility

Golem reads only the formats it writes today: the run database at its schema version
(`db::SCHEMA_VERSION`), by default `<state>/runs.db` (the `run_db` setting or `GOLEM_RUN_DB`
names another), chat items in eevee-chat's format, and `<state>/settings.toml` as the schema
allows it. Data an older Golem left is converted once, outside the code, when a change needs it,
as `scripts/settings-json-to-toml` turns an older Golem's `settings.json` into `settings.toml`; add no readers, fallbacks, or
migrations for old forms. The database is disposable pre-release state: a database another
schema wrote is refused.
