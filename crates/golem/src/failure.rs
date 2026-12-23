//! How an action fails, and the exit code Prompting Time sees: the same codes and stderr text the
//! Python actions gave (`plugin/commands.py` `run_plugin_action`).

use std::fmt;

#[derive(Debug)]
pub enum Failure {
    /// The action did nothing, for the reason given (Python's `Refused`): exit 1.
    Refused(String),
    /// A confirmed request changed after the user confirmed it: exit 13
    /// (`prompting_time_plugin::confirm::CHANGED_EXIT`), so Prompting Time previews it again.
    RequestChanged(String),
    /// Missing or invalid settings (`ConfigurationError`): exit 2.
    Configuration(String),
    /// Anything else: exit 1.
    Other(String),
    /// An experiment's plan write or start lost the compare-and-swap on the plan revision: exit
    /// 10, so the page reads the experiment again and asks again.
    RevisionConflict(String),
    /// A command that printed its own outcome and exits with this code.
    Silent(i32),
}

pub type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    pub fn exit_code(&self) -> i32 {
        match self {
            Failure::Refused(_) | Failure::Other(_) => 1,
            Failure::RequestChanged(_) => prompting_time_plugin::confirm::CHANGED_EXIT,
            Failure::RevisionConflict(_) => 10,
            Failure::Configuration(_) => 2,
            Failure::Silent(code) => *code,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Refused(text)
            | Failure::RequestChanged(text)
            | Failure::RevisionConflict(text) => f.write_str(text),
            Failure::Configuration(text) => write!(f, "Configuration error: {text}"),
            Failure::Other(text) => write!(f, "Error: {text}"),
            Failure::Silent(_) => Ok(()),
        }
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        Failure::Other(error.to_string())
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Failure::Other(error.to_string())
    }
}

pub fn refused(text: impl Into<String>) -> Failure {
    Failure::Refused(text.into())
}

pub fn configuration(text: impl Into<String>) -> Failure {
    Failure::Configuration(text.into())
}
