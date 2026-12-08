//! `skill-install`: writes the `SKILL.md` an experiment's arm was tested with into
//! `~/.claude/skills/<name>/`, after copying that skill's current folder to
//! `~/.claude/skill-backups/<YYYY-MM-DD>-before-<label>/<name>/`. An existing backup is never
//! overwritten. Only `SKILL.md` is written, since that is the file the experiment pinned and
//! tested; other files in the skill's folder stay as they are.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{Value, json};

use super::actions::{experiment, open};
use super::plan::ID;
use crate::confirm;
use crate::failure::{Result, refused};

/// Copies the folder `from` to the new folder `to`, keeping symbolic links as links.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(entry.path())?, &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

pub fn install(
    path: &Path,
    id: &str,
    arm: &str,
    name: &str,
    label: &str,
    flags: &confirm::Flags,
) -> Result<Option<Value>> {
    for (flag, value) in [("--name", name), ("--label", label)] {
        if !ID.is_match(value) {
            return Err(refused(format!(
                "{flag} {value:?} must be 1 to 128 letters, digits, _, ., or -, starting with a \
                 letter or digit."
            )));
        }
    }
    let store = open(path)?;
    let found = experiment(&store, id)?;
    if found.status != "done" {
        return Err(refused(format!(
            "Experiment {id} is {}; only a finished experiment's arm installs.",
            found.status
        )));
    }
    let Some(text) = found
        .pinned_plan
        .as_ref()
        .and_then(|pinned| pinned["skills"][arm].as_str())
    else {
        return Err(refused(format!(
            "Experiment {id} has no arm {arm} with a skill."
        )));
    };
    let comparison = found
        .result
        .as_ref()
        .map_or(Value::Null, |result| result["comparison"].clone());
    let accepted = comparison["arms"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|diff| diff["arm"] == json!(arm) && diff["accepted"] == json!(true));
    let claude = crate::state::home().join(".claude");
    let skill_dir = claude.join("skills").join(name);
    let skill_file = skill_dir.join("SKILL.md");
    let date = monopole_ces::time::DateTime::now().utc_date();
    let backup = claude
        .join("skill-backups")
        .join(format!("{date}-before-{label}"))
        .join(name);
    let had_folder = skill_dir.is_dir();
    if had_folder && backup.exists() {
        return Err(refused(format!(
            "{} already exists; choose another --label.",
            backup.display()
        )));
    }
    let backup = had_folder.then(|| backup.display().to_string());
    let request = json!({
        "action": "skill-install",
        "experiment_id": id,
        "arm": arm,
        "accepted": accepted,
        "verdict": comparison["verdict"],
        "writes": skill_file.display().to_string(),
        "backup": backup,
        "current": std::fs::read_to_string(&skill_file).ok(),
        "new": text,
    });
    let text_request = confirm::request_text("skill-install", vec![request]);
    let what = format!("install {arm} from {id} as {name}");
    if !confirm::confirmed("skill-install", &text_request, flags, &what)? {
        return Ok(None);
    }
    if let Some(backup) = &backup {
        copy_dir(&skill_dir, Path::new(backup))?;
    }
    std::fs::create_dir_all(&skill_dir)?;
    crate::state::write_atomic(&skill_file, text)?;
    std::fs::set_permissions(&skill_file, std::fs::Permissions::from_mode(0o644))?;
    let dir = skill_dir.display();
    let undo = match &backup {
        Some(backup) => format!("rm -rf '{dir}' && cp -R '{backup}' '{dir}'"),
        None => format!("rm -rf '{dir}'"),
    };
    Ok(Some(json!({
        "format": 1,
        "experiment_id": id,
        "arm": arm,
        "skill": skill_file.display().to_string(),
        "backup": backup,
        "undo": undo,
    })))
}
