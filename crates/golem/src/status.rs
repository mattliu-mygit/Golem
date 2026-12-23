//! Prompting Time's status format 2: the plugin's row and the providers a recent check found
//! signed out, which Prompting Time lists under Needs you. Golem lists no items; experiments and
//! chats show on its page.

use jiff::Timestamp;
use prompting_time_plugin::status::{Agent, Dot, Status};

use crate::failure::{Failure, Result};
use crate::providers::blockers;

pub fn status(now: Timestamp) -> Result<Status> {
    let found = blockers(now).map_err(Failure::Other)?;
    let (words, dot) = match found.as_slice() {
        [] => ("Idle".to_string(), Dot::Idle),
        [one] => (format!("Idle · {}", one.title), Dot::Error),
        many => (format!("Idle · {} blockers", many.len()), Dot::Error),
    };
    Ok(Status::new(
        Some(Agent { words, dot }),
        found,
        Vec::new(),
        false,
    ))
}
