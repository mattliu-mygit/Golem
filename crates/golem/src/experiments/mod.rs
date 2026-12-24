//! Skill hill-climb experiments: a saved JSON plan (`plan`) over a dataset folder an agent
//! wrote (`dataset`), kept in the run database (`store`), which the daemon runs as item × arm
//! model calls, a pilot first, then blind side-by-side judging (`execute`, `prompts`). A step
//! with `"tools": true` runs each call in its own Smol machine (`vm`); a draft step's machine
//! shares the copy of the arm's skill folder the experiment took when it started (`snapshot`).
//! Agents and the page drive experiments through plugin actions (`actions`), which show what an
//! experiment may cost and what its calls spent (`cost`), and install a winning arm's skill with
//! a backup (`install`). A result ranks the arms, or the steps that score them, as the plan's
//! `compare` block says (`compare`), and carries Ditto chart views built from that ranking or
//! attached by an agent (`views`). An ended experiment is packed with its draft transcripts into
//! one archive (`archive`). The eevee config says whether each kind of call runs on
//! the Mac or on a provider (`placement`); draft and judge calls placed on a provider run there
//! through eevee, and so do tool-using calls, each in an environment of their own instead of a
//! Smol machine (`vm::Sandbox::from_placement`).

use std::collections::BTreeMap;

use serde_json::Value;

pub mod actions;
pub mod answers;
pub mod archive;
pub mod compare;
pub mod cost;
pub mod dataset;
pub mod execute;
pub mod install;
pub mod placement;
pub mod plan;
pub mod prompts;
pub mod snapshot;
pub mod store;
pub mod views;
pub mod vm;

use dataset::Dataset;
use plan::{Plan, Problem};

/// A plan that passed every check, with the dataset and skills it reads.
pub struct Checked {
    pub plan: Plan,
    pub dataset: Dataset,
    pub skills: BTreeMap<String, Option<String>>,
}

/// Checks a saved plan and the folders it names; every problem found, or what it reads.
pub fn check(value: &Value) -> Result<Checked, Vec<Problem>> {
    check_placed(value, None)
}

/// `check`, given whether the plan's tool-using calls run on a provider (`tools_placed`), as a
/// run's placements say; `None` reads the eevee config for it, for every plan, since an
/// experiment's start reads it for every plan too: a config that can't be read, or a setting of
/// a kind of call the plan uses that the start would refuse, such as a provider with no image, is
/// a problem before the user confirms the start.
pub fn check_placed(value: &Value, tools_placed: Option<bool>) -> Result<Checked, Vec<Problem>> {
    let plan = Plan::parse(value).map_err(|found| vec![found])?;
    let mut problems = plan.check();
    let placed = match tools_placed {
        Some(placed) => Ok(placed),
        None => placement::where_kinds_run(&plan)
            .map(|kinds| matches!(kinds.get(&placement::Kind::Tool), Some(Some(_)))),
    };
    match placed {
        // Tool-using calls on a provider don't use the Smol runtime, and a plan without them
        // doesn't either, so neither reads the runtime document.
        Ok(true) => {}
        Ok(false) if !plan.steps.iter().any(|step| step.tools) => {}
        Ok(false) => problems.extend(vm::check_runtime(&plan, vm::configured_runtime().as_ref())),
        Err(error) => problems.push(plan::problem("invalid_eevee_config", error)),
    }
    let skills = plan.read_skills();
    let dataset = dataset::load(&plan);
    if let Err(found) = &skills {
        problems.extend(found.iter().cloned());
    }
    if let Err(found) = &dataset {
        problems.extend(found.iter().cloned());
    }
    match (skills, dataset) {
        (Ok(skills), Ok(dataset)) if problems.is_empty() => Ok(Checked {
            plan,
            dataset,
            skills,
        }),
        _ => Err(problems),
    }
}
