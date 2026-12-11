//! Prompting Time's status format 2: the plugin's row and the providers a recent check found
//! signed out, which Prompting Time lists under Needs you. Golem lists no items; experiments and
//! chats show on its page.

use jiff::Timestamp;
use serde_json::{Value, json};

use crate::failure::{Failure, Result};
use crate::providers::blockers;

pub fn status(now: Timestamp) -> Result<Value> {
    let found = blockers(now).map_err(Failure::Other)?;
    let (words, dot) = match found.as_slice() {
        [] => ("Idle".to_string(), "idle"),
        [one] => (
            format!("Idle · {}", one["title"].as_str().unwrap_or_default()),
            "error",
        ),
        many => (format!("Idle · {} blockers", many.len()), "error"),
    };
    Ok(json!({
        "format": 2,
        "agent": {"words": words, "dot": dot},
        "blockers": found,
        "items": [],
        "truncated": false,
    }))
}
