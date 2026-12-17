//! Agent transcripts in ATIF v1.7 (Harbor's Agent Trajectory Interchange Format), the format
//! Devin's `--export` writes and trajectory viewers show as a chat. eevee builds them from a
//! run's events the same way for every CLI (`eevee::atif`, whose goldens are the trajectories
//! Golem's own per-CLI converters gave); Devin's is its export, kept as written.

pub use eevee::atif::*;
