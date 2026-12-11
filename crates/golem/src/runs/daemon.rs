//! `golem daemon`, Prompting Time's start command (through bin/golem-run): executes run
//! stages and experiments, and hosts chats, until stopped. Plugin actions start, continue, and
//! cancel runs by writing the run database; the daemon notices through SQLite's `data_version`
//! and claims each active run whose stage waits (`stage_claim` NULL), then each waiting
//! experiment, at most three at a time in all. Each chat with a message waiting gets a host
//! thread of its own (`chat::host`), outside that limit, since a chat waits on its user most of
//! the time.
//!
//! - One daemon per state folder: it holds `<state>/run.lock`, as bin/golem-run always has
//!   (mkdir, then its process ID in `run.lock/pid`; a lock whose process is gone or no longer
//!   runs golem-run is stale and taken over), and one per run database: an exclusive `flock`
//!   on `<db>.daemon-lock`, which the OS drops even on SIGKILL.
//! - At start, active runs an earlier daemon claimed go through recovery: a persisted success
//!   is finalized, reflection resumes its review initialization, anything else fails, so no paid
//!   call repeats. Experiments an earlier daemon claimed go back to the queue: each of their
//!   calls is recorded as it ends, so only the calls that hadn't succeeded run again. A chat
//!   turn an earlier daemon ran ends with an error, since its harness stopped with it.
//! - A run cancelled in the database gets its stage's cancel token within one poll; the judge
//!   clients stop at their next call boundary, and sandbox and CLI processes are stopped.
//! - Every commit by anyone touches `<state>/runs-changed`, which Prompting Time watches.
//! - SIGUSR1 (set-key) re-executes the daemon once no stage or chat turn runs, so it reads saved
//!   keys and settings again; SIGTERM, SIGINT, or SIGHUP cancel in-flight stages, stop the chat
//!   harnesses, and exit.

use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;

use super::service::{self, Recovered};
use super::store::Store;
use crate::chat::{self, ChatStore};
use crate::experiments::{self, store::ExperimentStore};
use crate::failure::{Failure, Result, configuration};

const POLL: Duration = Duration::from_millis(250);
const MAX_STAGES: usize = 3;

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
             one at another database with WEAVE_AGENT_SIGNALS_RUN_DB",
            db.display()
        )));
    }
    Ok(file)
}

struct Flight {
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<()>,
    /// An experiment's, not a run stage's.
    experiment: bool,
}

/// A chat's host thread.
struct Host {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

fn new_instance() -> String {
    let mut bytes = [0u8; 4];
    super::store::getrandom(&mut bytes);
    format!("{}-{}", std::process::id(), hex::encode(bytes))
}

struct Daemon {
    store: Arc<Store>,
    experiments: Arc<ExperimentStore>,
    chats: Arc<ChatStore>,
    instance: String,
    /// In-flight run stages by run ID and experiments by experiment ID.
    flights: HashMap<String, Flight>,
    /// Chat hosts by chat ID.
    hosts: HashMap<String, Host>,
}

impl Daemon {
    /// Claims each waiting active run, then each waiting experiment, oldest first, while fewer
    /// than MAX_STAGES run; then each chat with a message waiting for a host.
    fn claim_waiting(&mut self) {
        for run in self.store.list_active().unwrap_or_default() {
            if self.flights.len() >= MAX_STAGES {
                break;
            }
            if run.stage_claim.is_some()
                || run.current_stage_succeeded()
                || self.flights.contains_key(&run.run_id)
            {
                continue;
            }
            let stage: &'static str = match run.status.as_str() {
                "scoring" => "scoring",
                "judging" => "judging",
                _ => "reflecting",
            };
            match self.store.claim(&run.run_id, stage, &self.instance) {
                Ok(true) => self.start(run.run_id.clone(), stage),
                Ok(false) => {}
                Err(error) => eprintln!("golem daemon: claiming {}: {error}", run.run_id),
            }
        }
        for id in self.experiments.list_waiting().unwrap_or_default() {
            if self.flights.len() >= MAX_STAGES {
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

    fn start(&mut self, run_id: String, stage: &'static str) {
        eprintln!("golem daemon: {run_id} {stage}");
        let cancel = Arc::new(AtomicBool::new(false));
        let (store, token, id) = (self.store.clone(), cancel.clone(), run_id.clone());
        let handle = std::thread::spawn(move || {
            service::execute_stage(&store, &id, stage, &token);
        });
        let flight = Flight {
            cancel,
            handle,
            experiment: false,
        };
        self.flights.insert(run_id, flight);
    }

    fn start_experiment(&mut self, id: String) {
        eprintln!("golem daemon: {id}");
        let cancel = Arc::new(AtomicBool::new(false));
        let (store, token, claimed) = (self.experiments.clone(), cancel.clone(), id.clone());
        let handle = std::thread::spawn(move || {
            experiments::execute::run(&store, &claimed, &token);
        });
        let flight = Flight {
            cancel,
            handle,
            experiment: true,
        };
        self.flights.insert(id, flight);
    }

    /// Sets the cancel token of each in-flight run or experiment cancelled in the database;
    /// drops finished flights and chat hosts, and counts them.
    fn propagate_cancels(&mut self, watcher: &Connection) -> usize {
        for (id, flight) in &mut self.flights {
            let query = if flight.experiment {
                "SELECT status FROM experiments WHERE experiment_id = ?"
            } else {
                "SELECT status FROM runs WHERE run_id = ?"
            };
            let status: Option<String> = watcher.query_row(query, [id], |row| row.get(0)).ok();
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

/// Recovers the active runs earlier daemons claimed; their experiments go back to the queue,
/// and so do their chats, a turn under way ending with an error, and the chats they were
/// deleting are deleted.
fn recover(store: &Store, experiment_store: &ExperimentStore, chats: &ChatStore) -> Result<()> {
    experiments::execute::recover(experiment_store);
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
    for run in store
        .list_active()
        .map_err(|e| Failure::Other(e.to_string()))?
    {
        if run.stage_claim.is_none() {
            continue;
        }
        match service::recover(store, &run) {
            Ok(Recovered::Queued) => eprintln!("golem daemon: resuming {}", run.run_id),
            Ok(Recovered::Settled) => {}
            Err(error) => eprintln!("golem daemon: recovering {}: {error}", run.run_id),
        }
    }
    Ok(())
}

/// Deletes the Smol machines an earlier daemon serving this database left behind, when a
/// sandbox runtime is set (Golem makes machines only then). The list is read before this daemon
/// makes any machine, so it never names one of this daemon's; the deletes, seconds each, run
/// beside serving.
fn remove_leftover_machines() {
    use crate::challenges::smol;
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
    let outcome = serve(db);
    match outcome {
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
    let store = Arc::new(Store::open(db).map_err(|e| configuration(e.to_string()))?);
    let experiment_store =
        Arc::new(ExperimentStore::open(db).map_err(|e| configuration(e.to_string()))?);
    let chats = Arc::new(ChatStore::open(db).map_err(|e| configuration(e.to_string()))?);
    crate::challenges::smol::own_machines_for(db);
    recover(&store, &experiment_store, &chats)?;
    remove_leftover_machines();
    let watcher = Connection::open(db)?;
    watcher.busy_timeout(Duration::from_millis(5000))?;
    let mut daemon = Daemon {
        store,
        experiments: experiment_store,
        chats,
        instance: new_instance(),
        flights: HashMap::new(),
        hosts: HashMap::new(),
    };
    eprintln!(
        "golem daemon: serving {} as {}",
        db.display(),
        daemon.instance
    );
    let mut seen: Option<i64> = None;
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
        if version != seen || ended > 0 {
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
            eprintln!("golem daemon: restarting to read keys and settings again");
            daemon.stop_hosts(Instant::now() + Duration::from_secs(5));
            return Ok(true);
        }
        std::thread::sleep(POLL);
    }
}
