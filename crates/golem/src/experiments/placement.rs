//! Where each kind of experiment call runs, as the eevee config
//! (`~/.config/eevee/config.toml`, or `$EEVEE_CONFIG`) says:
//!
//! ```toml
//! [golem]
//! draft_calls = "coreweave"   # draft steps
//! judge_calls = "local"       # the judge step and custom steps
//! tool_calls = "coreweave"    # steps with "tools": true
//! calls_image = "registry.example/golem-calls:1"   # draft and judge calls' environments
//! tools_image = "registry.example/golem-tools:1"   # tool-using calls' environments
//! ```
//!
//! A kind with no setting, or set to `local`, runs on the Mac as it always has. An experiment's
//! start checks every kind its plan uses that names a provider: the image setting it needs, then
//! the provider, started once however many kinds name it, which must offer a network allowlist,
//! and stdin for draft and judge calls, and pass its `check`. Any problem fails the start; Golem
//! never falls back to running a call locally. Each call creates its environment from the image;
//! Golem uses no snapshots. A draft or judge call runs there through eevee
//! ([`Placement::for_calls`]), which signs its CLI in from the provider's secret and deletes the
//! environment when the call ends; the call's timeout covers creating the environment, the login,
//! and putting its files as well as the CLI's run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use eevee::spec::ProviderPlacement;
use eevee_sandbox::client::Provider;
use eevee_sandbox::config::{Config, ProviderSpec};
use golem_eval::judges::cli::OnProvider;

use super::plan::{Plan, Step};

/// Golem's table in the config.
const PRODUCT: &str = "golem";
/// How long a provider may take to answer `check` before the start fails.
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);

/// What one draft or judge call's environment may use.
const CALL_CPU: &str = "1";
const CALL_MEMORY: &str = "2Gi";

/// A kind of experiment call, which the config places on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Draft,
    Judge,
    Tool,
}

impl Kind {
    /// Every kind, in the order estimates name them.
    pub const ALL: [Kind; 3] = [Kind::Draft, Kind::Judge, Kind::Tool];

    /// The kind's calls, as an estimate names them.
    pub fn plural(self) -> &'static str {
        match self {
            Kind::Draft => "drafts",
            Kind::Judge => "judges",
            Kind::Tool => "tool-using calls",
        }
    }

    /// The setting naming where calls of this kind run.
    pub fn config_key(self) -> &'static str {
        match self {
            Kind::Draft => "draft_calls",
            Kind::Judge => "judge_calls",
            Kind::Tool => "tool_calls",
        }
    }

    /// The kind's name in its environments' `kind` label.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Draft => "draft",
            Kind::Judge => "judge",
            Kind::Tool => "tool",
        }
    }

    /// The setting naming the image this kind's environments start from.
    fn image_key(self) -> &'static str {
        match self {
            Kind::Draft | Kind::Judge => "calls_image",
            Kind::Tool => "tools_image",
        }
    }

    /// The kind of `step`'s calls: a step with tools runs tool-using calls; otherwise a draft
    /// step drafts, and the judge step and custom steps, which score what earlier steps
    /// answered, judge.
    pub fn of(step: &Step) -> Kind {
        if step.tools {
            Kind::Tool
        } else if step.kind == "draft" {
            Kind::Draft
        } else {
            Kind::Judge
        }
    }
}

/// Where one kind of call runs when the config names a provider for it: the running provider,
/// shared with the other kinds naming it, its name in the config, the image its environments
/// start from, and this install's owner id ([`provider_owner`]) for their `owner` label.
pub struct Placement {
    pub provider: Arc<Provider>,
    pub name: String,
    pub image: String,
    pub owner: String,
}

/// The file in Golem's state folder holding this install's provider owner id.
const OWNER_FILE: &str = "provider-owner";

/// This install's owner id, the `owner` label of every provider environment it makes and the
/// one label its daemon's start sweeps by: 16 random hex digits made once and kept in
/// `<state>/provider-owner`. Random rather than derived from a path, so two Macs with the same
/// username and run database path sharing a provider account never sweep each other's
/// environments. The error names the file and why it can't be read or made.
pub fn provider_owner() -> Result<String, String> {
    static OWNER: OnceLock<String> = OnceLock::new();
    if let Some(owner) = OWNER.get() {
        return Ok(owner.clone());
    }
    let owner = owner_in(&crate::state::state_dir())?;
    Ok(OWNER.get_or_init(|| owner).clone())
}

/// The owner id kept in `state`, made on first use: the new id is written whole to a temporary
/// file and then linked into place, which fails if another process got there first, so every
/// process sees the same id and never a partly written one.
fn owner_in(state: &Path) -> Result<String, String> {
    let path = state.join(OWNER_FILE);
    let failed = |error: std::io::Error| {
        format!(
            "Golem's provider owner id {} can't be read or made: {error}",
            path.display()
        )
    };
    let read = || -> Result<String, String> {
        let text = std::fs::read_to_string(&path).map_err(failed)?;
        let owner = text.trim();
        if owner.len() == 16
            && owner
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            Ok(owner.to_string())
        } else {
            Err(format!(
                "Golem's provider owner id {} isn't 16 hex digits; delete it to make a new one",
                path.display()
            ))
        }
    };
    if path.exists() {
        return read();
    }
    std::fs::create_dir_all(state).map_err(failed)?;
    let mut bytes = [0u8; 8];
    crate::db::getrandom(&mut bytes);
    let owner = hex::encode(bytes);
    let new = tempfile::NamedTempFile::new_in(state).map_err(failed)?;
    std::fs::write(new.path(), format!("{owner}\n")).map_err(failed)?;
    match std::fs::hard_link(new.path(), &path) {
        Ok(()) => Ok(owner),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read(),
        Err(error) => Err(failed(error)),
    }
}

impl Placement {
    /// The labels every environment of `experiment`'s `kind` of call carries: this install's
    /// owner id, the product, the experiment, the kind, and the config's job name for it.
    pub fn labels(&self, experiment: &str, kind: Kind) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("owner".into(), self.owner.clone()),
            ("product".into(), "golem".into()),
            ("experiment".into(), experiment.to_string()),
            ("kind".into(), kind.name().to_string()),
            ("job".into(), kind.config_key().to_string()),
        ])
    }

    /// Where `experiment`'s draft or judge calls of `kind` run here, as eevee places them: in an
    /// environment of their own made from the image, labeled, with a call's resources; eevee
    /// limits it to the CLI's hosts (and for Devin the servers the stored login names).
    pub fn for_calls(&self, experiment: &str, kind: Kind) -> OnProvider {
        OnProvider {
            name: self.name.clone(),
            placement: ProviderPlacement {
                provider: self.provider.clone(),
                image: self.image.clone(),
                labels: self.labels(experiment, kind),
                cpu: CALL_CPU.into(),
                memory: CALL_MEMORY.into(),
                read_only: Vec::new(),
                mounts: Vec::new(),
                outputs: Vec::new(),
            },
        }
    }
}

/// The placement of each kind of call `plan` uses whose setting names a provider; empty when
/// every call runs locally. The error, for the experiment's failure, names the setting or the
/// provider and its reason.
pub fn placements(plan: &Plan) -> Result<BTreeMap<Kind, Placement>, String> {
    let kinds: BTreeSet<Kind> = plan.steps.iter().map(Kind::of).collect();
    let config = Config::load()
        .map_err(|error| format!("The eevee config can't be read: {}", error.message))?;
    // Every setting is checked before any provider starts.
    let mut wanted = Vec::new();
    for kind in kinds {
        let setting = format!("[{PRODUCT}] {}", kind.config_key());
        let Some(spec) = provider_for(&config, kind)? else {
            continue;
        };
        let image_setting = format!("[{PRODUCT}] {}", kind.image_key());
        let image = config
            .setting(PRODUCT, kind.image_key())
            .map_err(|error| format!("{image_setting} is unusable: {}", error.message))?
            .filter(|image| !image.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "{setting} names provider {}, whose environments need an image: set \
                     {image_setting} in {} to a registry reference",
                    spec.name,
                    config.path().display()
                )
            })?;
        wanted.push((kind, spec, image));
    }
    // Draft and judge calls send Claude's, Codex's, and Cursor's prompt on stdin.
    let reads_stdin: BTreeSet<&str> = wanted
        .iter()
        .filter(|(kind, ..)| matches!(kind, Kind::Draft | Kind::Judge))
        .map(|(_, spec, _)| spec.name.as_str())
        .collect();
    let owner = if wanted.is_empty() {
        String::new()
    } else {
        provider_owner()?
    };
    let mut started: BTreeMap<String, Arc<Provider>> = BTreeMap::new();
    let mut placements = BTreeMap::new();
    for (kind, spec, image) in &wanted {
        let (kind, spec, image) = (*kind, spec, image.clone());
        let provider = match started.get(&spec.name) {
            Some(provider) => provider.clone(),
            None => {
                let provider = Arc::new(start(spec, reads_stdin.contains(spec.name.as_str()))?);
                started.insert(spec.name.clone(), provider.clone());
                provider
            }
        };
        placements.insert(
            kind,
            Placement {
                provider,
                name: spec.name.clone(),
                image,
                owner: owner.clone(),
            },
        );
    }
    Ok(placements)
}

/// Whether the config names a provider for `kind`, read without starting it; tool-using steps
/// placed on a provider need no Smol runtime. The error names the unreadable config or setting.
pub fn places(kind: Kind) -> Result<bool, String> {
    let config = Config::load()
        .map_err(|error| format!("The eevee config can't be read: {}", error.message))?;
    Ok(provider_for(&config, kind)?.is_some())
}

/// Where each kind of call `plan` uses runs, read without starting a provider: the name of the
/// provider the config names for it, or `None` on this Mac. The error names the unreadable config
/// or setting.
pub fn where_kinds_run(plan: &Plan) -> Result<BTreeMap<Kind, Option<String>>, String> {
    let config = Config::load()
        .map_err(|error| format!("The eevee config can't be read: {}", error.message))?;
    plan.steps
        .iter()
        .map(Kind::of)
        .collect::<BTreeSet<Kind>>()
        .into_iter()
        .map(|kind| Ok((kind, provider_for(&config, kind)?.map(|spec| spec.name))))
        .collect()
}

/// Every provider the config names for any kind of Golem call, each once, read without starting
/// it: the providers whose environments the daemon's start sweeps; and the problem with each
/// kind's setting that can't be used, or with the config, which the sweep logs and skips.
pub fn golem_providers() -> (Vec<ProviderSpec>, Vec<String>) {
    let config = match Config::load() {
        Ok(config) => config,
        Err(error) => {
            return (
                Vec::new(),
                vec![format!("The eevee config can't be read: {}", error.message)],
            );
        }
    };
    let (mut providers, mut problems) = (Vec::<ProviderSpec>::new(), Vec::new());
    for kind in Kind::ALL {
        match provider_for(&config, kind) {
            Ok(Some(spec)) if !providers.iter().any(|known| known.name == spec.name) => {
                providers.push(spec)
            }
            Ok(_) => {}
            Err(problem) => problems.push(problem),
        }
    }
    (providers, problems)
}

/// The provider `config` names for `kind`, or `None` when its calls run on this Mac.
fn provider_for(config: &Config, kind: Kind) -> Result<Option<ProviderSpec>, String> {
    config
        .provider_for(PRODUCT, kind.config_key())
        .map_err(|error| {
            format!(
                "[{PRODUCT}] {} is unusable: {}",
                kind.config_key(),
                error.message
            )
        })
}

/// Starts the provider `spec` names and checks it can run Golem's calls: a network
/// allowlist for every kind, and stdin when draft or judge calls run there (`stdin`).
fn start(spec: &ProviderSpec, stdin: bool) -> Result<Provider, String> {
    let name = &spec.name;
    let provider = Provider::spawn(&spec.command, &spec.options, &[])
        .map_err(|error| format!("Provider {name} didn't start: {error}"))?;
    let capabilities = provider.capabilities();
    let lacking: Vec<&str> = [
        ("network_allowlist", capabilities.network_allowlist),
        ("stdin", capabilities.stdin || !stdin),
    ]
    .into_iter()
    .filter(|(_, offered)| !offered)
    .map(|(capability, _)| capability)
    .collect();
    if !lacking.is_empty() {
        return Err(format!(
            "Provider {name} can't run Golem's calls: it lacks {}",
            lacking.join(" and ")
        ));
    }
    provider
        .check_within(check_timeout())
        .map_err(|error| format!("Provider {name} failed its check: {error}"))?;
    Ok(provider)
}

/// How long a provider may take to answer `check`: a minute, or what black-box tests name in
/// `GOLEM_TEST_PROVIDER_CHECK_TIMEOUT`, in seconds.
fn check_timeout() -> Duration {
    std::env::var("GOLEM_TEST_PROVIDER_CHECK_TIMEOUT")
        .ok()
        .and_then(|text| text.parse::<f64>().ok())
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .unwrap_or(CHECK_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owner_id_is_made_once_and_every_racing_process_reads_the_same_one() {
        let state = tempfile::tempdir().unwrap();
        let folder = state.path().join("golem");
        let owners: Vec<String> = std::thread::scope(|scope| {
            let racers: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| owner_in(&folder).unwrap()))
                .collect();
            racers.into_iter().map(|r| r.join().unwrap()).collect()
        });
        assert!(owners.iter().all(|owner| *owner == owners[0]), "{owners:?}");
        assert_eq!(owners[0].len(), 16);
        assert!(owners[0].bytes().all(|b| b.is_ascii_hexdigit()));
        // The id fits a label beside its key.
        assert!(eevee_sandbox::types::label_problem("owner", &owners[0]).is_none());
        assert_eq!(owner_in(&folder).unwrap(), owners[0]);
        // Only the id file is left: the temporary files are gone.
        let names: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().collect();
        assert_eq!(names.len(), 1);
        // A damaged file is named, never replaced.
        std::fs::write(folder.join(OWNER_FILE), "not hex").unwrap();
        let error = owner_in(&folder).unwrap_err();
        assert!(error.contains("isn't 16 hex digits"), "{error}");
    }
}
