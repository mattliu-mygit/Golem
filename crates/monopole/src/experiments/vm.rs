//! Tool-using calls (a step with `"tools": true`), each in its own Smol machine:
//!
//! ```text
//! host: stage the item's files (items/<id>.json and its context files, never answers/ unless
//!       the plan's hidden_answers exception let a context file come from there)
//! smol machine create   -v <staged>/in:/in:ro  [-v <skill_dir>:/skill:ro]  -v <staged>/out:/out:rw
//!                       --allow-host <the provider's API hosts only>
//! guest: command -v devin                    (the image must have the agent)
//! guest: write ~/.local/share/devin/credentials.toml, umask 077, from a secret env variable
//! guest: devin -p --permission-mode dangerous --respect-workspace-trust false -- <prompt>
//! host: delete the machine (always: success, failure, timeout, cancel), then read
//!       <staged>/out/answer.json, a plain file only, as the call's answer
//! ```
//!
//! On the Mac a full-tool `devin -p` could read anything the user can, reach any host, and use
//! the user's keys; in the machine only the call's files exist, traffic is limited to the model
//! API, and the agent's sessions vanish with the machine.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use monopole_eval::judges::cli::Provider;
use serde_json::{Map, Value, json};

use super::dataset::Item;
use super::plan::{Plan, Problem, problem};
use crate::challenges::runtime::{self, SandboxRuntime};
use crate::challenges::safe_error;
use crate::challenges::smol::{
    Access, Cancelled, CliMachine, ExecError, ExecOptions, ExecResult, Machine, MachineSpec,
    smol_executable,
};

/// The hosts a machine running Devin may reach.
///
/// UNVERIFIED: the 2026-12-04 spike showed only that `--allow-host` limits traffic (it allowed
/// api.github.com and blocked example.com); which hosts `devin -p` itself needs was not measured.
/// `api.devin.ai` is Devin's API host. `app.devin.ai` is a guess for its login and session
/// service. Phase 5's manual check (a real `devin -p` in a machine) must confirm this list; a
/// host missing from it shows as a DNS failure in the call's error.
pub const DEVIN_HOSTS: [&str; 2] = ["api.devin.ai", "app.devin.ai"];

/// The setting (as the environment variable `settings::apply` sets) naming the sandbox runtime
/// document, which reflection's paired challenge reads too.
const RUNTIME_SETTING: &str = "SMOLMACHINES_RUNTIME";
/// Devin's executable, which the runtime image must provide.
const DEVIN: &str = "devin";
/// Devin's stored login, under the host's home and the guest's.
const DEVIN_LOGIN: &str = ".local/share/devin/credentials.toml";
/// The guest variable carrying Devin's login, given only to the command that writes it.
const LOGIN_ENV: &str = "DEVIN_CREDS";
const LOGIN_SCRIPT: &str = "set -e; umask 077; mkdir -p \"$HOME/.local/share/devin\" /workspace; \
printf %s \"$DEVIN_CREDS\" > \"$HOME/.local/share/devin/credentials.toml\"";
/// The guest's PATH when the runtime sets none; Devin's installer puts it in `~/.local/bin`.
const GUEST_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const IN: &str = "/in";
const SKILL: &str = "/skill";
const OUT: &str = "/out";
/// Where the agent starts; the runtime document's `PWD`.
const WORKDIR: &str = "/workspace";
const ANSWER: &str = "answer.json";
const MAX_ANSWER_BYTES: u64 = 1024 * 1024;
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
/// be one, it must load, and its image's `executables` must list each step's agent.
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
                 Monopole's settings in Prompting Time, or set \"tools\": false",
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

/// Creates and starts a machine: its name, image, and what it gets.
pub type Factory =
    Box<dyn Fn(&str, &str, &MachineSpec) -> Result<Box<dyn Machine>, String> + Send + Sync>;
/// A provider's stored login, as the text of its file.
pub type Login = Box<dyn Fn(Provider) -> Result<String, String> + Send + Sync>;

/// Where tool-using calls run: the runtime's image, memory, and timeout, the guest environment,
/// and how machines start and logins are read (tests replace both).
pub struct Sandbox {
    pub image: String,
    pub memory_mib: u64,
    pub timeout_seconds: u64,
    /// Every guest command's environment: the runtime's guest overrides and a PATH, never host
    /// variables, so no other host secret reaches a machine where an agent runs with tools.
    pub env: BTreeMap<String, String>,
    pub factory: Factory,
    pub login: Login,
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
                    &smol_executable()?,
                    name,
                    image,
                    true,
                    spec,
                )?) as Box<dyn Machine>)
            }),
            login: Box::new(stored_login),
        }
    }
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
    /// Told when the machine is created, when the agent exits, and when the machine is deleted.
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

/// The call's host folders, removed when dropped.
struct Staging {
    _dir: tempfile::TempDir,
    input: PathBuf,
    output: PathBuf,
}

/// Copies the item's JSON and its context files into a fresh folder the machine reads at /in,
/// beside an empty one it writes at /out.
fn stage(item: &Item) -> Result<Staging, String> {
    let dir = tempfile::Builder::new()
        .prefix("monopole-vm-")
        .tempdir()
        .map_err(|error| format!("the call's folders could not be made: {error}"))?;
    // Smol shares host paths as given; macOS's temporary folder is behind a symlink.
    let root = dir
        .path()
        .canonicalize()
        .map_err(|error| format!("the call's folders could not be made: {error}"))?;
    let (input, output) = (root.join("in"), root.join("out"));
    std::fs::create_dir_all(&output)
        .map_err(|error| format!("the call's folders could not be made: {error}"))?;
    let write = |relative: &Path, text: &str| -> Result<(), String> {
        let path = input.join(relative);
        std::fs::create_dir_all(path.parent().unwrap_or(input.as_path()))
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|error| format!("{} could not be staged: {error}", relative.display()))
    };
    let fields = serde_json::to_string_pretty(&item.fields).map_err(|error| error.to_string())?;
    write(
        &Path::new("items").join(format!("{}.json", item.id)),
        &fields,
    )?;
    for (relative, text) in &item.context {
        let path = Path::new(relative);
        let plain = path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if relative.is_empty() || !plain {
            return Err(format!(
                "context file {relative} must be a plain relative path, without . or .., to be \
                 copied into the machine"
            ));
        }
        write(path, text)?;
    }
    Ok(Staging {
        _dir: dir,
        input,
        output,
    })
}

fn machine_name() -> String {
    let mut bytes = [0u8; 4];
    crate::runs::store::getrandom(&mut bytes);
    format!("hillclimb-{}", hex::encode(bytes))
}

/// Runs one call in a fresh machine and returns the JSON object it wrote to /out/answer.json.
pub fn run(sandbox: &Sandbox, call: &Call) -> Result<Map<String, Value>, VmError> {
    let Some(hosts) = hosts(call.provider) else {
        return Err(VmError::Failed(format!(
            "tool-using steps can't run {} yet; use devin",
            call.provider.name()
        )));
    };
    if (call.cancelled)() {
        return Err(VmError::Cancelled);
    }
    let staging = stage(call.item).map_err(VmError::Failed)?;
    let login = (sandbox.login)(call.provider).map_err(VmError::Failed)?;
    let mut volumes = vec![(staging.input.clone(), IN.to_string(), Access::ReadOnly)];
    if let Some(dir) = call.skill_dir {
        let shared = dir.canonicalize().map_err(|error| {
            VmError::Failed(format!(
                "the skill folder {} can't be shared: {error}",
                dir.display()
            ))
        })?;
        volumes.push((shared, SKILL.to_string(), Access::ReadOnly));
    }
    volumes.push((staging.output.clone(), OUT.to_string(), Access::ReadWrite));
    let spec = MachineSpec {
        memory_mib: Some(sandbox.memory_mib),
        volumes,
        allow_hosts: hosts.iter().map(|host| host.to_string()).collect(),
    };
    let name = machine_name();
    let machine = (sandbox.factory)(&name, &sandbox.image, &spec).map_err(|error| {
        VmError::Failed(format!(
            "the Smol machine didn't start: {}",
            safe_error(&error)
        ))
    })?;
    (call.log)(
        "vm_created",
        format!("Machine {name} created"),
        json!({"machine": name, "image": sandbox.image}),
    );
    let ran = work(sandbox, call, &*machine, &login, &name);
    // The machine goes whatever happened, so a failure, timeout, or cancel leaves none behind,
    // and the answer is read only once nothing in the machine can change it.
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
    ran?;
    read_answer(&staging.output.join(ANSWER))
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

/// In the machine `name`: checks the image has Devin, writes Devin's login, and runs the agent.
fn work(
    sandbox: &Sandbox,
    call: &Call,
    machine: &dyn Machine,
    login: &str,
    name: &str,
) -> Result<(), VmError> {
    let setup = |command: Vec<String>, env: BTreeMap<String, String>, what: &str| {
        machine
            .exec(
                &command,
                Some(&options(env, "/", SETUP_TIMEOUT_SECONDS, call.cancelled)),
            )
            .map_err(|error| exec_failure(error, what, SETUP_TIMEOUT_SECONDS))
    };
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
    let mut env = sandbox.env.clone();
    env.insert(LOGIN_ENV.into(), login.into());
    let signed_in = setup(shell(LOGIN_SCRIPT, &[]), env, "writing Devin's login")?;
    if signed_in.exit_code != 0 {
        return Err(VmError::Failed(format!(
            "Devin's login could not be written in the machine (exit {}): {}",
            signed_in.exit_code,
            tail(&signed_in)
        )));
    }
    let command: Vec<String> = [
        DEVIN,
        "-p",
        "--model",
        call.model,
        "--permission-mode",
        "dangerous",
        "--respect-workspace-trust",
        "false",
        "--",
        call.prompt,
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let timeout = sandbox.timeout_seconds;
    let done = machine
        .exec(
            &command,
            Some(&options(
                sandbox.env.clone(),
                WORKDIR,
                timeout,
                call.cancelled,
            )),
        )
        .map_err(|error| exec_failure(error, DEVIN, timeout))?;
    (call.log)(
        "vm_agent_exited",
        format!("{DEVIN} exited {} in machine {name}", done.exit_code),
        json!({"machine": name, "exit_code": done.exit_code}),
    );
    if done.exit_code != 0 {
        return Err(VmError::Failed(format!(
            "{DEVIN} exited {}: {}",
            done.exit_code,
            tail(&done)
        )));
    }
    Ok(())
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

/// The answer the agent wrote: a plain file (a symlink the agent made is never followed out
/// of the folder), at most 1 MiB, holding one JSON object.
fn read_answer(path: &Path) -> Result<Map<String, Value>, VmError> {
    let unusable = |why: &str| VmError::Unusable(why.to_string());
    let Ok(found) = std::fs::symlink_metadata(path) else {
        return Err(unusable("the agent wrote no /out/answer.json"));
    };
    if !found.is_file() {
        return Err(unusable("/out/answer.json is not a plain file"));
    }
    if found.len() > MAX_ANSWER_BYTES {
        return Err(unusable("/out/answer.json is over 1 MiB"));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| unusable(&format!("/out/answer.json could not be read: {error}")))?;
    match serde_json::from_str(unfenced(&text)) {
        Ok(Value::Object(answer)) => Ok(answer),
        _ => Err(unusable("/out/answer.json is not one JSON object")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::challenges::Failure;
    use crate::challenges::smol::tests::FakeMachine;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    type Behavior = Arc<dyn Fn(&MachineSpec, &str) -> Result<ExecResult, ExecError> + Send + Sync>;
    type Execs = Arc<Mutex<Vec<(Vec<String>, BTreeMap<String, String>)>>>;

    const LOGIN: &str = "token = \"s3cret-login\"\n";

    /// A FakeMachine whose every command and environment is recorded.
    struct Recorder {
        inner: FakeMachine,
        execs: Execs,
    }

    impl Machine for Recorder {
        fn write_file(
            &self,
            path: &str,
            data: &[u8],
            mode: Option<u32>,
            cancelled: Cancelled,
        ) -> Result<(), Failure> {
            self.inner.write_file(path, data, mode, cancelled)
        }

        fn exec(
            &self,
            command: &[String],
            options: Option<&ExecOptions>,
        ) -> Result<ExecResult, ExecError> {
            let env = options.map(|o| o.env.clone()).unwrap_or_default();
            self.execs.lock().unwrap().push((command.to_vec(), env));
            self.inner.exec(command, options)
        }

        fn read_file(&self, path: &str, cancelled: Cancelled) -> Result<Vec<u8>, Failure> {
            self.inner.read_file(path, cancelled)
        }

        fn delete(&self) -> Result<(), String> {
            self.inner.delete()
        }
    }

    struct World {
        log: Arc<Mutex<Vec<String>>>,
        specs: Arc<Mutex<Vec<(String, String, MachineSpec)>>>,
        execs: Execs,
        sandbox: Sandbox,
    }

    /// A sandbox whose machines are FakeMachines missing `missing`; `devin` runs `behavior` with
    /// the machine's spec, so it can read /in and write /out on the host.
    fn world(
        missing: &[&str],
        behavior: impl Fn(&MachineSpec, &str) -> Result<ExecResult, ExecError> + Send + Sync + 'static,
    ) -> World {
        let log = Arc::new(Mutex::new(Vec::new()));
        let specs = Arc::new(Mutex::new(Vec::new()));
        let execs: Execs = Arc::new(Mutex::new(Vec::new()));
        let behavior: Behavior = Arc::new(behavior);
        let missing: Vec<String> = missing.iter().map(|s| s.to_string()).collect();
        let (shared_log, shared_specs, shared_execs) = (log.clone(), specs.clone(), execs.clone());
        let factory: Factory = Box::new(move |name, image, spec| {
            shared_log.lock().unwrap().push(format!("create {name}"));
            shared_specs
                .lock()
                .unwrap()
                .push((name.to_string(), image.to_string(), spec.clone()));
            let (behavior, spec) = (behavior.clone(), spec.clone());
            Ok(Box::new(Recorder {
                inner: FakeMachine {
                    name: name.into(),
                    log: shared_log.clone(),
                    files: Mutex::new(BTreeMap::new()),
                    agent: Arc::new(move |prompt: &str| behavior(&spec, prompt)),
                    version: String::new(),
                    missing: missing.clone(),
                    fail_unpack: false,
                },
                execs: shared_execs.clone(),
            }) as Box<dyn Machine>)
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
        };
        World {
            log,
            specs,
            execs,
            sandbox,
        }
    }

    fn exited(code: i32, stderr: &str) -> ExecResult {
        ExecResult {
            exit_code: code,
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }

    /// The host folder shared at `guest`.
    fn host(spec: &MachineSpec, guest: &str) -> PathBuf {
        spec.volumes
            .iter()
            .find(|(_, shared, _)| shared == guest)
            .unwrap()
            .0
            .clone()
    }

    fn answering(
        answer: &'static str,
    ) -> impl Fn(&MachineSpec, &str) -> Result<ExecResult, ExecError> + Send + Sync + 'static {
        move |spec: &MachineSpec, _: &str| {
            std::fs::write(host(spec, OUT).join(ANSWER), answer).unwrap();
            Ok(exited(0, ""))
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

    const QUIET: Log<'static> = &|_: &str, _: String, _: Value| {};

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

    #[test]
    fn a_call_reports_its_machine_created_the_agents_exit_and_the_machine_deleted() {
        let fixture = fixture();
        let world = world(&[], |_: &MachineSpec, _: &str| {
            Ok(exited(1, "usage_limit_reached"))
        });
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
        assert!(run(&world.sandbox, &call).is_err());
        let seen = seen.into_inner().unwrap();
        let phases: Vec<&str> = seen.iter().map(|(phase, ..)| phase.as_str()).collect();
        assert_eq!(phases, ["vm_created", "vm_agent_exited", "vm_deleted"]);
        let name = world.specs.lock().unwrap()[0].0.clone();
        assert_eq!(
            seen[0].2,
            json!({"machine": name, "image": world.sandbox.image})
        );
        assert_eq!(seen[1].1, format!("devin exited 1 in machine {name}"));
        assert_eq!(seen[1].2, json!({"machine": name, "exit_code": 1}));
        assert_eq!(seen[2].2, json!({"machine": name}));
    }

    fn deletes(world: &World) -> usize {
        let log = world.log.lock().unwrap();
        log.iter().filter(|line| line.ends_with(" delete")).count()
    }

    #[test]
    fn a_call_runs_in_a_machine_sharing_its_folders_and_reaching_only_the_model_api() {
        let fixture = fixture();
        let world = world(&[], |spec: &MachineSpec, prompt: &str| {
            let input = host(spec, IN);
            assert_eq!(
                std::fs::read_to_string(input.join("context/thread.txt")).unwrap(),
                "Earlier messages"
            );
            let item: Value = serde_json::from_str(
                &std::fs::read_to_string(input.join("items/i1.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(item["situation"], "Should we ship?");
            assert!(!input.join("answers").exists());
            assert_eq!(prompt, "Write the reply to /out/answer.json");
            std::fs::write(
                host(spec, OUT).join(ANSWER),
                "```json\n{\"reply\": \"Ship it\"}\n```\n",
            )
            .unwrap();
            Ok(exited(0, ""))
        });
        let never = || false;
        let answer = run(&world.sandbox, &call(&fixture, &never)).unwrap();
        assert_eq!(answer["reply"], "Ship it");

        let specs = world.specs.lock().unwrap();
        assert_eq!(specs.len(), 1);
        let (name, image, spec) = &specs[0];
        assert_eq!(image, &world.sandbox.image);
        assert_eq!(spec.memory_mib, Some(4096));
        let shared: Vec<(&str, Access)> = spec
            .volumes
            .iter()
            .map(|(_, guest, access)| (guest.as_str(), *access))
            .collect();
        assert_eq!(
            shared,
            [
                ("/in", Access::ReadOnly),
                ("/skill", Access::ReadOnly),
                ("/out", Access::ReadWrite)
            ]
        );
        assert_eq!(spec.volumes[1].0, fixture.skill.canonicalize().unwrap());
        assert_eq!(spec.allow_hosts, DEVIN_HOSTS);
        // The call's host folders are gone once it ends.
        assert!(!spec.volumes[0].0.exists() && !spec.volumes[2].0.exists());

        let execs = world.execs.lock().unwrap();
        let first: Vec<&str> = execs.iter().map(|(c, _)| c[0].as_str()).collect();
        assert_eq!(first, ["/bin/sh", "/bin/sh", "devin"]);
        assert_eq!(
            &execs[2].0,
            &[
                "devin",
                "-p",
                "--model",
                "claude-opus-5-5-low",
                "--permission-mode",
                "dangerous",
                "--respect-workspace-trust",
                "false",
                "--",
                "Write the reply to /out/answer.json",
            ]
        );
        let log = world.log.lock().unwrap();
        assert_eq!(log.first().unwrap(), &format!("create {name}"));
        assert_eq!(log.last().unwrap(), &format!("{name} delete"));
    }

    #[test]
    fn the_login_reaches_the_machine_only_through_the_command_that_writes_it() {
        let fixture = fixture();
        let world = world(&[], answering(r#"{"reply": "x"}"#));
        let never = || false;
        run(&world.sandbox, &call(&fixture, &never)).unwrap();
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
        let (_, agent_env) = execs.last().unwrap();
        assert!(!agent_env.contains_key(LOGIN_ENV));
        assert!(
            !format!("{:?}", world.specs.lock().unwrap()).contains("s3cret"),
            "the machine's spec carries no login"
        );
    }

    #[test]
    fn the_machine_is_deleted_whether_the_call_succeeds_fails_or_is_cancelled() {
        let fixture = fixture();
        let never = || false;
        let cases: Vec<(World, VmError)> = vec![
            (
                world(&[], |_: &MachineSpec, _: &str| {
                    Ok(exited(1, "usage_limit_reached: org spend cap"))
                }),
                VmError::Failed("devin exited 1: usage_limit_reached: org spend cap".into()),
            ),
            (
                world(&[], |_: &MachineSpec, _: &str| Ok(exited(0, ""))),
                VmError::Unusable("the agent wrote no /out/answer.json".into()),
            ),
            (
                world(&[], answering("not json")),
                VmError::Unusable("/out/answer.json is not one JSON object".into()),
            ),
            (
                world(&[], |_: &MachineSpec, _: &str| {
                    Err(ExecError::Timeout(
                        "Smol agent execution reached its timeout".into(),
                    ))
                }),
                VmError::Failed("devin reached the 600-second timeout".into()),
            ),
            (
                world(&[], |_: &MachineSpec, _: &str| Err(ExecError::Cancelled)),
                VmError::Cancelled,
            ),
        ];
        for (world, expected) in cases {
            assert_eq!(
                run(&world.sandbox, &call(&fixture, &never)).unwrap_err(),
                expected
            );
            assert_eq!(deletes(&world), 1, "{expected:?}");
        }
    }

    #[test]
    fn an_image_without_devin_fails_clearly_before_the_login_goes_in() {
        let fixture = fixture();
        let world = world(&["devin"], |_: &MachineSpec, _: &str| unreachable!());
        let never = || false;
        let error = run(&world.sandbox, &call(&fixture, &never)).unwrap_err();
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
    fn a_symlinked_answer_is_not_followed_out_of_the_folder() {
        let fixture = fixture();
        let outside = fixture.dir.path().join("private.json");
        std::fs::write(&outside, r#"{"reply": "a host secret"}"#).unwrap();
        let world = world(&[], move |spec: &MachineSpec, _: &str| {
            std::os::unix::fs::symlink(&outside, host(spec, OUT).join(ANSWER)).unwrap();
            Ok(exited(0, ""))
        });
        let never = || false;
        assert_eq!(
            run(&world.sandbox, &call(&fixture, &never)).unwrap_err(),
            VmError::Unusable("/out/answer.json is not a plain file".into())
        );
    }

    #[test]
    fn a_context_path_that_could_leave_the_folder_fails_before_any_machine() {
        let mut fixture = fixture();
        fixture.item.context = vec![("../escape.txt".into(), "x".into())];
        let world = world(&[], answering("{}"));
        let never = || false;
        let error = run(&world.sandbox, &call(&fixture, &never)).unwrap_err();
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
            run(&world.sandbox, &call(&fixture, &cancelled)).unwrap_err(),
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
}
