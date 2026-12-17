//! Where each kind of experiment call runs, as the execution-providers config
//! (`~/.config/execution-providers/config.toml`, or `$EXECUTION_PROVIDERS_CONFIG`) says:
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
//! Golem uses no snapshots.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use execution_provider::client::Provider;
use execution_provider::config::{Config, ProviderSpec};

use super::plan::{Plan, Step};

/// Golem's table in the config.
const PRODUCT: &str = "golem";
/// How long a provider may take to answer `check` before the start fails.
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);

/// A kind of experiment call, which the config places on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Draft,
    Judge,
    Tool,
}

impl Kind {
    /// The setting naming where calls of this kind run.
    pub fn config_key(self) -> &'static str {
        match self {
            Kind::Draft => "draft_calls",
            Kind::Judge => "judge_calls",
            Kind::Tool => "tool_calls",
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
/// shared with the other kinds naming it, its name in the config, and the image its environments
/// start from.
pub struct Placement {
    pub provider: Arc<Provider>,
    pub name: String,
    pub image: String,
}

/// The placement of each kind of call `plan` uses whose setting names a provider; empty when
/// every call runs locally. The error, for the experiment's failure, names the setting or the
/// provider and its reason.
pub fn placements(plan: &Plan) -> Result<BTreeMap<Kind, Placement>, String> {
    let kinds: BTreeSet<Kind> = plan.steps.iter().map(Kind::of).collect();
    let config = Config::load().map_err(|error| {
        format!(
            "The execution providers config can't be read: {}",
            error.message
        )
    })?;
    // Every setting is checked before any provider starts.
    let mut wanted = Vec::new();
    for kind in kinds {
        let setting = format!("[{PRODUCT}] {}", kind.config_key());
        let Some(spec) = config
            .provider_for(PRODUCT, kind.config_key())
            .map_err(|error| format!("{setting} is unusable: {}", error.message))?
        else {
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
            },
        );
    }
    Ok(placements)
}

/// Whether the config names a provider for `kind`, read without starting it; tool-using steps
/// placed on a provider need no Smol runtime. The error names the unreadable config or setting.
pub fn places(kind: Kind) -> Result<bool, String> {
    let config = Config::load().map_err(|error| {
        format!(
            "The execution providers config can't be read: {}",
            error.message
        )
    })?;
    let setting = format!("[{PRODUCT}] {}", kind.config_key());
    config
        .provider_for(PRODUCT, kind.config_key())
        .map(|spec| spec.is_some())
        .map_err(|error| format!("{setting} is unusable: {}", error.message))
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
