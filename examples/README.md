# Example configuration

Each file here is a scrubbed example of a file you write to configure Golem. Copy one, then change
its values; the names, hosts, and digests in them are stand-ins. `cargo test` loads each example
with the code that reads the real file, so an example that no longer fits fails the tests.

| Example | Copy to | What it configures |
| --- | --- | --- |
| `settings.example.json` | `~/.local/state/golem/settings.json` (`$XDG_STATE_HOME/golem/`) | Golem's settings: run database, sandbox runtime, OpenTelemetry export, and the chat's agent, model, and permissions. Prompting Time's Settings tab and Golem's page edit the same file. |
| `smol-runtime.example.json` | anywhere; the `sandbox_runtime` setting names it | The image and limits of the Smol machines that run tool-using steps on this Mac. |
| `eevee-config.example.toml` | `~/.config/eevee/config.toml`, or the file `$EEVEE_CONFIG` names | Which execution provider, if any, runs experiment calls, and the images their environments start from. |
| `golem.env.example` | `.env` in the checkout's root | Environment variables: the run database, the eevee config's path, and the OpenTelemetry collector and its token. |

The chat agent's read-only GitHub token has no file: it is stored in the macOS Keychain with
`golem set-github-token` (README, "Give the chat's agent a read-only GitHub token"). CLI logins
come from each CLI's own sign-in, on the Providers tab, or from the execution provider's secrets.

JSON has no comments, so the fields of the two JSON examples are described below. Optional fields
the examples leave out are listed with their defaults.

## settings.example.json

`schemas/plugin-settings.json` describes each field in full; Prompting Time draws its form from
it. Every field is optional, and changes apply when Golem next starts.

| Field | Example | Default when missing | What it does |
| --- | --- | --- | --- |
| `run_db` | `""` | `""`: `$GOLEM_RUN_DB`, else `runs.db` in the state folder | The SQLite file holding experiments and chats. A leading `~` is your home folder. |
| `sandbox_runtime` | `"~/golem-runtime/smol-runtime.json"` | `""`: steps with `"tools": true` report a problem unless the eevee config places them on a provider | The Smol runtime document below. Saving a path that isn't a file is refused. |
| `otel_export` | `"off"` | `"off"` | `on` sends each finished experiment as an OTLP trace to the collector the `.env` names. |
| `otel_export_content` | `"off"` | `"off"` | `on`, with export on, adds each call's prompt and answer to its span. |
| `chat_harness` | `"devin"` | `devin` | The agent new chats run: `devin`, `claude`, `codex`, `cursor`, or `custom`. |
| `chat_level` | `"full"` | `full` | `full`: the devin and claude agents run without asking, within Golem's deny list. `ask`: they ask in the chat first. |
| `chat_harness_model` | `"swe-2-high"` | `""`: the agent's own default | The model new chats on devin or cursor run, such as Devin's `swe-2-high`. |
| `chat_harness_command` | left out | `[]` | Only with `chat_harness = "custom"`, where it is required: the program and each argument, such as `["/home/me/bin/my-agent", "acp"]`. It must speak ACP over stdin and stdout. |

## smol-runtime.example.json

| Field | Example | Default when missing | What it does |
| --- | --- | --- | --- |
| `schema_version` | `"1"` | `"1"` | The document's format; only `1` is read. |
| `image` | an OCI reference ending `@sha256:<digest>` | required | The image each machine starts from: an OCI reference pinned by digest, or the path of a local `.smolmachine` file (a leading `~` is your home folder). |
| `image_digest` | `sha256:` and 64 hex digits | required | The image's digest. For an OCI reference it must appear after its `@`; for a local file it must be the file's SHA-256 (`shasum -a 256 <file>`). |
| `timeout_seconds` | `1800` | required | How long one tool-using call may run, at least 1. |
| `environment_overrides` | `HOME` `/root`, `PWD` `/workspace` | required | The guest's environment. It must set `HOME` and set `PWD` to `/workspace`; `PATH` defaults to `$HOME/.local/bin`, then `/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin`. |
| `executables` | the programs the image installs | `[]` | The image's programs, each a bare name, each once. A tool-using step's provider, such as `devin`, must be listed, or the plan reports `provider_not_in_runtime`. |
| `memory_mib` | left out | `4096` | Each machine's memory in MiB, at least 256. Smol's own default, about 232 MiB, is too little for an agent. |
