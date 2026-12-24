//! `golem daemon`, Prompting Time's start command (through bin/golem-run): runs experiments and
//! hosts chats until stopped. Plugin actions start and cancel experiments and send chat messages
//! by writing the run database; the daemon notices through SQLite's `data_version` and claims
//! each waiting experiment (`stage_claim` NULL), at most three at a time. Chats run on a thread
//! of their own, eevee-chat's host (`eevee_chat::host::run`) over the run database's chat tables
//! (`chat::ChatStore`), outside that limit, since a chat waits on its user most of the time.
//!
//! - One daemon per state folder: it holds `<state>/run.lock`, Prompting Time's run lock
//!   (`prompting_time_plugin::run_lock`: its process ID in `run.lock/pid`; a lock whose process
//!   is gone or no longer runs golem-run is stale and taken over), and one per run database: an
//!   exclusive lock on `<db>.daemon-lock`, which the OS drops even on SIGKILL. Its chat host
//!   holds eevee-chat's host lock for the chats, `<db>.chat-host` (`ChatStore::host_lock`).
//! - At start, experiments an earlier daemon claimed go back to the queue: each of their calls is
//!   recorded as it ends, so only the calls that hadn't succeeded run again. A chat turn an
//!   earlier daemon ran ends with a note, since its agent stopped with it, and a chat it was
//!   deleting is deleted (eevee-chat's recovery, as its host starts). Smol machines an
//!   earlier daemon serving this database left behind are deleted, and so are provider
//!   environments an earlier daemon of this install left.
//! - An experiment cancelled in the database gets its cancel token within one poll; its CLI and
//!   machine processes are stopped.
//! - Every commit by anyone touches `<state>/runs-changed`, which Prompting Time watches.
//! - SIGUSR1 re-executes the daemon, keeping its process ID and so its locks, once no experiment
//!   or chat turn runs: the install flow sends it (`pkill -USR1 -f 'golem-run daemon'`) after
//!   installing a new libexec/golem, so the new build takes over without Prompting Time's Stop and
//!   Start, and it reads the settings again. SIGTERM, SIGINT, or SIGHUP (eevee-os's `signals`)
//!   cancel in-flight experiments, stop the chats' turns and agents, and exit.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eevee_chat::Host;
use eevee_chat::host::{self, Until};
use prompting_time_plugin::RUN_LOCK;
use prompting_time_plugin::run_lock::{self, Taken};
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

/// Set by SIGUSR1: re-execute once nothing runs.
static RESTART: AtomicBool = AtomicBool::new(false);

extern "C" fn on_restart(_: libc::c_int) {
    RESTART.store(true, Ordering::SeqCst);
}

/// SIGTERM, SIGINT, and SIGHUP set eevee-os's stop flag (`signals::stopping`), and SIGUSR1 asks
/// for a restart. Called first, on the main thread, as `signals::catch` needs.
fn catch_signals() {
    eevee_os::signals::catch();
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGUSR1, on_restart as *const () as libc::sighandler_t);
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
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(configuration(format!(
            "another Golem daemon already uses the run database {}; stop it, or point this \
             one at another database with GOLEM_RUN_DB",
            db.display()
        ))),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// An experiment the daemon runs.
struct Flight {
    cancel: Arc<AtomicBool>,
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
    /// eevee-chat's host, which runs every chat, and what stops it.
    host: Flight,
    /// Whether the start's sweep has read its lists of leftover environments; no experiment is
    /// claimed before.
    listed: Arc<AtomicBool>,
}

impl Daemon {
    /// Claims each waiting experiment, oldest first, while fewer than MAX_EXPERIMENTS run, once
    /// the start's sweep has listed leftover environments.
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
    }

    /// Stops eevee-chat's host, which interrupts the chats' turns and stops their agents, and
    /// waits for it, at most until `deadline`.
    fn stop_chats(&self, deadline: Instant) {
        self.host.cancel.store(true, Ordering::SeqCst);
        while !self.host.handle.is_finished() && Instant::now() < deadline {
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
    /// finished flights, and counts them.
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
        let before = self.flights.len();
        self.flights
            .retain(|_, flight| !flight.handle.is_finished());
        before - self.flights.len()
    }
}

/// The experiments earlier daemons claimed go back to the queue. Their chats eevee-chat's host
/// takes back as it starts.
fn recover(experiment_store: &ExperimentStore) {
    experiments::execute::recover(experiment_store);
    experiments::execute::archive_ended(experiment_store);
}

/// Starts eevee-chat's host, which runs every chat until `cancel` is set.
fn start_chats(chats: Arc<ChatStore>) -> Flight {
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let handle = std::thread::spawn(move || {
        let config = Host {
            concurrency: chat::spec::CONCURRENCY,
            ..Host::default()
        };
        // The daemon lock keeps every other daemon off this database, and only the daemon
        // hosts, so the host lock is free: `Hosted::Elsewhere` comes only from a stop that
        // arrived before it was taken, and needs nothing done.
        let hosted = host::run(&*chats, &chat::spec::Golem, &config, Until::Stopped, &stop);
        if let Err(error) = hosted {
            eprintln!("golem daemon: chats stopped: {error}");
        }
    });
    Flight { cancel, handle }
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
/// SIGTERM, SIGINT, and SIGHUP stay blocked across the exec, so one sent meanwhile waits for the
/// new program's handler rather than ending it.
fn reexec() -> Failure {
    use std::os::unix::process::CommandExt;
    let mut args = std::env::args_os();
    let argv0 = args.next().unwrap_or_default();
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(&argv0));
    let _blocked = eevee_os::signals::blocked();
    // Under the spawn lock, so no pipe another thread is making for a child, which on macOS is
    // close-on-exec only a moment after it exists, passes into the new program.
    let _spawning = eevee_os::spawn::lock();
    let error = std::process::Command::new(exe)
        .arg0(argv0)
        .args(args)
        .exec();
    Failure::Other(format!("could not restart: {error}"))
}

/// Runs the daemon until a stop signal; returns its exit code. `settings` start the trace export.
pub fn run(db: &Path, settings: &serde_json::Value) -> Result<i32> {
    catch_signals();
    crate::telemetry::init(settings);
    let state = crate::state::state_dir();
    // bin/golem-run execs the daemon under its own name, which Prompting Time's check matches.
    let _lock = match run_lock::take(&state, RUN_LOCK, "golem-run", |_| Ok(())) {
        Ok(lock) => lock,
        Err(Taken::Held { pid }) => {
            return Err(Failure::Other(format!(
                "process {pid} is already running Golem; see {}/pid",
                state.join(RUN_LOCK).display()
            )));
        }
        Err(Taken::Io(error)) => return Err(error.into()),
    };
    match serve(db)? {
        true => Err(reexec()),
        false => Ok(130),
    }
}

/// Serves until stopped; true when it should re-execute.
fn serve(db: &Path) -> Result<bool> {
    let _db_lock = lock_database(db)?;
    let experiment_store =
        Arc::new(ExperimentStore::open(db).map_err(|e| configuration(e.to_string()))?);
    let chats = Arc::new(ChatStore::open(db).map_err(|e| configuration(e.to_string()))?);
    crate::smol::machine::own_machines_for(db);
    recover(&experiment_store);
    remove_leftover_machines();
    let listed = Arc::new(AtomicBool::new(false));
    remove_leftover_environments(listed.clone());
    let watcher = Connection::open(db)?;
    watcher.busy_timeout(Duration::from_millis(5000))?;
    let mut daemon = Daemon {
        experiments: experiment_store,
        host: start_chats(chats.clone()),
        chats,
        instance: new_instance(),
        flights: HashMap::new(),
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
        if eevee_os::signals::stopping() {
            for flight in daemon.flights.values_mut() {
                flight.cancel.store(true, Ordering::SeqCst);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            daemon.stop_chats(deadline);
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
            && !daemon.chats.busy().unwrap_or(true)
        {
            eprintln!(
                "golem daemon: restarting to run the installed build and read settings again"
            );
            daemon.stop_chats(Instant::now() + Duration::from_secs(5));
            return Ok(true);
        }
        std::thread::sleep(POLL);
    }
}
