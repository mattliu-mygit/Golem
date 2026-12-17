//! Tool-using calls (a step with `"tools": true`), each in its own Smol machine, a branch of a
//! warm machine the experiment starts once per provider and skill folder:
//!
//! ```text
//! first call:  smol machine create  [-v <skill_dir>:/skill:ro]
//!                                   --allow-host <the provider's API hosts only>
//!              smol machine start --branchable                     (the warm machine)
//! each call:   smol machine branch --from <warm machine>           (under a second)
//!              guest: unpack the item's files into /in (items/<id>.json and its context files,
//!                     never answers/ unless the plan's hidden_answers exception let a context
//!                     file come from there), make /out
//!              guest: command -v devin                    (the image must have the agent)
//!              guest: write ~/.local/share/devin/credentials.toml, umask 077, from a secret env
//!                     variable
//!              guest: devin -p --permission-mode dangerous --respect-workspace-trust false -- …
//!              guest: read /out/answer.json, a plain file only, as the call's answer
//!              host: delete the branch (always: success, failure, timeout, cancel)
//! the end:     delete the warm machines (when the experiment's Sandbox is dropped)
//! ```
//!
//! Creating a machine from the runtime's image took 10 to 280 seconds on a busy Mac (Smol CLI
//! 1.32.2, a 446 MB `.smolmachine`); a branch took under a second. A branch keeps its source's
//! shared folders, so the call's files go in and its answer comes out through guest commands
//! rather than per-call shared folders.
//!
//! On the Mac a full-tool `devin -p` could read anything the user can, reach any host, and use
//! the user's keys; in the machine only the call's files exist, traffic is limited to the model
//! API, and the agent's sessions vanish with the branch. Branches copy the warm machine on
//! write, so nothing one call writes reaches the warm machine or another call.
//!
//! When the execution-providers config places tool-using calls on a provider
//! (`Sandbox::from_placement`), the machines are its environments (`remote_machine`): the call's
//! files go in by `write_file`, Devin's login is the environment's secret rather than a command's
//! environment variable, and the transcript, the answer, and the agent's output (which goes to
//! files there) come back only as a command there prints them without that login
//! (`remote_calls::REDACT_SCRIPT`), so its value never leaves the environment. The Smol runtime
//! plays no part there.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use golem_eval::judges::cli::Provider;
use serde_json::{Map, Value, json};

use super::dataset::Item;
use super::placement::Placement;
use super::plan::{Plan, Problem, problem};
use super::{remote_calls, remote_machine};
use crate::smol::machine::{
    Cancelled, CliMachine, ExecError, ExecOptions, ExecResult, MIN_TOOLS_SMOL_VERSION, Machine,
    MachineSpec, machine_name, smol_executable_at_least,
};
use crate::smol::runtime::{self, SandboxRuntime};
use crate::smol::{Failure, safe_error, tar};

/// The hosts a machine running Devin may reach.
///
/// On Smol CLI 1.35.0 and newer, a branch of a machine made from the runtime with these hosts
/// reaches api.devin.ai but neither example.com's name nor its address (the ignored test
/// `a_real_branch_reaches_the_model_api_and_not_example_com`). UNVERIFIED: which hosts
/// `devin -p` itself needs was not measured. `api.devin.ai` is Devin's API host. `app.devin.ai` is a guess for its login and session
/// service. Phase 5's manual check (a real `devin -p` in a machine) must confirm this list; a
/// host missing from it shows as a DNS failure in the call's error.
pub const DEVIN_HOSTS: [&str; 2] = ["api.devin.ai", "app.devin.ai"];

/// The setting (as the environment variable `settings::apply` sets) naming the sandbox runtime
/// document.
const RUNTIME_SETTING: &str = "SMOLMACHINES_RUNTIME";
/// Devin's executable, which the runtime image must provide.
const DEVIN: &str = "devin";
/// Devin's stored login, under the host's home and the guest's.
pub(crate) const DEVIN_LOGIN: &str = ".local/share/devin/credentials.toml";
/// The guest variable carrying Devin's login, given only to the command that writes it.
const LOGIN_ENV: &str = "DEVIN_CREDS";
const LOGIN_SCRIPT: &str = "set -e; umask 077; mkdir -p \"$HOME/.local/share/devin\" /workspace; \
printf %s \"$DEVIN_CREDS\" > \"$HOME/.local/share/devin/credentials.toml\"";
/// LOGIN_SCRIPT for a provider's environment, whose `DEVIN_CREDS` is the environment's secret,
/// never the command's environment, and whose workdir the provider makes.
const SECRET_LOGIN_SCRIPT: &str = "set -e; umask 077; mkdir -p \"$HOME/.local/share/devin\"; \
printf %s \"$DEVIN_CREDS\" > \"$HOME/.local/share/devin/credentials.toml\"";
/// Makes /out, and /tmp for the agent's output, in a provider's environment, from `/`: relative
/// paths, so a provider that runs commands outside the environment's own `/` (the fake) makes
/// them in the environment too.
const OUT_SCRIPT: &str = "mkdir -p out tmp";
/// Where the agent's output goes in a provider's environment, so it reaches Golem only by `get`,
/// after the environment's login is redacted from it, rather than streaming as it is printed.
const AGENT_STDOUT: &str = "/tmp/golem-agent.stdout";
const AGENT_STDERR: &str = "/tmp/golem-agent.stderr";
/// Runs the agent (`$3` on) with its output in the files `$1` and `$2`.
const AGENT_SCRIPT: &str = "out=\"$1\"; err=\"$2\"; shift 2; exec \"$@\" >\"$out\" 2>\"$err\"";
/// A tool-using call's timeout on a provider.
const DEFAULT_PROVIDER_TIMEOUT_SECONDS: u64 = 1800;
/// A tool-using call's memory on a provider.
const DEFAULT_PROVIDER_MEMORY_MIB: u64 = 4096;
/// The guest's PATH when the runtime sets none; Devin's installer puts it in `~/.local/bin`.
const GUEST_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const SKILL: &str = "/skill";
/// Where the call's files arrive as one archive, unpacked into /in.
const INPUT_ARCHIVE: &str = "/tmp/golem-in.tar";
const UNPACK_SCRIPT: &str = "set -e; mkdir -p /in /out; tar -xf \"$1\" -C /in; rm -f \"$1\"";
/// Where the agent starts; the runtime document's `PWD`.
const WORKDIR: &str = "/workspace";
const ANSWER: &str = "/out/answer.json";
/// Where Devin writes the call's ATIF transcript (`--export`), outside the folders the call
/// shares.
const TRANSCRIPT: &str = "/tmp/golem-transcript.json";
/// Prints `link`, `missing`, `special`, or the file's size in bytes.
const FILE_CHECK: &str = "if [ -L \"$1\" ]; then echo link; elif [ ! -e \"$1\" ]; then echo missing; \
elif [ ! -f \"$1\" ]; then echo special; else wc -c < \"$1\"; fi";
const MAX_ANSWER_BYTES: u64 = 1024 * 1024;
/// A transcript is read whole into memory; a tool-using session's ATIF has been 80 to 140 KB.
const MAX_TRANSCRIPT_BYTES: u64 = 64 * 1024 * 1024;
/// Timeout of each setup command in the machine.
const SETUP_TIMEOUT_SECONDS: u64 = 60;

/// The hosts `provider`'s machine may reach, or none when tool-using steps can't run it yet.
/// Only Devin so far: Claude Code's login inside a machine is untested (the outline's Open
/// Question 5).
fn hosts(provider: Provider) -> Option<&'static [&'static str]> {
    match provider {
        Provider::Devin => Some(DEVIN_HOSTS.as_slice()),
        Provider::Claude | Provider::Codex | Provider::Cursor => None,
    }
}

/// Whether tool-using steps can run `provider`.
pub fn supports(provider: Provider) -> bool {
    hosts(provider).is_some()
}

/// The sandbox runtime document the settings name, loaded and checked; none when unset.
pub fn configured_runtime() -> Option<Result<SandboxRuntime, String>> {
    let path = std::env::var(RUNTIME_SETTING)
        .ok()
        .filter(|path| !path.trim().is_empty())?;
    Some(runtime::load(&path))
}

/// The problems a plan's tool-using steps have with the configured sandbox runtime: there must
/// be one, it must load, and its image's `executables` must list each step's agent. Tool-using
/// steps the execution-providers config places on a provider don't use the runtime; callers
/// don't check it for them.
pub fn check_runtime(
    plan: &Plan,
    configured: Option<&Result<SandboxRuntime, String>>,
) -> Vec<Problem> {
    let steps: Vec<_> = plan.steps.iter().filter(|step| step.tools).collect();
    if steps.is_empty() {
        return Vec::new();
    }
    let names: Vec<&str> = steps.iter().map(|step| step.name.as_str()).collect();
    match configured {
        None => vec![problem(
            "missing_sandbox_runtime",
            format!(
                "step {} uses tools, which run in a Smol VM; set the sandbox runtime in \
                 Golem's settings in Prompting Time, or set \"tools\": false",
                names.join(", ")
            ),
        )],
        Some(Err(error)) => vec![problem(
            "invalid_sandbox_runtime",
            format!("the sandbox runtime tool-using steps run in is unusable: {error}"),
        )],
        Some(Ok(runtime)) => steps
            .iter()
            .filter(|step| !runtime.executables.contains(&step.provider))
            .map(|step| {
                problem(
                    "provider_not_in_runtime",
                    format!(
                        "step {} runs {} in a Smol VM, but the sandbox runtime's executables \
                         don't list {}; build its image with {} installed and list it there",
                        step.name, step.provider, step.provider, step.provider
                    ),
                )
            })
            .collect(),
    }
}

/// A running machine calls branch from.
pub trait Source: Send + Sync {
    /// A running copy named `name`.
    fn branch(&self, name: &str) -> Result<Box<dyn Machine>, String>;
    fn delete(&self) -> Result<(), String>;
}

impl Source for CliMachine {
    fn branch(&self, name: &str) -> Result<Box<dyn Machine>, String> {
        Ok(Box::new(CliMachine::branch(self, name)?))
    }

    fn delete(&self) -> Result<(), String> {
        Machine::delete(self)
    }
}

/// Creates and starts a warm machine: its name, image, and what it gets.
pub type Factory =
    Box<dyn Fn(&str, &str, &MachineSpec) -> Result<Box<dyn Source>, String> + Send + Sync>;
/// A provider's stored login, as the text of its file.
pub type Login = Box<dyn Fn(Provider) -> Result<String, String> + Send + Sync>;

/// A warm machine and its name.
struct Warm {
    name: String,
    machine: Box<dyn Source>,
}

/// One warm machine's slot: empty until a call creates it, then the machine or why it didn't
/// start, which every later call with the same provider and skill folder reuses.
type Slot = Arc<OnceLock<Result<Arc<Warm>, String>>>;

/// Where tool-using calls run: the runtime's image, memory, and timeout, the guest environment,
/// how warm machines start and logins are read (tests replace both), and the warm machines,
/// by provider and skill folder, which are deleted when the Sandbox is dropped.
pub struct Sandbox {
    pub image: String,
    pub memory_mib: u64,
    pub timeout_seconds: u64,
    /// Every guest command's environment: the runtime's guest overrides and a PATH, never host
    /// variables, so no other host secret reaches a machine where an agent runs with tools.
    pub env: BTreeMap<String, String>,
    pub factory: Factory,
    /// The Mac's stored login, read for the hosts a machine may reach and to redact transcripts;
    /// it reaches the machine only when `login_by_secret` is false.
    pub login: Login,
    /// The machines are a provider's environments holding Devin's login as the secret
    /// `DEVIN_CREDS`, so the command writing it gets no login in its environment. The call's files
    /// go in by `write_file`, and what the agent leaves (transcript, answer, output) comes back
    /// only through a command there that prints it without that login (`redact_in_machine`).
    pub login_by_secret: bool,
    warm: Mutex<BTreeMap<(&'static str, Option<PathBuf>), Slot>>,
}

impl Drop for Sandbox {
    /// Deletes the warm machines; every call has deleted its branch by now, and Smol refuses to
    /// delete a machine that still has branches. A daemon killed first leaves them to the next
    /// daemon's start (`smol::leftover_machines`).
    fn drop(&mut self) {
        let warm = std::mem::take(self.warm.get_mut().unwrap_or_else(|e| e.into_inner()));
        for slot in warm.into_values() {
            if let Some(Ok(warm)) = slot.get()
                && let Err(error) = warm.machine.delete()
            {
                eprintln!(
                    "Smol machine cleanup failed for {}: {}",
                    warm.name,
                    safe_error(&error)
                );
            }
        }
    }
}

impl Sandbox {
    /// Machines from the local Smol CLI with the runtime's image, and the user's stored logins.
    pub fn from_runtime(runtime: &SandboxRuntime) -> Sandbox {
        let mut env = runtime.environment_overrides.clone();
        let home = runtime.guest_home().to_string();
        env.entry("PATH".into())
            .or_insert_with(|| format!("{home}/.local/bin:{GUEST_PATH}"));
        Sandbox {
            image: runtime.image.clone(),
            memory_mib: runtime.memory_mib,
            timeout_seconds: runtime.timeout_seconds.max(1) as u64,
            env,
            // Network on, so the agent reaches its model; the spec's allowed hosts limit it.
            factory: Box::new(|name, image, spec| {
                Ok(Box::new(CliMachine::create(
                    &smol_executable_at_least(MIN_TOOLS_SMOL_VERSION)?,
                    name,
                    image,
                    true,
                    spec,
                )?) as Box<dyn Source>)
            }),
            login: Box::new(stored_login),
            login_by_secret: false,
            warm: Mutex::default(),
        }
    }

    /// Environments on `placement`'s provider from its `tools_image`, labelled `labels`. The Smol
    /// runtime plays no part: the timeout is 30 minutes, the memory 4 GiB, and the guest
    /// environment the image's own. The Mac's stored login still gives the hosts and part of what
    /// transcripts redact, but the login itself is the provider's secret.
    pub fn from_placement(placement: &Placement, labels: BTreeMap<String, String>) -> Sandbox {
        Sandbox {
            image: placement.image.clone(),
            memory_mib: DEFAULT_PROVIDER_MEMORY_MIB,
            timeout_seconds: DEFAULT_PROVIDER_TIMEOUT_SECONDS,
            env: BTreeMap::new(),
            factory: remote_machine::factory(placement, labels, DEFAULT_PROVIDER_TIMEOUT_SECONDS),
            login: Box::new(stored_login),
            login_by_secret: true,
            warm: Mutex::default(),
        }
    }

    /// The warm machine for `provider`'s calls sharing `skill` (canonical) at /skill, created
    /// and started by the first such call, which logs it; calls arriving meanwhile wait for it.
    fn warm(
        &self,
        provider: Provider,
        hosts: &[String],
        skill: Option<PathBuf>,
        log: Log,
    ) -> Result<Arc<Warm>, VmError> {
        let slot = self
            .warm
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry((provider.name(), skill.clone()))
            .or_default()
            .clone();
        let mut created = false;
        let warm = slot.get_or_init(|| {
            created = true;
            let spec = MachineSpec {
                memory_mib: Some(self.memory_mib),
                volumes: skill
                    .into_iter()
                    .map(|dir| (dir, SKILL.to_string()))
                    .collect(),
                allow_hosts: hosts.to_vec(),
                branchable: true,
            };
            let name = machine_name("warm");
            (self.factory)(&name, &self.image, &spec)
                .map(|machine| Arc::new(Warm { name, machine }))
                .map_err(|error| safe_error(&error))
        });
        let warm = warm.clone().map_err(|error| {
            VmError::Failed(format!("the warm Smol machine didn't start: {error}"))
        })?;
        // A provider's source creates nothing: each call's environment comes from the image.
        if created && !self.login_by_secret {
            log(
                "vm_warm_created",
                format!("Warm machine {} created", warm.name),
                json!({"machine": warm.name, "image": self.image}),
            );
        }
        Ok(warm)
    }
}

/// The keys of Devin's stored login that name the servers an enterprise account's Devin talks to
/// (its model list included), which fails without them. Only these: the allowed hosts are where a
/// draft can send what it read, so a login key added later stays out until it is named here.
const LOGIN_SERVER_KEYS: [&str; 3] = ["api_server_url", "devin_webapp_host", "devin_api_url"];

/// The hosts a machine may reach: the provider's own, then each server the stored login names
/// in a LOGIN_SERVER_KEYS value.
pub(crate) fn allowed_hosts(own: &[&str], login: &str) -> Vec<String> {
    let mut hosts: Vec<String> = own.iter().map(|host| host.to_string()).collect();
    for line in login.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !LOGIN_SERVER_KEYS.contains(&key) {
            continue;
        }
        let value = value.trim().trim_matches(['"', '\'']);
        let address = value.split_once("://").map_or(value, |(_, rest)| rest);
        let host = address
            .split(['/', ':', '?', '#'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let plain = host.contains('.')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
        if plain && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

fn stored_login(provider: Provider) -> Result<String, String> {
    if provider != Provider::Devin {
        return Err(format!(
            "tool-using steps can't sign {} in yet",
            provider.name()
        ));
    }
    let path = crate::state::home().join(DEVIN_LOGIN);
    std::fs::read_to_string(&path).map_err(|error| {
        format!(
            "Devin's login could not be read from {}: {error}; sign in to Devin first",
            path.display()
        )
    })
}

/// Where a call reports its machine's life: an event phase, a short message, and details.
pub type Log<'a> = &'a dyn Fn(&str, String, Value);

/// One tool-using call.
pub struct Call<'a> {
    pub provider: Provider,
    pub model: &'a str,
    pub item: &'a Item,
    /// The arm's skill folder, shared at /skill; draft steps only.
    pub skill_dir: Option<&'a Path>,
    pub prompt: &'a str,
    pub cancelled: Cancelled<'a>,
    /// Told when the warm machine is created, when the call's branch is, when the agent exits,
    /// and when the branch is deleted.
    pub log: Log<'a>,
}

/// How a tool-using call ended other than with an answer.
#[derive(Debug, Clone, PartialEq)]
pub enum VmError {
    Cancelled,
    /// The machine, the agent, or the provider failed; asking again won't help.
    Failed(String),
    /// The agent finished without a usable /out/answer.json; asking again may help.
    Unusable(String),
}

/// The item's JSON and its context files, as one archive the machine unpacks into /in.
fn inputs(item: &Item) -> Result<Vec<u8>, String> {
    let files = input_files(item)?;
    let entries: Vec<tar::Entry> = files
        .iter()
        .map(|(path, text)| tar::Entry {
            path,
            content: text.as_bytes(),
            mode: 0o644,
        })
        .collect();
    Ok(tar::write(&entries))
}

/// The item's JSON and its context files, each with its path under /in.
fn input_files(item: &Item) -> Result<Vec<(String, String)>, String> {
    let fields = serde_json::to_string_pretty(&item.fields).map_err(|error| error.to_string())?;
    let mut files = vec![(format!("items/{}.json", item.id), fields)];
    for (relative, text) in &item.context {
        let plain = Path::new(relative)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if relative.is_empty() || !plain {
            return Err(format!(
                "context file {relative} must be a plain relative path, without . or .., to be \
                 copied into the machine"
            ));
        }
        files.push((relative.clone(), text.clone()));
    }
    Ok(files)
}

/// One try's answer, with the agent's ATIF transcript whenever the agent ran and wrote one,
/// whether or not the try succeeded.
pub type Tried = (Result<Map<String, Value>, VmError>, Option<Value>);

/// Runs one call in a fresh branch of its warm machine and returns the JSON object it wrote to
/// /out/answer.json, with its transcript.
pub fn run(sandbox: &Sandbox, call: &Call) -> Tried {
    match branch_and_work(sandbox, call) {
        Ok(found) => found,
        Err(error) => (Err(error), None),
    }
}

/// `run` up to the branch: an error here means no machine ran the agent.
fn branch_and_work(sandbox: &Sandbox, call: &Call) -> Result<Tried, VmError> {
    let Some(hosts) = hosts(call.provider) else {
        return Err(VmError::Failed(format!(
            "tool-using steps can't run {} yet; use devin",
            call.provider.name()
        )));
    };
    if (call.cancelled)() {
        return Err(VmError::Cancelled);
    }
    let inputs = inputs(call.item).map_err(VmError::Failed)?;
    let login = (sandbox.login)(call.provider).map_err(VmError::Failed)?;
    let hosts = allowed_hosts(hosts, &login);
    let skill = call
        .skill_dir
        .map(|dir| {
            dir.canonicalize().map_err(|error| {
                VmError::Failed(format!(
                    "the skill folder {} can't be shared: {error}",
                    dir.display()
                ))
            })
        })
        .transpose()?;
    let warm = sandbox.warm(call.provider, &hosts, skill, call.log)?;
    if (call.cancelled)() {
        return Err(VmError::Cancelled);
    }
    let name = machine_name("hillclimb");
    let machine = warm.machine.branch(&name).map_err(|error| {
        VmError::Failed(format!(
            "the Smol machine didn't start: {}",
            safe_error(&error)
        ))
    })?;
    (call.log)(
        "vm_created",
        format!("Machine {name} created from {}", warm.name),
        json!({"machine": name, "image": sandbox.image, "warm_machine": warm.name}),
    );
    let worked = match prepare(sandbox, call, &*machine, &inputs, &login) {
        Ok(()) => agent(sandbox, call, &*machine, &name, &login),
        Err(error) => (Err(error), None),
    };
    // The branch goes whatever happened, so a failure, timeout, or cancel leaves none behind.
    match machine.delete() {
        Ok(()) => (call.log)(
            "vm_deleted",
            format!("Machine {name} deleted"),
            json!({"machine": name}),
        ),
        Err(error) => {
            let error = safe_error(&error);
            eprintln!("Smol machine cleanup failed for {name}: {error}");
            (call.log)(
                "vm_delete_failed",
                format!("Machine {name} could not be deleted"),
                json!({"machine": name, "error": error}),
            );
        }
    }
    Ok(worked)
}

fn options<'a>(
    env: BTreeMap<String, String>,
    workdir: &'a str,
    timeout: u64,
    cancelled: Cancelled<'a>,
) -> ExecOptions<'a> {
    ExecOptions {
        env,
        workdir,
        timeout,
        cancelled,
    }
}

/// The last 500 characters of a command's error output (else its output), on one line.
fn tail(done: &ExecResult) -> String {
    let text = if done.stderr.trim().is_empty() {
        &done.stdout
    } else {
        &done.stderr
    };
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = line.chars().count();
    line.chars().skip(count.saturating_sub(500)).collect()
}

fn exec_failure(error: ExecError, what: &str, timeout: u64) -> VmError {
    match error {
        ExecError::Cancelled => VmError::Cancelled,
        ExecError::Timeout(_) => {
            VmError::Failed(format!("{what} reached the {timeout}-second timeout"))
        }
        ExecError::Other(text) => VmError::Failed(format!("{what}: {}", safe_error(&text))),
    }
}

fn shell(script: &str, args: &[&str]) -> Vec<String> {
    let mut command = vec![
        "/bin/sh".to_string(),
        "-c".into(),
        script.into(),
        "sh".into(),
    ];
    command.extend(args.iter().map(|arg| arg.to_string()));
    command
}

fn transfer_failure(failure: Failure, what: &str) -> VmError {
    match failure {
        Failure::Cancelled => VmError::Cancelled,
        other => VmError::Failed(format!("{what}: {}", safe_error(&other.to_string()))),
    }
}

/// Runs a short setup command in the machine.
fn setup(
    machine: &dyn Machine,
    call: &Call,
    command: Vec<String>,
    env: BTreeMap<String, String>,
    what: &str,
) -> Result<ExecResult, VmError> {
    machine
        .exec(
            &command,
            Some(&options(env, "/", SETUP_TIMEOUT_SECONDS, call.cancelled)),
        )
        .map_err(|error| exec_failure(error, what, SETUP_TIMEOUT_SECONDS))
}

/// In the machine: unpacks the call's files, checks the image has Devin, and writes Devin's
/// login.
fn prepare(
    sandbox: &Sandbox,
    call: &Call,
    machine: &dyn Machine,
    inputs: &[u8],
    login: &str,
) -> Result<(), VmError> {
    let setup = |command: Vec<String>, env: BTreeMap<String, String>, what: &str| {
        setup(machine, call, command, env, what)
    };
    if sandbox.login_by_secret {
        // Each file goes to its place in /in, whose folders the provider makes.
        for (path, content) in input_files(call.item).map_err(VmError::Failed)? {
            machine
                .write_file(
                    &format!("/in/{path}"),
                    content.as_bytes(),
                    Some(0o644),
                    call.cancelled,
                )
                .map_err(|failure| transfer_failure(failure, "copying the call's files in"))?;
        }
        let made = setup(shell(OUT_SCRIPT, &[]), sandbox.env.clone(), "making /out")?;
        if made.exit_code != 0 {
            return Err(VmError::Failed(format!(
                "/out could not be made in the machine (exit {}): {}",
                made.exit_code,
                tail(&made)
            )));
        }
    } else {
        machine
            .write_file(INPUT_ARCHIVE, inputs, Some(0o600), call.cancelled)
            .map_err(|failure| transfer_failure(failure, "copying the call's files in"))?;
        let unpacked = setup(
            shell(UNPACK_SCRIPT, &[INPUT_ARCHIVE]),
            sandbox.env.clone(),
            "unpacking the call's files",
        )?;
        if unpacked.exit_code != 0 {
            return Err(VmError::Failed(format!(
                "the call's files could not be unpacked in the machine (exit {}): {}",
                unpacked.exit_code,
                tail(&unpacked)
            )));
        }
    }
    let found = setup(
        shell("command -v \"$1\" >/dev/null", &[DEVIN]),
        sandbox.env.clone(),
        "checking the sandbox image",
    )?;
    if found.exit_code != 0 {
        return Err(VmError::Failed(format!(
            "the sandbox image has no {DEVIN}; build the runtime image with it installed and \
             list it in the runtime's executables"
        )));
    }
    let signed_in = if sandbox.login_by_secret {
        // The environment holds the login as its secret; no command's environment carries it.
        setup(
            shell(SECRET_LOGIN_SCRIPT, &[]),
            sandbox.env.clone(),
            "writing Devin's login",
        )?
    } else {
        let mut env = sandbox.env.clone();
        env.insert(LOGIN_ENV.into(), login.into());
        setup(shell(LOGIN_SCRIPT, &[]), env, "writing Devin's login")?
    };
    if signed_in.exit_code != 0 {
        return Err(VmError::Failed(format!(
            "Devin's login could not be written in the machine (exit {}): {}",
            signed_in.exit_code,
            tail(&signed_in)
        )));
    }
    Ok(())
}

/// Logs the agent's exit in machine `name` and, when it failed, gives the try's error: the tail
/// of its output, or why its output is unknown (`unknown`).
fn exited(
    call: &Call,
    name: &str,
    done: &ExecResult,
    unknown: Option<&VmError>,
) -> Option<VmError> {
    (call.log)(
        "vm_agent_exited",
        format!("{DEVIN} exited {} in machine {name}", done.exit_code),
        json!({"machine": name, "exit_code": done.exit_code}),
    );
    if done.exit_code == 0 {
        return None;
    }
    let detail = match unknown {
        Some(VmError::Failed(why) | VmError::Unusable(why)) => {
            format!("its output is unknown: {why}")
        }
        Some(VmError::Cancelled) => "its output is unknown: cancelled".to_string(),
        None => tail(done),
    };
    Some(VmError::Failed(format!(
        "{DEVIN} exited {}: {detail}",
        done.exit_code
    )))
}

/// What a provider's environment gave back after the agent ran, each without the environment's
/// login: the transcript, the answer, and the agent's stdout and stderr, each `None` when missing.
struct Redacted {
    transcript: Option<Vec<u8>>,
    answer: Option<Vec<u8>>,
    stdout: Option<Vec<u8>>,
    stderr: Option<Vec<u8>>,
}

/// In a provider's environment, after the agent ran: reads the transcript, the answer, and the
/// agent's output there, each once and without the environment's login
/// (`remote_calls::REDACT_SCRIPT`), and returns them from the command's output. Golem never
/// `get`s them, so nothing the agent or a child it left running writes afterwards reaches Golem,
/// and never sees the login: the command reads it from the secret and the login file.
fn redact_in_machine(
    sandbox: &Sandbox,
    call: &Call,
    machine: &dyn Machine,
) -> Result<Redacted, VmError> {
    let files = [TRANSCRIPT, ANSWER, AGENT_STDOUT, AGENT_STDERR];
    let command = remote_calls::redact_command(LOGIN_ENV, DEVIN_LOGIN, &files);
    let what = "reading the call's files without Devin's login";
    let redacted = machine
        .exec(
            &command,
            Some(&options(
                sandbox.env.clone(),
                "/",
                SETUP_TIMEOUT_SECONDS,
                call.cancelled,
            )),
        )
        .map_err(|error| exec_failure(error, what, SETUP_TIMEOUT_SECONDS))?;
    let failed = |why: String| {
        VmError::Failed(format!(
            "the call's files could not be read without Devin's login: {why}"
        ))
    };
    if redacted.exit_code != 0 {
        return Err(failed(format!(
            "the redaction exited {}; each of {} must be a plain file or missing",
            redacted.exit_code,
            files.join(", ")
        )));
    }
    let mut found = remote_calls::redacted_files(&redacted.stdout, files.len())
        .map_err(failed)?
        .into_iter();
    let mut next = || found.next().flatten();
    Ok(Redacted {
        transcript: next(),
        answer: next(),
        stdout: next(),
        stderr: next(),
    })
}

/// In the machine `name`: runs the agent, reads its transcript after any exit but a cancel,
/// then reads its answer. In a provider's environment both are first redacted there of the
/// environment's login; on the Mac the transcript is redacted of the Mac's `login`.
fn agent(sandbox: &Sandbox, call: &Call, machine: &dyn Machine, name: &str, login: &str) -> Tried {
    let command: Vec<String> = [
        DEVIN,
        "-p",
        "--model",
        call.model,
        "--permission-mode",
        "dangerous",
        "--respect-workspace-trust",
        "false",
        "--export",
        TRANSCRIPT,
        "--",
        call.prompt,
    ]
    .into_iter()
    .map(String::from)
    .collect();
    // In a provider's environment the agent's output goes to files, relative to WORKDIR, a
    // folder below `/`, which are redacted before Golem reads them.
    let command = match sandbox.login_by_secret {
        true => {
            let (out, err) = (format!("..{AGENT_STDOUT}"), format!("..{AGENT_STDERR}"));
            let mut args = vec![out.as_str(), err.as_str()];
            args.extend(command.iter().map(String::as_str));
            shell(AGENT_SCRIPT, &args)
        }
        false => command,
    };
    let timeout = sandbox.timeout_seconds;
    let ran = machine.exec(
        &command,
        Some(&options(
            sandbox.env.clone(),
            WORKDIR,
            timeout,
            call.cancelled,
        )),
    );
    if !sandbox.login_by_secret {
        let transcript = match ran {
            Err(ExecError::Cancelled) => None,
            _ => read_transcript(sandbox, call, machine, login),
        };
        let done = match ran {
            Ok(done) => done,
            Err(error) => return (Err(exec_failure(error, DEVIN, timeout)), transcript),
        };
        if let Some(failed) = exited(call, name, &done, None) {
            return (Err(failed), transcript);
        }
        let answer = setup(
            machine,
            call,
            shell(FILE_CHECK, &[ANSWER]),
            sandbox.env.clone(),
            "checking /out/answer.json",
        )
        .and_then(|checked| read_answer(machine, checked.stdout.trim(), call.cancelled));
        return (answer, transcript);
    }
    // In a provider's environment everything the agent left comes back through the redaction;
    // when it fails, nothing does.
    let redacted = match ran {
        Err(ExecError::Cancelled) => return (Err(VmError::Cancelled), None),
        _ => redact_in_machine(sandbox, call, machine),
    };
    let transcript = redacted
        .as_ref()
        .ok()
        .and_then(|found| found.transcript.as_deref())
        .and_then(|bytes| parse_transcript(bytes, login));
    let done = match ran {
        Ok(done) => done,
        Err(error) => return (Err(exec_failure(error, DEVIN, timeout)), transcript),
    };
    let found = match redacted {
        Ok(found) => found,
        Err(VmError::Cancelled) => return (Err(VmError::Cancelled), None),
        Err(error) => {
            // The agent's own failure comes first, with why its output is missing.
            let failed = exited(call, name, &done, Some(&error)).unwrap_or(error);
            return (Err(failed), None);
        }
    };
    let text =
        |bytes: Option<Vec<u8>>| String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned();
    let done = ExecResult {
        stdout: text(found.stdout),
        stderr: text(found.stderr),
        ..done
    };
    if let Some(failed) = exited(call, name, &done, None) {
        return (Err(failed), transcript);
    }
    let unusable = |why: &str| VmError::Unusable(why.to_string());
    let answer = match found.answer {
        None => Err(unusable("the agent wrote no /out/answer.json")),
        Some(bytes) if bytes.len() as u64 > MAX_ANSWER_BYTES => {
            Err(unusable("/out/answer.json is over 1 MiB"))
        }
        Some(bytes) => parse_answer(&bytes),
    };
    (answer, transcript)
}

/// The agent's ATIF transcript, when it wrote one: a plain file (a symlink is never followed)
/// of at most MAX_TRANSCRIPT_BYTES holding JSON, with Devin's login redacted, since the agent
/// runs with every tool in a machine holding it and the transcript outlives the machine.
/// Anything else means no transcript, never a failed try.
fn read_transcript(
    sandbox: &Sandbox,
    call: &Call,
    machine: &dyn Machine,
    login: &str,
) -> Option<Value> {
    let what = "checking the transcript";
    let checked = setup(
        machine,
        call,
        shell(FILE_CHECK, &[TRANSCRIPT]),
        sandbox.env.clone(),
        what,
    );
    let size: u64 = checked.ok()?.stdout.trim().parse().ok()?;
    if size > MAX_TRANSCRIPT_BYTES {
        return None;
    }
    let bytes = machine.read_file(TRANSCRIPT, call.cancelled).ok()?;
    parse_transcript(&bytes, login)
}

/// A transcript's bytes as JSON of at most MAX_TRANSCRIPT_BYTES, with the Mac's Devin `login`
/// redacted; anything else is no transcript.
fn parse_transcript(bytes: &[u8], login: &str) -> Option<Value> {
    if bytes.len() as u64 > MAX_TRANSCRIPT_BYTES {
        return None;
    }
    let mut transcript = serde_json::from_slice(bytes).ok()?;
    redact(&mut transcript, &login_secrets(login));
    Some(transcript)
}

/// What of Devin's stored login a transcript must not hold: the file's text, and the value of
/// each key naming a secret (`windsurf_api_key`), which an agent could print alone; the file's
/// other values are public URLs. Longest first, so the whole file goes before a value in it.
fn login_secrets(login: &str) -> Vec<&str> {
    const SECRET_KEYS: [&str; 4] = ["key", "token", "secret", "password"];
    let values = login.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        let key = key.trim().to_ascii_lowercase();
        SECRET_KEYS
            .iter()
            .any(|word| key.contains(word))
            .then(|| value.trim().trim_matches(['"', '\'']))
    });
    let mut secrets: Vec<&str> = std::iter::once(login.trim())
        .chain(values)
        .filter(|secret| secret.len() >= 8)
        .collect();
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    secrets
}

fn redact(value: &mut Value, secrets: &[&str]) {
    match value {
        Value::String(text) => {
            for secret in secrets {
                if text.contains(secret) {
                    *text = text.replace(secret, "[redacted]");
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| redact(item, secrets)),
        Value::Object(fields) => fields.values_mut().for_each(|item| redact(item, secrets)),
        _ => {}
    }
}

/// The text inside a reply fenced whole as ```json ... ```, else the reply.
fn unfenced(text: &str) -> &str {
    let text = text.trim();
    if let Some(body) = text
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
    {
        return body.strip_prefix("json").unwrap_or(body).trim();
    }
    text
}

/// The answer the agent wrote, given what `FILE_CHECK` printed: a plain file (a symlink is
/// never followed), at most 1 MiB, holding one JSON object.
fn read_answer(
    machine: &dyn Machine,
    checked: &str,
    cancelled: Cancelled,
) -> Result<Map<String, Value>, VmError> {
    let unusable = |why: &str| VmError::Unusable(why.to_string());
    let size: u64 = match checked {
        "missing" => return Err(unusable("the agent wrote no /out/answer.json")),
        "link" | "special" => return Err(unusable("/out/answer.json is not a plain file")),
        size => size
            .parse()
            .map_err(|_| unusable("/out/answer.json's size could not be read"))?,
    };
    if size > MAX_ANSWER_BYTES {
        return Err(unusable("/out/answer.json is over 1 MiB"));
    }
    let bytes = machine
        .read_file(ANSWER, cancelled)
        .map_err(|failure| match failure {
            Failure::Cancelled => VmError::Cancelled,
            other => unusable(&format!("/out/answer.json could not be read: {other}")),
        })?;
    parse_answer(&bytes)
}

/// The one JSON object /out/answer.json holds, fenced or not.
fn parse_answer(bytes: &[u8]) -> Result<Map<String, Value>, VmError> {
    let text = String::from_utf8_lossy(bytes);
    match serde_json::from_str(unfenced(&text)) {
        Ok(Value::Object(answer)) => Ok(answer),
        _ => Err(VmError::Unusable(
            "/out/answer.json is not one JSON object".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    type Behavior = Arc<dyn Fn(&mut Guest, &str) -> Result<ExecResult, ExecError> + Send + Sync>;
    type Execs = Arc<Mutex<Vec<(Vec<String>, BTreeMap<String, String>)>>>;
    type Log = Arc<Mutex<Vec<String>>>;

    /// A stored login naming its own servers, as an enterprise account's does.
    const LOGIN: &str = "windsurf_api_key = \"s3cret-login\"\n\
                         api_server_url = \"https://server.example.com\"\n\
                         devin_webapp_host = \"app.example.com\"\n\
                         devin_api_url = \"https://api.example.com/v1\"\n";
    const GUEST_LOGIN: &str = "/root/.local/share/devin/credentials.toml";
    /// The login a provider's environment holds as its secret, which differs from the Mac's.
    const ENV_LOGIN: &str = "windsurf_api_key = \"env-only-token\"\n";

    #[test]
    fn only_the_logins_known_server_keys_add_hosts() {
        let login = format!(
            "{LOGIN}telemetry_url = \"https://collector.example.net\"\nproxy_host = \"proxy.example.org\"\n"
        );
        assert_eq!(
            allowed_hosts(&["api.devin.ai"], &login),
            [
                "api.devin.ai",
                "server.example.com",
                "app.example.com",
                "api.example.com"
            ]
        );
    }

    /// A fake guest's files by path, and which of those paths are symlinks.
    #[derive(Default)]
    struct Guest {
        files: BTreeMap<String, Vec<u8>>,
        links: BTreeSet<String>,
    }

    impl Guest {
        fn text(&self, path: &str) -> Option<String> {
            Some(String::from_utf8(self.files.get(path)?.clone()).unwrap())
        }

        fn write(&mut self, path: &str, text: &str) {
            self.files.insert(path.into(), text.as_bytes().to_vec());
        }
    }

    /// What every fake machine of one World shares: the event log, the recorded guest commands,
    /// the agent's behavior, and the executables the image lacks.
    #[derive(Clone)]
    struct Shared {
        log: Log,
        execs: Execs,
        behavior: Behavior,
        missing: Vec<String>,
    }

    /// A branch with an in-memory guest that runs this module's guest scripts.
    struct FakeBranch {
        name: String,
        shared: Shared,
        guest: Mutex<Guest>,
    }

    fn exited(code: i32, stdout: &str) -> ExecResult {
        ExecResult {
            exit_code: code,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    impl Machine for FakeBranch {
        fn write_file(
            &self,
            path: &str,
            data: &[u8],
            _mode: Option<u32>,
            cancelled: Cancelled,
        ) -> Result<(), Failure> {
            if cancelled() {
                return Err(Failure::Cancelled);
            }
            self.guest
                .lock()
                .unwrap()
                .files
                .insert(path.into(), data.to_vec());
            Ok(())
        }

        fn exec(
            &self,
            command: &[String],
            options: Option<&ExecOptions>,
        ) -> Result<ExecResult, ExecError> {
            let env = options.map(|o| o.env.clone()).unwrap_or_default();
            self.shared
                .execs
                .lock()
                .unwrap()
                .push((command.to_vec(), env.clone()));
            let mut guest = self.guest.lock().unwrap();
            if command[0] == DEVIN {
                return (self.shared.behavior)(&mut guest, command.last().unwrap());
            }
            let script = command[2].as_str();
            if script == AGENT_SCRIPT {
                // The agent, with its output in files; `..` is from WORKDIR, a folder below `/`.
                let done = (self.shared.behavior)(&mut guest, command.last().unwrap())?;
                guest.write(&command[4][2..], &done.stdout);
                guest.write(&command[5][2..], &done.stderr);
                return Ok(exited(done.exit_code, ""));
            }
            if script == UNPACK_SCRIPT {
                let archive = guest.files.remove(INPUT_ARCHIVE).unwrap();
                let limits = tar::Limits {
                    files: 100,
                    file_bytes: 1 << 20,
                    total_bytes: 1 << 20,
                };
                for file in tar::read(&archive, &limits).unwrap() {
                    guest
                        .files
                        .insert(format!("/in/{}", file.path), file.content);
                }
                Ok(exited(0, ""))
            } else if script.starts_with("command -v") {
                let found = !self.shared.missing.contains(&command[4]);
                Ok(exited(if found { 0 } else { 1 }, ""))
            } else if script == LOGIN_SCRIPT {
                guest.write(GUEST_LOGIN, &env[LOGIN_ENV]);
                Ok(exited(0, ""))
            } else if script == SECRET_LOGIN_SCRIPT {
                // A provider's environment holds the login as its own secret.
                guest.write(GUEST_LOGIN, ENV_LOGIN);
                Ok(exited(0, ""))
            } else if script == remote_calls::REDACT_SCRIPT {
                // Stands in for the redaction in a provider's environment: the login it was given
                // reaches the command only through its environment, never its argv.
                // It prints each file redacted, or `missing`, and changes none.
                use base64::Engine;
                if guest.files.contains_key("/fail-redaction") {
                    return Ok(exited(1, ""));
                }
                let mut printed = String::new();
                for path in &command[6..] {
                    match guest.text(&format!("/{path}")) {
                        Some(text) => {
                            let text = text.replace("env-only-token", "[redacted]");
                            let encoded = base64::engine::general_purpose::STANDARD.encode(text);
                            printed.push_str(&format!("file {encoded}\n"));
                        }
                        None => printed.push_str("missing\n"),
                    }
                }
                Ok(exited(0, &printed))
            } else if script == OUT_SCRIPT {
                Ok(exited(0, ""))
            } else if script == FILE_CHECK {
                let path = &command[4];
                let found = if guest.links.contains(path) {
                    "link".to_string()
                } else if let Some(bytes) = guest.files.get(path) {
                    bytes.len().to_string()
                } else {
                    "missing".to_string()
                };
                Ok(exited(0, &format!("{found}\n")))
            } else {
                panic!("unexpected guest command {command:?}");
            }
        }

        fn read_file(&self, path: &str, _: Cancelled) -> Result<Vec<u8>, Failure> {
            let guest = self.guest.lock().unwrap();
            guest
                .files
                .get(path)
                .cloned()
                .ok_or_else(|| Failure::Error(format!("no {path}")))
        }

        fn delete(&self) -> Result<(), String> {
            let log = &self.shared.log;
            log.lock().unwrap().push(format!("{} delete", self.name));
            Ok(())
        }
    }

    struct FakeWarm {
        name: String,
        shared: Shared,
    }

    impl Source for FakeWarm {
        fn branch(&self, name: &str) -> Result<Box<dyn Machine>, String> {
            let log = &self.shared.log;
            log.lock()
                .unwrap()
                .push(format!("{} branch {name}", self.name));
            Ok(Box::new(FakeBranch {
                name: name.into(),
                shared: self.shared.clone(),
                guest: Mutex::default(),
            }))
        }

        fn delete(&self) -> Result<(), String> {
            let log = &self.shared.log;
            log.lock().unwrap().push(format!("{} delete", self.name));
            Ok(())
        }
    }

    struct World {
        log: Log,
        /// Each warm machine created: its name, image, and spec.
        specs: Arc<Mutex<Vec<(String, String, MachineSpec)>>>,
        execs: Execs,
        sandbox: Sandbox,
    }

    /// A sandbox whose warm machines branch FakeBranches missing `missing`, and whose `devin`
    /// runs `behavior` with the branch's guest.
    fn world(
        missing: &[&str],
        behavior: impl Fn(&mut Guest, &str) -> Result<ExecResult, ExecError> + Send + Sync + 'static,
    ) -> World {
        let shared = Shared {
            log: Arc::default(),
            execs: Arc::default(),
            behavior: Arc::new(behavior),
            missing: missing.iter().map(|s| s.to_string()).collect(),
        };
        let specs: Arc<Mutex<Vec<(String, String, MachineSpec)>>> = Arc::default();
        let (log, execs, made) = (shared.log.clone(), shared.execs.clone(), specs.clone());
        let factory: Factory = Box::new(move |name, image, spec| {
            shared.log.lock().unwrap().push(format!("create {name}"));
            made.lock()
                .unwrap()
                .push((name.to_string(), image.to_string(), spec.clone()));
            Ok(Box::new(FakeWarm {
                name: name.into(),
                shared: shared.clone(),
            }) as Box<dyn Source>)
        });
        let sandbox = Sandbox {
            image: format!("ghcr.io/x/runtime@sha256:{}", "a".repeat(64)),
            memory_mib: 4096,
            timeout_seconds: 600,
            env: [
                ("HOME", "/root"),
                ("PATH", "/usr/bin:/bin"),
                ("PWD", "/workspace"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
            factory,
            login: Box::new(|_| Ok(LOGIN.to_string())),
            login_by_secret: false,
            warm: Mutex::default(),
        };
        World {
            log,
            specs,
            execs,
            sandbox,
        }
    }

    fn answering(
        answer: &'static str,
    ) -> impl Fn(&mut Guest, &str) -> Result<ExecResult, ExecError> + Send + Sync + 'static {
        move |guest: &mut Guest, _: &str| {
            guest.write(ANSWER, answer);
            Ok(exited(0, ""))
        }
    }

    fn failing(
        code: i32,
        stderr: &'static str,
    ) -> impl Fn(&mut Guest, &str) -> Result<ExecResult, ExecError> + Send + Sync + 'static {
        move |_: &mut Guest, _: &str| {
            Ok(ExecResult {
                exit_code: code,
                stdout: String::new(),
                stderr: stderr.into(),
            })
        }
    }

    struct Fixture {
        dir: tempfile::TempDir,
        skill: PathBuf,
        item: Item,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("labeled");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "Label it.\n").unwrap();
        let fields = json!({"id": "i1", "source": "slack", "situation": "Should we ship?",
                            "context_files": ["context/thread.txt"]});
        let item = Item {
            id: "i1".into(),
            source: "slack".into(),
            fields: fields.as_object().unwrap().clone(),
            context: vec![("context/thread.txt".into(), "Earlier messages".into())],
        };
        Fixture { dir, skill, item }
    }

    const QUIET: super::Log<'static> = &|_: &str, _: String, _: Value| {};

    fn call<'a>(fixture: &'a Fixture, cancelled: Cancelled<'a>) -> Call<'a> {
        Call {
            provider: Provider::Devin,
            model: "claude-opus-5-5-low",
            item: &fixture.item,
            skill_dir: Some(fixture.skill.as_path()),
            prompt: "Write the reply to /out/answer.json",
            cancelled,
            log: QUIET,
        }
    }

    fn deletes(world: &World) -> usize {
        let log = world.log.lock().unwrap();
        log.iter().filter(|line| line.ends_with(" delete")).count()
    }

    #[test]
    fn on_a_provider_no_command_gets_the_login_and_files_move_by_transfer_alone() {
        let fixture = fixture();
        let mut world = world(&[], |guest: &mut Guest, _: &str| {
            assert_eq!(guest.text(GUEST_LOGIN).unwrap(), ENV_LOGIN);
            assert!(
                guest
                    .text("/in/items/i1.json")
                    .unwrap()
                    .contains("Should we ship?")
            );
            assert_eq!(
                guest.text("/in/context/thread.txt").unwrap(),
                "Earlier messages"
            );
            // The agent printed both logins' tokens, and the environment's whole login file.
            let printed = json!({"steps": ["s3cret-login", "env-only-token", ENV_LOGIN]});
            guest.write(TRANSCRIPT, &printed.to_string());
            guest.write(ANSWER, r#"{"reply": "Ship it, env-only-token."}"#);
            Ok(exited(0, ""))
        });
        world.sandbox.login_by_secret = true;
        let never = || false;
        let (answer, transcript) = run(&world.sandbox, &call(&fixture, &never));
        // The answer and transcript were redacted in the machine of the environment's login, and
        // the transcript on the Mac of the Mac's.
        assert_eq!(answer.unwrap()["reply"], "Ship it, [redacted].");
        assert_eq!(
            transcript.unwrap(),
            json!({"steps": [
                "[redacted]",
                "[redacted]",
                "windsurf_api_key = \"[redacted]\"\n"
            ]})
        );
        let execs = world.execs.lock().unwrap();
        for (command, env) in execs.iter() {
            assert!(!env.contains_key(LOGIN_ENV), "{command:?}");
            assert!(
                !command
                    .iter()
                    .any(|arg| arg == UNPACK_SCRIPT || arg == FILE_CHECK),
                "{command:?}"
            );
        }
        let scripts: Vec<&str> = execs
            .iter()
            .filter(|(command, _)| command[0] == "/bin/sh")
            .map(|(command, _)| command[2].as_str())
            .collect();
        assert!(scripts.contains(&SECRET_LOGIN_SCRIPT), "{scripts:?}");
        assert!(scripts.contains(&OUT_SCRIPT), "{scripts:?}");
        let redaction = execs
            .iter()
            .find(|(command, _)| command[0] == "perl")
            .expect("the redaction ran");
        assert_eq!(
            redaction.0[3..],
            [
                "--",
                "DEVIN_CREDS",
                ".local/share/devin/credentials.toml",
                "tmp/golem-transcript.json",
                "out/answer.json",
                "tmp/golem-agent.stdout",
                "tmp/golem-agent.stderr"
            ]
        );
    }

    #[test]
    fn on_a_provider_the_agents_output_comes_from_its_redacted_files() {
        let fixture = fixture();
        let mut world = world(&[], failing(3, "the login is env-only-token"));
        world.sandbox.login_by_secret = true;
        let never = || false;
        let (answer, _) = run(&world.sandbox, &call(&fixture, &never));
        assert_eq!(
            answer,
            Err(VmError::Failed(
                "devin exited 3: the login is [redacted]".into()
            ))
        );
        let execs = world.execs.lock().unwrap();
        let agent = execs
            .iter()
            .find(|(command, _)| command.get(2).is_some_and(|script| script == AGENT_SCRIPT))
            .unwrap();
        assert_eq!(agent.0[6], DEVIN);
        assert_eq!(
            agent.0[..6],
            [
                "/bin/sh",
                "-c",
                AGENT_SCRIPT,
                "sh",
                "../tmp/golem-agent.stdout",
                "../tmp/golem-agent.stderr"
            ]
        );
    }

    #[test]
    fn on_a_provider_a_failing_agent_whose_output_cant_be_read_says_why() {
        let fixture = fixture();
        let world = world(&[], |guest: &mut Guest, _: &str| {
            guest.write("/fail-redaction", "");
            Ok(ExecResult {
                exit_code: 3,
                stdout: String::new(),
                stderr: String::new(),
            })
        });
        let mut world = world;
        world.sandbox.login_by_secret = true;
        let never = || false;
        let (answer, transcript) = run(&world.sandbox, &call(&fixture, &never));
        let Err(VmError::Failed(error)) = answer else {
            panic!("{answer:?}");
        };
        assert!(
            error.starts_with(
                "devin exited 3: its output is unknown: the call's files could not be read \
                 without Devin's login: the redaction exited 1"
            ),
            "{error}"
        );
        assert_eq!(transcript, None);
    }

    #[test]
    fn on_a_provider_a_failed_redaction_reads_neither_the_transcript_nor_the_answer() {
        let fixture = fixture();
        let mut world = world(&[], |guest: &mut Guest, _: &str| {
            guest.write("/fail-redaction", "");
            guest.write(TRANSCRIPT, r#"{"steps": []}"#);
            guest.write(ANSWER, r#"{"reply": "Ship it."}"#);
            Ok(exited(0, ""))
        });
        world.sandbox.login_by_secret = true;
        let never = || false;
        let (answer, transcript) = run(&world.sandbox, &call(&fixture, &never));
        assert_eq!(
            answer,
            Err(VmError::Failed(
                "the call's files could not be read without Devin's login: the redaction exited \
                 1; each of /tmp/golem-transcript.json, /out/answer.json, \
                 /tmp/golem-agent.stdout, /tmp/golem-agent.stderr must be a plain file or missing"
                    .into()
            ))
        );
        assert_eq!(transcript, None);
    }

    #[test]
    fn a_call_reports_the_warm_machine_its_branch_the_agents_exit_and_the_branch_deleted() {
        let fixture = fixture();
        let world = world(&[], failing(1, "usage_limit_reached"));
        let never = || false;
        let seen: Mutex<Vec<(String, String, Value)>> = Mutex::new(Vec::new());
        let log = |phase: &str, message: String, details: Value| {
            seen.lock()
                .unwrap()
                .push((phase.to_string(), message, details));
        };
        let call = Call {
            log: &log,
            ..call(&fixture, &never)
        };
        assert!(run(&world.sandbox, &call).0.is_err());
        assert!(run(&world.sandbox, &call).0.is_err());
        let seen = seen.into_inner().unwrap();
        let phases: Vec<&str> = seen.iter().map(|(phase, ..)| phase.as_str()).collect();
        // Only the first call creates the warm machine.
        assert_eq!(
            phases,
            [
                "vm_warm_created",
                "vm_created",
                "vm_agent_exited",
                "vm_deleted",
                "vm_created",
                "vm_agent_exited",
                "vm_deleted"
            ]
        );
        let warm = world.specs.lock().unwrap()[0].0.clone();
        assert_eq!(
            seen[0].2,
            json!({"machine": warm, "image": world.sandbox.image})
        );
        let name = seen[1].2["machine"].as_str().unwrap().to_string();
        assert_ne!(name, seen[4].2["machine"].as_str().unwrap());
        assert_eq!(
            seen[1].2,
            json!({"machine": name, "image": world.sandbox.image, "warm_machine": warm})
        );
        assert_eq!(seen[2].1, format!("devin exited 1 in machine {name}"));
        assert_eq!(seen[2].2, json!({"machine": name, "exit_code": 1}));
        assert_eq!(seen[3].2, json!({"machine": name}));
    }

    #[test]
    fn a_call_runs_in_a_branch_holding_its_files_and_reaching_only_its_agents_servers() {
        let fixture = fixture();
        let world = world(&[], |guest: &mut Guest, prompt: &str| {
            assert_eq!(
                guest.text("/in/context/thread.txt").unwrap(),
                "Earlier messages"
            );
            let item: Value =
                serde_json::from_str(&guest.text("/in/items/i1.json").unwrap()).unwrap();
            assert_eq!(item["situation"], "Should we ship?");
            assert!(!guest.files.keys().any(|path| path.contains("answers")));
            assert_eq!(prompt, "Write the reply to /out/answer.json");
            guest.write(ANSWER, "```json\n{\"reply\": \"Ship it\"}\n```\n");
            Ok(exited(0, ""))
        });
        let never = || false;
        let answer = run(&world.sandbox, &call(&fixture, &never)).0.unwrap();
        assert_eq!(answer["reply"], "Ship it");

        let specs = world.specs.lock().unwrap();
        assert_eq!(specs.len(), 1);
        let (warm, image, spec) = &specs[0];
        assert_eq!(image, &world.sandbox.image);
        assert_eq!(
            spec,
            &MachineSpec {
                memory_mib: Some(4096),
                volumes: vec![(fixture.skill.canonicalize().unwrap(), "/skill".into())],
                // Devin's own hosts, then the servers the login names.
                allow_hosts: [
                    "api.devin.ai",
                    "app.devin.ai",
                    "server.example.com",
                    "app.example.com",
                    "api.example.com"
                ]
                .map(String::from)
                .to_vec(),
                branchable: true,
            }
        );

        let execs = world.execs.lock().unwrap();
        let first: Vec<&str> = execs.iter().map(|(c, _)| c[0].as_str()).collect();
        assert_eq!(
            first,
            [
                "/bin/sh", "/bin/sh", "/bin/sh", "devin", "/bin/sh", "/bin/sh"
            ]
        );
        assert_eq!(
            &execs[3].0,
            &[
                "devin",
                "-p",
                "--model",
                "claude-opus-5-5-low",
                "--permission-mode",
                "dangerous",
                "--respect-workspace-trust",
                "false",
                "--export",
                "/tmp/golem-transcript.json",
                "--",
                "Write the reply to /out/answer.json",
            ]
        );
        let log = world.log.lock().unwrap();
        let name = log[1].rsplit(' ').next().unwrap();
        assert_eq!(
            *log,
            [
                format!("create {warm}"),
                format!("{warm} branch {name}"),
                format!("{name} delete")
            ]
        );
    }

    #[test]
    fn calls_branch_one_warm_machine_per_skill_folder_which_goes_when_the_sandbox_does() {
        let fixture = fixture();
        let other = fixture.dir.path().join("base");
        std::fs::create_dir_all(&other).unwrap();
        let world = world(&[], answering(r#"{"reply": "x"}"#));
        let never = || false;
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| run(&world.sandbox, &call(&fixture, &never)).0.unwrap());
            }
        });
        let base = Call {
            skill_dir: Some(other.as_path()),
            ..call(&fixture, &never)
        };
        run(&world.sandbox, &base).0.unwrap();
        let none = Call {
            skill_dir: None,
            ..call(&fixture, &never)
        };
        run(&world.sandbox, &none).0.unwrap();
        let skills: Vec<Vec<(PathBuf, String)>> = world
            .specs
            .lock()
            .unwrap()
            .iter()
            .map(|(_, _, spec)| spec.volumes.clone())
            .collect();
        assert_eq!(
            skills,
            [
                vec![(fixture.skill.canonicalize().unwrap(), "/skill".into())],
                vec![(other.canonicalize().unwrap(), "/skill".into())],
                vec![],
            ]
        );
        let World { log, sandbox, .. } = world;
        let branches: BTreeSet<String> = log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|line| Some(line.split_once(" branch ")?.1.to_string()))
            .collect();
        assert_eq!(branches.len(), 6);
        assert_eq!(log.lock().unwrap().len(), 3 + 6 * 2);
        drop(sandbox);
        let log = log.lock().unwrap();
        // The warm machines go last, each after every branch of it.
        let tail: Vec<&String> = log[log.len() - 3..].iter().collect();
        assert!(
            tail.iter()
                .all(|line| line.contains("-warm-") && line.ends_with(" delete")),
            "{log:?}"
        );
    }

    #[test]
    fn a_warm_machine_that_fails_to_start_fails_every_call_sharing_it_without_trying_again() {
        let fixture = fixture();
        let mut world = world(&[], answering("{}"));
        let tries = Arc::new(Mutex::new(0));
        let counted = tries.clone();
        world.sandbox.factory = Box::new(move |_, _, _| {
            *counted.lock().unwrap() += 1;
            Err("Smol machine startup failed: no memfd".into())
        });
        let never = || false;
        for _ in 0..2 {
            assert_eq!(
                run(&world.sandbox, &call(&fixture, &never)).0.unwrap_err(),
                VmError::Failed(
                    "the warm Smol machine didn't start: Smol machine startup failed: no memfd"
                        .into()
                )
            );
        }
        assert_eq!(*tries.lock().unwrap(), 1);
    }

    #[test]
    fn the_login_reaches_the_machine_only_through_the_command_that_writes_it() {
        let fixture = fixture();
        let world = world(&[], answering(r#"{"reply": "x"}"#));
        let never = || false;
        run(&world.sandbox, &call(&fixture, &never)).0.unwrap();
        let execs = world.execs.lock().unwrap();
        let logins: Vec<&(Vec<String>, BTreeMap<String, String>)> = execs
            .iter()
            .filter(|(_, env)| env.contains_key(LOGIN_ENV))
            .collect();
        assert_eq!(logins.len(), 1);
        let (command, env) = logins[0];
        assert_eq!(env[LOGIN_ENV], LOGIN);
        assert!(command[2].contains("umask 077"));
        assert!(command[2].contains("$HOME/.local/share/devin/credentials.toml"));
        for (command, _) in execs.iter() {
            assert!(
                !command.iter().any(|arg| arg.contains("s3cret")),
                "{command:?}"
            );
        }
        let (_, agent_env) = execs
            .iter()
            .find(|(command, _)| command[0] == DEVIN)
            .unwrap();
        assert!(!agent_env.contains_key(LOGIN_ENV));
        assert!(
            !format!("{:?}", world.specs.lock().unwrap()).contains("s3cret"),
            "the warm machine's spec carries no login"
        );
    }

    #[test]
    fn the_branch_is_deleted_whether_the_call_succeeds_fails_or_is_cancelled() {
        let fixture = fixture();
        let never = || false;
        let cases: Vec<(World, VmError)> = vec![
            (
                world(&[], failing(1, "usage_limit_reached: org spend cap")),
                VmError::Failed("devin exited 1: usage_limit_reached: org spend cap".into()),
            ),
            (
                world(&[], |_: &mut Guest, _: &str| Ok(exited(0, ""))),
                VmError::Unusable("the agent wrote no /out/answer.json".into()),
            ),
            (
                world(&[], answering("not json")),
                VmError::Unusable("/out/answer.json is not one JSON object".into()),
            ),
            (
                world(&[], |_: &mut Guest, _: &str| {
                    Err(ExecError::Timeout(
                        "Smol agent execution reached its timeout".into(),
                    ))
                }),
                VmError::Failed("devin reached the 600-second timeout".into()),
            ),
            (
                world(&[], |_: &mut Guest, _: &str| Err(ExecError::Cancelled)),
                VmError::Cancelled,
            ),
        ];
        for (world, expected) in cases {
            assert_eq!(
                run(&world.sandbox, &call(&fixture, &never)).0.unwrap_err(),
                expected
            );
            assert_eq!(deletes(&world), 1, "{expected:?}");
        }
    }

    #[test]
    fn the_agents_export_comes_back_whether_its_try_succeeds_fails_or_times_out() {
        let fixture = fixture();
        let never = || false;
        const EXPORT: &str = r#"{"schema_version": "ATIF-v1.7", "steps": []}"#;
        let exporting = |answer: Option<&'static str>,
                         result: fn() -> Result<ExecResult, ExecError>| {
            move |guest: &mut Guest, _: &str| {
                guest.write("/tmp/golem-transcript.json", EXPORT);
                if let Some(answer) = answer {
                    guest.write(ANSWER, answer);
                }
                result()
            }
        };
        let cases = [
            (
                world(
                    &[],
                    exporting(Some(r#"{"reply": "hi"}"#), || Ok(exited(0, ""))),
                ),
                true,
            ),
            (world(&[], exporting(None, || Ok(exited(1, "")))), false),
            (
                world(
                    &[],
                    exporting(None, || Err(ExecError::Timeout("slow".into()))),
                ),
                false,
            ),
        ];
        for (world, answered) in cases {
            let (answer, transcript) = run(&world.sandbox, &call(&fixture, &never));

            assert_eq!(answer.is_ok(), answered, "{answer:?}");
            assert_eq!(transcript, Some(serde_json::from_str(EXPORT).unwrap()));
            assert_eq!(deletes(&world), 1);
        }
    }

    #[test]
    fn devins_login_never_reaches_the_transcript() {
        let fixture = fixture();
        let never = || false;
        let world = world(&[], |guest: &mut Guest, _: &str| {
            let login = guest.text(GUEST_LOGIN).unwrap();
            let export = json!({"schema_version": "ATIF-v1.7", "steps": [
                {"step_id": 1, "source": "agent", "message": "The token is s3cret-login.",
                 "observation": {"results": [{"content": login}]}},
            ]});
            guest.write("/tmp/golem-transcript.json", &export.to_string());
            guest.write(ANSWER, r#"{"reply": "hi"}"#);
            Ok(exited(0, ""))
        });

        let (_, transcript) = run(&world.sandbox, &call(&fixture, &never));

        let text = transcript.unwrap().to_string();
        assert!(!text.contains("s3cret-login"), "{text}");
        assert!(text.contains("The token is [redacted]."), "{text}");
        assert!(text.contains(r#""content":"[redacted]\n""#), "{text}");
    }

    #[test]
    fn a_missing_or_symlinked_export_gives_no_transcript_and_still_an_answer() {
        let fixture = fixture();
        let never = || false;
        let linked = world(&[], |guest: &mut Guest, _: &str| {
            guest.write("/tmp/golem-transcript.json", "{}");
            guest.links.insert("/tmp/golem-transcript.json".into());
            guest.write(ANSWER, r#"{"reply": "hi"}"#);
            Ok(exited(0, ""))
        });
        for world in [world(&[], answering(r#"{"reply": "hi"}"#)), linked] {
            let (answer, transcript) = run(&world.sandbox, &call(&fixture, &never));

            assert_eq!(answer.unwrap()["reply"], "hi");
            assert_eq!(transcript, None);
        }
    }

    #[test]
    fn an_answer_over_1_mib_is_unusable() {
        let fixture = fixture();
        let world = world(&[], |guest: &mut Guest, _: &str| {
            let big = format!("{{\"reply\": \"{}\"}}", "x".repeat(1024 * 1024));
            guest.write(ANSWER, &big);
            Ok(exited(0, ""))
        });
        let never = || false;
        assert_eq!(
            run(&world.sandbox, &call(&fixture, &never)).0.unwrap_err(),
            VmError::Unusable("/out/answer.json is over 1 MiB".into())
        );
    }

    #[test]
    fn an_image_without_devin_fails_clearly_before_the_login_goes_in() {
        let fixture = fixture();
        let world = world(&["devin"], |_: &mut Guest, _: &str| unreachable!());
        let never = || false;
        let error = run(&world.sandbox, &call(&fixture, &never)).0.unwrap_err();
        assert_eq!(
            error,
            VmError::Failed(
                "the sandbox image has no devin; build the runtime image with it installed and \
                 list it in the runtime's executables"
                    .into()
            )
        );
        assert_eq!(deletes(&world), 1);
        let execs = world.execs.lock().unwrap();
        assert!(execs.iter().all(|(_, env)| !env.contains_key(LOGIN_ENV)));
    }

    #[test]
    fn a_symlinked_answer_is_not_followed() {
        let fixture = fixture();
        let world = world(&[], |guest: &mut Guest, _: &str| {
            guest.write(ANSWER, r#"{"reply": "the login"}"#);
            guest.links.insert(ANSWER.into());
            Ok(exited(0, ""))
        });
        let never = || false;
        assert_eq!(
            run(&world.sandbox, &call(&fixture, &never)).0.unwrap_err(),
            VmError::Unusable("/out/answer.json is not a plain file".into())
        );
    }

    #[test]
    fn a_context_path_that_could_leave_the_folder_fails_before_any_machine() {
        let mut fixture = fixture();
        fixture.item.context = vec![("../escape.txt".into(), "x".into())];
        let world = world(&[], answering("{}"));
        let never = || false;
        let error = run(&world.sandbox, &call(&fixture, &never)).0.unwrap_err();
        assert!(
            matches!(&error, VmError::Failed(message) if message.contains("plain relative path")),
            "{error:?}"
        );
        assert!(world.specs.lock().unwrap().is_empty());
    }

    #[test]
    fn a_cancelled_call_starts_no_machine() {
        let fixture = fixture();
        let world = world(&[], answering("{}"));
        let cancelled = || true;
        assert_eq!(
            run(&world.sandbox, &call(&fixture, &cancelled))
                .0
                .unwrap_err(),
            VmError::Cancelled
        );
        assert!(world.specs.lock().unwrap().is_empty());
    }

    fn runtime(executables: &[&str]) -> SandboxRuntime {
        SandboxRuntime {
            schema_version: "1".into(),
            workspace_root: PathBuf::from("/"),
            image: format!("ghcr.io/x/runtime@sha256:{}", "a".repeat(64)),
            image_digest: format!("sha256:{}", "a".repeat(64)),
            timeout_seconds: 900,
            network_enabled: true,
            environment_overrides: [("HOME", "/root"), ("PWD", "/workspace")]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            runtime_files: Vec::new(),
            passthrough_environment: Vec::new(),
            executables: executables.iter().map(|s| s.to_string()).collect(),
            memory_mib: 4096,
        }
    }

    fn plan(tools: bool) -> Plan {
        Plan::parse(&json!({
            "question": "q", "dataset": "/data", "split": "tune",
            "arms": [{"id": "base"}, {"id": "labeled"}],
            "steps": [
                {"name": "draft", "type": "draft", "provider": "devin", "model": "m",
                 "tools": tools},
                {"name": "judge", "type": "judge", "provider": "devin", "model": "m",
                 "judges": 1, "metrics": ["reasoning"]},
            ],
            "primary_metric": "reasoning", "pilot_items": 1,
        }))
        .unwrap()
    }

    #[test]
    fn tool_using_steps_need_a_runtime_whose_image_has_their_agent() {
        let codes = |plan: &Plan, configured: Option<&Result<SandboxRuntime, String>>| {
            check_runtime(plan, configured)
                .into_iter()
                .map(|found| found.code)
                .collect::<Vec<_>>()
        };
        let tools = plan(true);
        assert_eq!(codes(&tools, None), ["missing_sandbox_runtime"]);
        assert_eq!(
            codes(&tools, Some(&Err("no such file".into()))),
            ["invalid_sandbox_runtime"]
        );
        assert_eq!(
            codes(&tools, Some(&Ok(runtime(&["codex"])))),
            ["provider_not_in_runtime"]
        );
        assert!(codes(&tools, Some(&Ok(runtime(&["codex", "devin"])))).is_empty());
        assert!(codes(&plan(false), None).is_empty());
    }

    #[test]
    fn the_guest_environment_is_the_runtimes_overrides_and_a_path_only() {
        let sandbox = Sandbox::from_runtime(&runtime(&["devin"]));
        let names: Vec<&str> = sandbox.env.keys().map(String::as_str).collect();
        assert_eq!(names, ["HOME", "PATH", "PWD"]);
        assert_eq!(
            sandbox.env["PATH"],
            format!("/root/.local/bin:{GUEST_PATH}")
        );
        assert_eq!((sandbox.memory_mib, sandbox.timeout_seconds), (4096, 900));
    }

    /// Node, which the runtime image has, fetches each URL and opens a TCP connection to each
    /// address, printing one line each: `<target> ok` or `<target> blocked <reason>`.
    const NET_PROBE: &str = r#"
const net = require('net');
const url = (u) => fetch(u, {signal: AbortSignal.timeout(15000)})
  .then((r) => `${u} ok ${r.status}`, (e) => `${u} blocked ${e.cause?.code || e.name}`);
const tcp = (ip) => new Promise((done) => {
  const s = net.connect({host: ip, port: 443, timeout: 10000});
  s.on('connect', () => { s.destroy(); done(`${ip} ok`); });
  s.on('timeout', () => { s.destroy(); done(`${ip} blocked timeout`); });
  s.on('error', (e) => done(`${ip} blocked ${e.code}`));
});
(async () => { for (const t of process.argv.slice(1)) console.log(await (t.startsWith('http') ? url(t) : tcp(t))); })();
"#;

    /// Golem's own path for a tool-using call, on the real Smol CLI: a warm machine made from the
    /// configured runtime with Devin's hosts, then a branch of it. The branch must reach
    /// api.devin.ai (any HTTP status) but not example.com, by name or by its address.
    /// `SMOLMACHINES_RUNTIME=<runtime.json> cargo test -p golem --locked -- --ignored real_branch`
    #[test]
    #[ignore = "needs the Smol CLI, network, and SMOLMACHINES_RUNTIME naming a runtime with node"]
    fn a_real_branch_reaches_the_model_api_and_not_example_com() {
        use std::net::ToSocketAddrs;
        let runtime = configured_runtime()
            .expect("SMOLMACHINES_RUNTIME is unset")
            .unwrap();
        let smol = smol_executable_at_least(MIN_TOOLS_SMOL_VERSION).unwrap();
        let address = ("example.com", 443)
            .to_socket_addrs()
            .unwrap()
            .find(|address| address.is_ipv4())
            .unwrap()
            .ip()
            .to_string();
        let spec = MachineSpec {
            allow_hosts: DEVIN_HOSTS.iter().map(|host| host.to_string()).collect(),
            branchable: true,
            ..MachineSpec::default()
        };
        let warm =
            CliMachine::create(&smol, &machine_name("probe"), &runtime.image, true, &spec).unwrap();
        let branch = warm.branch(&machine_name("probe"));
        let probed = branch.as_ref().map_err(String::clone).and_then(|branch| {
            let command = [
                "node",
                "-e",
                NET_PROBE,
                "https://api.devin.ai",
                "https://example.com",
            ]
            .iter()
            .map(|part| part.to_string())
            .chain([address.clone()])
            .collect::<Vec<_>>();
            branch
                .exec(&command, None)
                .map_err(|error| format!("{error:?}"))
        });
        if let Ok(branch) = &branch {
            Machine::delete(branch).unwrap();
        }
        Machine::delete(&warm).unwrap();
        let output = probed.unwrap();
        assert_eq!(output.exit_code, 0, "{output:?}");
        let lines: Vec<&str> = output.stdout.lines().collect();
        assert_eq!(lines.len(), 3, "{output:?}");
        assert!(
            lines[0].starts_with("https://api.devin.ai ok "),
            "{lines:?}"
        );
        assert!(
            lines[1].starts_with("https://example.com blocked "),
            "{lines:?}"
        );
        assert!(
            lines[2].starts_with(&format!("{address} blocked ")),
            "{lines:?}"
        );
    }
}
