//! `golem daemon`, Prompting Time's start command (through bin/golem-run): runs experiments and
//! hosts chats until stopped. Plugin actions start and cancel experiments and send chat messages
//! by writing the run database; the daemon notices through SQLite's `data_version` and claims
//! each waiting experiment (`stage_claim` NULL), at most three at a time. Each chat with a
//! message waiting gets a host thread of its own (`chat::host`), outside that limit, since a
//! chat waits on its user most of the time.
//!
//! - One daemon per state folder: it holds `<state>/run.lock`, as bin/golem-run always has
//!   (mkdir, then its process ID in `run.lock/pid`; a lock whose process is gone or no longer
//!   runs golem-run is stale and taken over), and one per run database: an exclusive `flock`
//!   on `<db>.daemon-lock`, which the OS drops even on SIGKILL.
//! - At start, experiments an earlier daemon claimed go back to the queue: each of their calls is
//!   recorded as it ends, so only the calls that hadn't succeeded run again. A chat turn an
//!   earlier daemon ran ends with an error, since its harness stopped with it. Smol machines an
//!   earlier daemon serving this database left behind are deleted, and so are provider
//!   environments an earlier daemon of this install left.
//! - An experiment cancelled in the database gets its cancel token within one poll; its CLI and
//!   machine processes are stopped.
//! - Every commit by anyone touches `<state>/runs-changed`, which Prompting Time watches.
//! - SIGUSR1 re-executes the daemon, keeping its process ID and so its locks, once no experiment
//!   or chat turn runs: the install flow sends it (`pkill -USR1 -f 'golem-run daemon'`) after
//!   installing a new libexec/golem, so the new build takes over without Prompting Time's Stop and
//!   Start, and it reads the settings again. SIGTERM, SIGINT, or SIGHUP cancel in-flight
//!   experiments, stop the chat harnesses, and exit.

use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::chat::{self, ChatStore};
use crate::experiments::{self, store::ExperimentStore};
use crate::failure::{Failure, Result, configuration};

const POLL: Duration = Duration::from_millis(250);
/// How long a provider may take to list leftover environments, which experiments wait for at the
/// daemon's start; the deletes then take the provider's own deadlines. Black-box tests may name
/// another in `GOLEM_TEST_SWEEP_LIST_DEADLINE`.
const SWEEP_LIST_DEADLINE: Duration = Duration::from_secs(10);
const MAX_EXPERIMENTS: usize = 3;

static STOP: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);

extern "C" fn on_stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

extern "C" fn on_restart(_: libc::c_int) {
    RESTART.store(true, Ordering::SeqCst);
}

fn install_signals() {
    // SAFETY: the handlers only store to atomics, which is async-signal-safe.
    unsafe {
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(signal, on_stop as *const () as libc::sighandler_t);
        }
        libc::signal(libc::SIGUSR1, on_restart as *const () as libc::sighandler_t);
    }
}

/// Whether process `pid` runs golem-run: a word of its command line ends in exactly
/// `golem-run` (bin/golem-run starts the daemon under that name).
fn runs_golem_run(pid: i32) -> bool {
    let Ok(found) = std::process::Command::new("/bin/ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&found.stdout)
        .split_whitespace()
        .any(|word| {
            Path::new(word)
                .file_name()
                .is_some_and(|n| n == "golem-run")
        })
}

fn lock_pid(lock: &Path) -> Option<i32> {
    std::fs::read_to_string(lock.join("pid"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Takes `<state>/run.lock` as bin/golem-run did; a re-executed daemon already holds it.
fn take_run_lock(state: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(state)?;
    let lock = state.join("run.lock");
    let me = std::process::id() as i32;
    if std::fs::create_dir(&lock).is_err() {
        let mut holder = lock_pid(&lock);
        for _ in 0..20 {
            if holder.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            holder = lock_pid(&lock);
        }
        if holder != Some(me) {
            if let Some(pid) = holder
                && runs_golem_run(pid)
            {
                return Err(Failure::Other(format!(
                    "process {pid} is already running Golem; see {}/pid",
                    lock.display()
                )));
            }
            if lock_pid(&lock) == holder {
                let _ = std::fs::remove_dir_all(&lock);
            }
            if std::fs::create_dir(&lock).is_err() {
                return Err(Failure::Other(format!(
                    "another copy took {} first",
                    lock.display()
                )));
            }
        }
    }
    crate::state::write_atomic(&lock.join("pid"), &format!("{me}\n"))?;
    Ok(lock)
}

fn release_run_lock(lock: &Path) {
    if lock_pid(lock) == Some(std::process::id() as i32) {
        let _ = std::fs::remove_dir_all(lock);
    }
}

/// An exclusive lock beside the run database, held while the daemon runs.
fn lock_database(db: &Path) -> Result<std::fs::File> {
    let path = PathBuf::from(format!("{}.daemon-lock", db.display()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    // SAFETY: flock on a file descriptor this process owns.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(configuration(format!(
            "another Golem daemon already uses the run database {}; stop it, or point this \
             one at another database with GOLEM_RUN_DB",
            db.display()
        )));
    }
    Ok(file)
}

/// An experiment the daemon runs.
struct Flight {
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

/// A chat's host thread.
struct Host {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

fn new_instance() -> String {
    let mut bytes = [0u8; 4];
    crate::db::getrandom(&mut bytes);
    format!("{}-{}", std::process::id(), hex::encode(bytes))
}

struct Daemon {
    experiments: Arc<ExperimentStore>,
    chats: Arc<ChatStore>,
    instance: String,
    /// In-flight experiments by experiment ID.
    flights: HashMap<String, Flight>,
    /// Chat hosts by chat ID.
    hosts: HashMap<String, Host>,
    /// Whether the start's sweep has read its lists of leftover environments; no experiment is
    /// claimed before.
    listed: Arc<AtomicBool>,
}

impl Daemon {
    /// Claims each waiting experiment, oldest first, while fewer than MAX_EXPERIMENTS run, once
    /// the start's sweep has listed leftover environments; then each chat with a message waiting
    /// for a host.
    fn claim_waiting(&mut self) {
        let experiments = if self.listed.load(Ordering::SeqCst) {
            self.experiments.list_waiting().unwrap_or_default()
        } else {
            Vec::new()
        };
        for id in experiments {
            if self.flights.len() >= MAX_EXPERIMENTS {
                break;
            }
            if self.flights.contains_key(&id) {
                continue;
            }
            match self.experiments.claim(&id, &self.instance) {
                Ok(true) => self.start_experiment(id),
                Ok(false) => {}
                Err(error) => eprintln!("golem daemon: claiming {id}: {error}"),
            }
        }
        for id in self.chats.list_waiting().unwrap_or_default() {
            if self.hosts.contains_key(&id) {
                continue;
            }
            match self.chats.claim(&id, &self.instance) {
                Ok(true) => self.start_host(id),
                Ok(false) => {}
                Err(error) => eprintln!("golem daemon: claiming {id}: {error}"),
            }
        }
    }

    fn start_host(&mut self, id: String) {
        eprintln!("golem daemon: {id}");
        let stop = Arc::new(AtomicBool::new(false));
        let (store, token, claimed, claim) = (
            self.chats.clone(),
            stop.clone(),
            id.clone(),
            self.instance.clone(),
        );
        let handle = std::thread::spawn(move || {
            chat::host::serve(&store, &claimed, &claim, &token);
        });
        self.hosts.insert(id, Host { stop, handle });
    }

    /// Stops every chat host and waits for them, at most until `deadline`.
    fn stop_hosts(&self, deadline: Instant) {
        for host in self.hosts.values() {
            host.stop.store(true, Ordering::SeqCst);
        }
        while self.hosts.values().any(|h| !h.handle.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn start_experiment(&mut self, id: String) {
        eprintln!("golem daemon: {id}");
        let cancel = Arc::new(AtomicBool::new(false));
        let (store, token, claimed) = (self.experiments.clone(), cancel.clone(), id.clone());
        let handle = std::thread::spawn(move || {
            experiments::execute::run(&store, &claimed, &token);
        });
        self.flights.insert(id, Flight { cancel, handle });
    }

    /// Sets the cancel token of each in-flight experiment cancelled in the database; drops
    /// finished flights and chat hosts, and counts them.
    fn propagate_cancels(&mut self, watcher: &Connection) -> usize {
        for (id, flight) in &mut self.flights {
            let status: Option<String> = watcher
                .query_row(
                    "SELECT status FROM experiments WHERE experiment_id = ?",
                    [id],
                    |row| row.get(0),
                )
                .ok();
            if status.as_deref() == Some("cancelled") || status.is_none() {
                flight.cancel.store(true, Ordering::SeqCst);
            }
        }
        let before = self.flights.len() + self.hosts.len();
        self.flights
            .retain(|_, flight| !flight.handle.is_finished());
        self.hosts.retain(|_, host| !host.handle.is_finished());
        before - self.flights.len() - self.hosts.len()
    }
}

/// The experiments earlier daemons claimed go back to the queue, and so do their chats, a turn
/// under way ending with an error, and the chats they were deleting are deleted.
fn recover(experiment_store: &ExperimentStore, chats: &ChatStore) {
    experiments::execute::recover(experiment_store);
    experiments::execute::archive_ended(experiment_store);
    match chats.recover() {
        Ok(released) => {
            for id in released {
                eprintln!("golem daemon: released {id}");
            }
        }
        Err(error) => eprintln!("golem daemon: recovering chats: {error}"),
    }
    // Chats an earlier daemon was deleting when it stopped; their harnesses stopped with it.
    for id in chats.list_deleting().unwrap_or_default() {
        match chat::finish_delete(chats, &id) {
            Ok(_) => eprintln!("golem daemon: deleted {id}"),
            Err(error) => eprintln!("golem daemon: chat {id}: {error}"),
        }
    }
}

/// Deletes the Smol machines an earlier daemon serving this database left behind, when a
/// sandbox runtime is set (Golem makes machines only then). The list is read before this daemon
/// makes any machine, so it never names one of this daemon's; the deletes, seconds each, run
/// beside serving.
fn remove_leftover_machines() {
    use crate::smol::machine as smol;
    let configured =
        std::env::var("SMOLMACHINES_RUNTIME").is_ok_and(|path| !path.trim().is_empty());
    if !configured {
        return;
    }
    let Ok(executable) = smol::smol_executable() else {
        return;
    };
    let names = match smol::leftover_machines(&executable) {
        Ok(names) => names,
        Err(error) => {
            eprintln!("golem daemon: listing leftover Smol machines: {error}");
            return;
        }
    };
    if names.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for name in names {
            match smol::remove_machine(&executable, &name) {
                Ok(()) => eprintln!("golem daemon: deleted leftover Smol machine {name}"),
                Err(error) => {
                    eprintln!("golem daemon: deleting leftover Smol machine {name}: {error}")
                }
            }
        }
    });
}

/// Deletes the provider environments an earlier daemon of this install left behind, on every
/// provider the eevee config names for a Golem kind of call. A call deletes its environment when
/// it ends, but one whose provider or daemon died mid-call leaves it running until its lifetime
/// ends. Only environments labeled with this install's owner id
/// (`placement::provider_owner`) and `product=golem` are touched, never another install's or
/// product's. It runs beside serving, listing on every provider at once, and sets `listed` once
/// every list is read or has failed: at most 60 seconds for a provider to start, 10 to list, and
/// 5 for one that failed to exit. The daemon claims no experiment before then, so a list never
/// names an environment of this daemon's own calls, while chats, which use no provider, start at
/// once. A setting, provider, list, or delete that fails is logged and skipped.
fn remove_leftover_environments(listed: Arc<AtomicBool>) {
    use eevee_sandbox::client::{Deadlines, Provider};
    std::thread::spawn(move || {
        let (providers, problems) = experiments::placement::golem_providers();
        for problem in problems {
            eprintln!("golem daemon: can't sweep leftover environments: {problem}");
        }
        if providers.is_empty() {
            listed.store(true, Ordering::SeqCst);
            return;
        }
        let owner = match experiments::placement::provider_owner() {
            Ok(owner) => owner,
            Err(error) => {
                eprintln!("golem daemon: can't sweep leftover environments: {error}");
                listed.store(true, Ordering::SeqCst);
                return;
            }
        };
        let labels = std::collections::BTreeMap::from([
            ("owner".to_string(), owner),
            (
                "product".to_string(),
                experiments::placement::PRODUCT.to_string(),
            ),
        ]);
        let list = |spec: eevee_sandbox::config::ProviderSpec| {
            let name = spec.name;
            let found = Provider::spawn(&spec.command, &spec.options, &[]).and_then(|provider| {
                let provider = provider.with_deadlines(Deadlines {
                    cleanup: crate::state::test_timeout(
                        "GOLEM_TEST_SWEEP_LIST_DEADLINE",
                        SWEEP_LIST_DEADLINE,
                    ),
                    ..Deadlines::default()
                });
                let found = provider.list(&labels)?;
                Ok((provider.with_deadlines(Deadlines::default()), found))
            });
            match found {
                Ok((_, found)) if found.is_empty() => None,
                Ok((provider, found)) => Some((name, provider, found)),
                Err(error) => {
                    eprintln!(
                        "golem daemon: provider {name}: can't sweep leftover environments: {error}"
                    );
                    None
                }
            }
        };
        let leftovers: Vec<_> = std::thread::scope(|scope| {
            let listing: Vec<_> = providers
                .into_iter()
                .map(|spec| scope.spawn(|| list(spec)))
                .collect();
            listing
                .into_iter()
                .filter_map(|listing| listing.join().ok().flatten())
                .collect()
        });
        listed.store(true, Ordering::SeqCst);
        for (name, provider, found) in leftovers {
            for environment in found {
                let id = &environment.id.0;
                match provider.delete(&environment.id) {
                    Ok(()) => eprintln!(
                        "golem daemon: deleted leftover environment {id} on provider {name}"
                    ),
                    Err(error) => eprintln!(
                        "golem daemon: deleting leftover environment {id} on provider {name}: \
                         {error}"
                    ),
                }
            }
        }
    });
}

/// Re-executes this program with its own arguments, keeping its process ID and so the lock.
fn reexec() -> Failure {
    use std::os::unix::process::CommandExt;
    let mut args = std::env::args_os();
    let argv0 = args.next().unwrap_or_default();
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(&argv0));
    let error = std::process::Command::new(exe)
        .arg0(argv0)
        .args(args)
        .exec();
    Failure::Other(format!("could not restart: {error}"))
}

/// Runs the daemon until a stop signal; returns its exit code.
pub fn run(db: &Path) -> Result<i32> {
    install_signals();
    let state = crate::state::state_dir();
    let lock = take_run_lock(&state)?;
    match serve(db) {
        Ok(true) => Err(reexec()),
        Ok(false) => {
            release_run_lock(&lock);
            Ok(130)
        }
        Err(error) => {
            release_run_lock(&lock);
            Err(error)
        }
    }
}

/// Serves until stopped; true when it should re-execute.
fn serve(db: &Path) -> Result<bool> {
    let _db_lock = lock_database(db)?;
    let experiment_store =
        Arc::new(ExperimentStore::open(db).map_err(|e| configuration(e.to_string()))?);
    let chats = Arc::new(ChatStore::open(db).map_err(|e| configuration(e.to_string()))?);
    crate::smol::machine::own_machines_for(db);
    recover(&experiment_store, &chats);
    remove_leftover_machines();
    let listed = Arc::new(AtomicBool::new(false));
    remove_leftover_environments(listed.clone());
    let watcher = Connection::open(db)?;
    watcher.busy_timeout(Duration::from_millis(5000))?;
    let mut daemon = Daemon {
        experiments: experiment_store,
        chats,
        instance: new_instance(),
        flights: HashMap::new(),
        hosts: HashMap::new(),
        listed,
    };
    eprintln!(
        "golem daemon: serving {} as {}",
        db.display(),
        daemon.instance
    );
    let mut seen: Option<i64> = None;
    let mut was_listed = false;
    loop {
        if STOP.load(Ordering::SeqCst) {
            for flight in daemon.flights.values_mut() {
                flight.cancel.store(true, Ordering::SeqCst);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            daemon.stop_hosts(deadline);
            while daemon.flights.values().any(|f| !f.handle.is_finished())
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            return Ok(false);
        }
        let version: Option<i64> = watcher
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .ok();
        let ended = daemon.propagate_cancels(&watcher);
        // The experiments waiting while the sweep listed are claimed once it has.
        let now_listed = !was_listed && daemon.listed.load(Ordering::SeqCst);
        was_listed |= now_listed;
        if version != seen || ended > 0 || now_listed {
            if seen.is_some() && version != seen {
                let _ = crate::notify_runs_changed();
            }
            seen = version;
            daemon.claim_waiting();
        }
        if RESTART.load(Ordering::SeqCst)
            && daemon.flights.is_empty()
            && !daemon.chats.busy(&daemon.instance).unwrap_or(true)
        {
            eprintln!(
                "golem daemon: restarting to run the installed build and read settings again"
            );
            daemon.stop_hosts(Instant::now() + Duration::from_secs(5));
            return Ok(true);
        }
        std::thread::sleep(POLL);
    }
}
