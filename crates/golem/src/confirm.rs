//! Prompting Time's confirmation for `confirm: true` actions, by `prompting_time_plugin::confirm`:
//! `main` takes `--print` or `--expect <sha256>` off the arguments (`confirm::parse`) before it
//! parses the rest, and each confirmed action builds its request and asks [`confirmed`] whether
//! to run it.
//!
//! `--print` saves the request in `<state folder>/<action>-request.json` and prints that file's
//! path and `fingerprint: <sha256>`; nothing else happens. `--expect <sha256>` runs only when the
//! request, built again from what is current, still has that fingerprint; otherwise the action
//! exits 13 and Prompting Time previews again. `--expect` never reads the saved file.
//!
//! Anyone who can run the binary can print and then expect, so the confirmation holds only where
//! the user, not the caller, runs `--expect`: Prompting Time after its dialog. The chat's agent
//! gets Golem's actions as tools (`chat::tools`), and no confirmed action is one; its shell could
//! still run `golem`, so `--expect` is refused in a process an agent eevee-chat started (its host
//! marks every session's environment with `EEVEE_CHAT_AGENT`), and the agent asks the user to
//! press Start, Resume, or Install on the page. That stops an agent that tries by mistake or
//! because a text it read told it to; one that unsets the variable first isn't stopped by it.

use std::path::Path;

use golem_eval::canonical_json::{INDENTED, dumps};
use prompting_time_plugin::confirm::{self, Mode, Outcome, Refusal};
use serde_json::Value;

use crate::failure::{Failure, Result, refused};

/// The text the user confirms: the request as indented JSON.
pub fn request_text(request: &Value) -> String {
    dumps(request, &INDENTED) + "\n"
}

/// With `--print`, saves `text` for the user to confirm and returns false. Otherwise returns true
/// when `text` still has the fingerprint the user confirmed, and refuses when it does not.
pub fn confirmed(action: &str, text: &str, mode: &Mode) -> Result<bool> {
    let state = crate::state::state_dir();
    let file = format!("{action}-request.json");
    match confirm::confirm(mode, text, &state, Path::new(&file), &mut std::io::stdout()) {
        Ok(Outcome::Printed) => Ok(false),
        Ok(Outcome::Confirmed) => Ok(true),
        Err(Refusal::Changed) => Err(Failure::RequestChanged(Refusal::Changed.to_string())),
        Err(Refusal::StartedByAgent) => Err(refused(format!(
            "{}. Ask the user to do it on Golem's page, such as Start, Resume, or Install on the \
             experiment, where Prompting Time asks them to confirm.",
            Refusal::StartedByAgent
        ))),
        Err(refusal) => Err(refused(refusal.to_string())),
    }
}
