//! Prompting Time's confirmation convention for `confirm: true` actions (`plugin/confirm.py`).
//!
//! `--print` saves the request in `<state folder>/<action>-request.json`, names that file, and
//! prints `fingerprint: <sha256>` on its last line; nothing else happens. `--expect <sha256>` runs
//! only when the request, built again from what is current, still has that fingerprint; otherwise
//! the action exits 13 and Prompting Time previews again. `--expect` never reads the saved file.
//!
//! Anyone who can run the binary can print and then expect, so the confirmation holds only where
//! the user, not the caller, runs `--expect`: Prompting Time after its dialog. The chat's agent
//! gets Golem's actions as tools (`chat::tools`), and no confirmed action is one; its shell could
//! still run `golem`, so `--expect` is refused in a process the chat's agent started
//! (`eevee_chat::started_by_agent`, which eevee-chat's host marks in every session's
//! environment), and the agent asks the user to press Start, Resume, or Install on the page. That
//! stops an agent that tries by mistake or because a text it read told it to; one that unsets the
//! variable first isn't stopped by it.

use golem_eval::canonical_json::{INDENTED, dumps};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::failure::{Failure, Result, refused};
use crate::state::{state_dir, write_atomic};

/// Prompting Time shows a confirmation from a request file of at most 1 MiB; this leaves room.
const REQUEST_LIMIT_BYTES: usize = 1_000_000;

/// `--print` or `--expect <fingerprint>`, one of which Prompting Time always passes.
#[derive(clap::Args, Debug)]
#[group(required = true, multiple = false)]
pub struct Flags {
    #[arg(long = "print")]
    pub print_only: bool,
    #[arg(long, value_name = "FINGERPRINT")]
    pub expect: Option<String>,
}

pub fn fingerprint(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// The text the user confirms: the request as indented JSON.
pub fn request_text(request: &Value) -> String {
    dumps(request, &INDENTED) + "\n"
}

/// Python's `f"{size:,}"`.
fn thousands(size: usize) -> String {
    let digits = size.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// With `--print`, saves `text` for the user to confirm and returns false. Otherwise returns true
/// when `text` still has the fingerprint the user confirmed, and refuses when it does not.
pub fn confirmed(action: &str, text: &str, flags: &Flags, what: &str) -> Result<bool> {
    let size = text.len();
    if size > REQUEST_LIMIT_BYTES {
        return Err(refused(format!(
            "The request to {what} is {} bytes, more than the 1 MiB Prompting Time shows in a \
             confirmation. Nothing ran.",
            thousands(size)
        )));
    }
    let request_file = state_dir().join(format!("{action}-request.json"));
    if flags.print_only {
        write_atomic(&request_file, text)?;
        println!(
            "Saved the request to {what} in {}; nothing ran yet.",
            request_file.display()
        );
        println!("fingerprint: {}", fingerprint(text));
        return Ok(false);
    }
    if eevee_chat::started_by_agent() {
        return Err(refused(format!(
            "The chat's agent can't confirm the request to {what}: ask the user to do it on \
             Golem's page, such as Start, Resume, or Install on the experiment, where Prompting \
             Time asks them to confirm. Nothing ran."
        )));
    }
    if flags.expect.as_deref() != Some(fingerprint(text).as_str()) {
        return Err(Failure::RequestChanged(format!(
            "The request to {what} changed after you confirmed; nothing ran."
        )));
    }
    let _ = std::fs::remove_file(&request_file);
    Ok(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn thousands_groups_digits_as_python() {
        assert_eq!(super::thousands(1_000_001), "1,000,001");
        assert_eq!(super::thousands(999), "999");
    }
}
