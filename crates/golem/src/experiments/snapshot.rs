//! The copy of each arm's skill folder an experiment takes when the daemon pins its plan, in
//! `<state>/experiments/<id>/pinned-skills/<arm>/`. Tool-using draft calls share that copy, so
//! an edit to the arm's own folder during the experiment, or before a resume, never reaches
//! them, and the result names each copy by its digest.

use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::plan::Plan;

const FOLDER: &str = "pinned-skills";

/// Each arm's copy's digest, by arm ID; arms without a skill have none.
pub type Snapshots = BTreeMap<String, String>;

/// Where experiment `id` keeps its copy of `arm`'s skill folder.
pub fn dir(id: &str, arm: &str) -> PathBuf {
    super::actions::folder(id).join(FOLDER).join(arm)
}

/// Copies each arm's skill folder into the experiment's `pinned-skills/`, first removing what a
/// start the daemon didn't finish left there, and returns each copy's digest.
pub fn take(id: &str, plan: &Plan) -> Result<Snapshots, String> {
    let root = super::actions::folder(id).join(FOLDER);
    if root.exists() {
        std::fs::remove_dir_all(&root)
            .map_err(|error| format!("{} could not be cleared: {error}", root.display()))?;
    }
    let mut snapshots = Snapshots::new();
    for arm in &plan.arms {
        let Some(from) = &arm.skill_dir else {
            continue;
        };
        let to = dir(id, &arm.id);
        let digest = copy_dir(&crate::state::expand_user(from), &to)
            .and_then(|()| digest(&to))
            .map_err(|error| {
                format!(
                    "arm {}'s skill folder {from} could not be copied: {error}",
                    arm.id
                )
            })?;
        snapshots.insert(arm.id.clone(), digest);
    }
    Ok(snapshots)
}

/// Copies the folder `from` to the new folder `to`, keeping symbolic links as links.
pub(super) fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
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

/// The hex SHA-256 of a folder's tree: every entry under it in path order, each as its kind,
/// its path under the folder, and a file's bytes or a link's target, the last two
/// length-prefixed so no two trees hash the same bytes.
pub fn digest(dir: &Path) -> std::io::Result<String> {
    let mut entries = Vec::new();
    walk(dir, Path::new(""), &mut entries)?;
    entries.sort();
    let mut hash = Sha256::new();
    for (relative, kind, body) in entries {
        hash.update([kind]);
        for part in [relative.as_os_str().as_bytes(), &body] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
    }
    Ok(hex::encode(hash.finalize()))
}

/// Each entry under `dir/relative`: its path under `dir`, `d`, `l`, or `f`, and its body.
fn walk(
    dir: &Path,
    relative: &Path,
    entries: &mut Vec<(PathBuf, u8, Vec<u8>)>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir.join(relative))? {
        let entry = entry?;
        let path = relative.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(dir, &path, entries)?;
            entries.push((path, b'd', Vec::new()));
        } else if kind.is_symlink() {
            let target = std::fs::read_link(entry.path())?;
            entries.push((path, b'l', target.as_os_str().as_bytes().to_vec()));
        } else {
            entries.push((path, b'f', std::fs::read(entry.path())?));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("references")).unwrap();
        std::fs::write(dir.path().join("SKILL.md"), "Label it.\n").unwrap();
        std::fs::write(dir.path().join("references/example.md"), "An example.\n").unwrap();
        std::os::unix::fs::symlink("references/example.md", dir.path().join("example")).unwrap();
        dir
    }

    #[test]
    fn a_copy_keeps_every_file_and_link_and_hashes_as_its_source_does() {
        let from = skill();
        let to = tempfile::tempdir().unwrap();
        let copy = to.path().join("labeled");
        copy_dir(from.path(), &copy).unwrap();
        assert_eq!(
            std::fs::read_to_string(copy.join("references/example.md")).unwrap(),
            "An example.\n"
        );
        assert_eq!(
            std::fs::read_link(copy.join("example")).unwrap(),
            Path::new("references/example.md")
        );
        assert_eq!(digest(&copy).unwrap(), digest(from.path()).unwrap());
        assert_eq!(digest(&copy).unwrap().len(), 64);
    }

    #[test]
    fn the_digest_changes_with_a_files_text_a_new_file_or_a_links_target() {
        let dir = skill();
        let before = digest(dir.path()).unwrap();
        let changes: [&dyn Fn(&Path); 3] = [
            &|dir| std::fs::write(dir.join("references/example.md"), "Another.\n").unwrap(),
            &|dir| std::fs::write(dir.join("notes.md"), "").unwrap(),
            &|dir| {
                std::fs::remove_file(dir.join("example")).unwrap();
                std::os::unix::fs::symlink("SKILL.md", dir.join("example")).unwrap();
            },
        ];
        for change in changes {
            let dir = skill();
            change(dir.path());
            assert_ne!(digest(dir.path()).unwrap(), before);
        }
    }
}
