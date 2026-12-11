//! Local Smol Machines for experiment steps that use tools (`experiments::vm`): the Smol CLI and
//! its machines (`machine`), the runtime document that names their image (`runtime`), the tar
//! archives that carry a call's files in and out (`tar`), and host commands with a deadline
//! (`process`).

pub mod machine;
pub mod process;
pub mod runtime;
pub mod tar;

/// How a machine step ended other than with its result.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The experiment was cancelled.
    Cancelled,
    /// Anything else, with a safe message.
    Error(String),
}

impl From<String> for Failure {
    fn from(text: String) -> Failure {
        Failure::Error(text)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Cancelled => f.write_str("cancelled"),
            Failure::Error(text) => f.write_str(text),
        }
    }
}

/// One line of at most 500 characters.
pub fn safe_error(text: &str) -> String {
    process::excerpt(text)
}
