//! The library half of Golem: Python-identical canonical JSON, the local CLI clients that make
//! experiment steps' model calls (`judges`), token counting for cost estimates, and the paired
//! statistics that compare an experiment's arms (`hillclimb`).

pub mod canonical_json;
pub mod hillclimb;
pub mod judges;
mod py;
pub mod tokens;
