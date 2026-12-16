//! The archive of an ended experiment, `<state>/archives/<id>.tar.xz`: its run database rows
//! (`experiment.json`, `calls.jsonl`, `events.jsonl`), its folder's `skills/`, `pinned-skills/`,
//! `views.json`, and `transcripts/`, and a copy of the dataset the plan names (`dataset/`),
//! which may sit outside the folder and change later. A written archive replaces the loose
//! transcripts; one archived again after a resume keeps the earlier archive's transcripts.
//!
//! The files are copied into a staging folder and packed by the system `tar` with xz, which
//! measured about 50 times smaller than the files on experiment data, where the same diff and
//! tool definitions repeat across transcripts; gzip's 32 KB window reached about 4 times.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use super::store::{EVENT_LIMIT, ExperimentStore};

/// macOS's bsdtar, which writes and reads xz; releases are macOS only (`scripts/build-release`).
const TAR: &str = "/usr/bin/tar";
const FOLDER_PARTS: [&str; 4] = ["skills", "pinned-skills", "views.json", "transcripts"];

/// The parts of a dataset folder every run reads, whichever links lead to them (dataset::load).
const DATASET_READ: [&str; 3] = ["split.json", "items", "answers"];

/// A written archive and its size.
pub struct Archived {
    pub path: PathBuf,
    pub bytes: u64,
}

/// Packs the ended experiment `id` into `<state>/archives/<id>.tar.xz` and removes its loose
/// transcripts. On error nothing is removed, and an earlier archive stays as it was.
pub fn write(store: &ExperimentStore, state: &Path, id: &str) -> Result<Archived, String> {
    let archives = state.join("archives");
    let stage = archives.join(format!(".staging-{id}"));
    let path = archives.join(format!("{id}.tar.xz"));
    let packed = archives.join(format!("{id}.tar.xz.tmp"));
    let folder = state.join("experiments").join(id);
    let written = std::fs::create_dir_all(&archives)
        .map_err(|e| format!("creating {}: {e}", archives.display()))
        .and_then(|()| restrict(&archives, 0o700))
        .and_then(|()| stage_files(store, id, &folder, &stage, &path))
        .and_then(|()| run_tar(&["-cJf", &shown(&packed), "-C", &shown(&stage), "."]))
        .and_then(|()| run_tar(&["-tJf", &shown(&packed)]))
        .and_then(|()| restrict(&packed, 0o600))
        .and_then(|()| std::fs::rename(&packed, &path).map_err(|e| format!("renaming: {e}")));
    let _ = std::fs::remove_dir_all(&stage);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&packed);
        return Err(error);
    }
    match std::fs::remove_dir_all(folder.join("transcripts")) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("removing the loose transcripts: {error}"));
        }
        _ => {}
    }
    let bytes = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    Ok(Archived { path, bytes })
}

/// Fills `stage` with everything the archive holds.
fn stage_files(
    store: &ExperimentStore,
    id: &str,
    folder: &Path,
    stage: &Path,
    earlier: &Path,
) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(stage);
    std::fs::create_dir_all(stage).map_err(|e| format!("staging: {e}"))?;
    let experiment = store
        .get(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no experiment {id}"))?;
    let calls = store.finished_calls(id).map_err(|e| e.to_string())?;
    let (events, _) = store.events(id, EVENT_LIMIT).map_err(|e| e.to_string())?;
    // Whether the dataset the archive copies now still has the digest the experiment pinned, so a
    // reader knows whether its answers are the ones the judges compared against; null when it never
    // pinned one.
    let dataset_changed = experiment.pinned_plan.as_ref().and_then(|pinned| {
        let digest = pinned["dataset_sha256"].as_str()?;
        let plan = super::plan::Plan::parse(&pinned["plan"]).ok()?;
        let now = super::dataset::load(&plan)
            .ok()
            .map(|dataset| dataset.sha256);
        Some(now.as_deref() != Some(digest))
    });
    let record = json!({
        "experiment_id": experiment.experiment_id,
        "status": experiment.status,
        "created_at": experiment.created_at,
        "plan": experiment.plan,
        "pinned_plan": experiment.pinned_plan,
        "plan_revision": experiment.plan_revision,
        "progress": experiment.progress,
        "result": experiment.result,
        "error": experiment.error,
        "dataset_changed": dataset_changed,
    });
    let calls = calls.iter().map(|call| {
        json!({
            "call_id": call.call_id, "step": call.step, "item": call.item, "arm": call.arm,
            "status": call.status, "attempt": call.attempt, "result": call.result,
            "duration_ms": call.duration_ms, "finished_at": call.finished_at,
        })
    });
    let staged = |name: &str, text: String| {
        std::fs::write(stage.join(name), text).map_err(|e| format!("writing {name}: {e}"))
    };
    staged("experiment.json", record.to_string())?;
    staged("calls.jsonl", lines(calls))?;
    staged("events.jsonl", lines(events.into_iter()))?;
    if earlier.exists() {
        let previous = stage.join(".previous");
        std::fs::create_dir_all(&previous).map_err(|e| format!("staging: {e}"))?;
        run_tar(&["-xJf", &shown(earlier), "-C", &shown(&previous)])?;
        let transcripts = previous.join("transcripts");
        if transcripts.exists() {
            copy_tree(&transcripts, &stage.join("transcripts"))?;
        }
        std::fs::remove_dir_all(&previous).map_err(|e| format!("staging: {e}"))?;
    }
    for part in FOLDER_PARTS {
        let source = folder.join(part);
        if part == "transcripts" {
            if source.exists() {
                add_transcripts(&source, &stage.join(part))?;
            }
        } else if source.is_dir() {
            // A skill's links stay links, as its pinned copy keeps them (snapshot::copy_dir), so
            // a link out of the folder pulls nothing from outside into the archive, and the
            // pinned copy still hashes to the digest the result reports.
            super::snapshot::copy_dir(&source, &stage.join(part))
                .map_err(|e| format!("copying {}: {e}", source.display()))?;
        } else if source.exists() {
            copy_tree(&source, &stage.join(part))?;
        }
    }
    let dataset = experiment.plan["dataset"]
        .as_str()
        .ok_or("the plan names no dataset")?;
    // As Plan::dataset_dir reads it, so a "~/" dataset is the home folder's. Its links stay
    // links, as the skills' do, so a link out of the folder pulls in nothing the run didn't read
    // and a link to its own folder can't nest it; but the files the run read through links,
    // DATASET_READ, the dataset digest covers, so those are copied as files.
    let dataset = crate::state::expand_user(dataset);
    let target = stage.join("dataset");
    super::snapshot::copy_dir(&dataset, &target)
        .map_err(|e| format!("copying {}: {e}", dataset.display()))?;
    for part in DATASET_READ {
        let (source, copy) = (dataset.join(part), target.join(part));
        if source.exists() {
            let _ = std::fs::remove_file(&copy).or_else(|_| std::fs::remove_dir_all(&copy));
            copy_tree(&source, &copy)?;
        }
    }
    Ok(())
}

/// Archives hold every prompt and transcript, so only the user may read the archives folder
/// and each archive.
fn restrict(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| format!("restricting {}: {e}", path.display()))
}

fn lines(values: impl Iterator<Item = Value>) -> String {
    values.map(|value| format!("{value}\n")).collect()
}

/// Copies a file, or a folder and everything in it, following symlinks; files already at the
/// destination are replaced.
fn copy_tree(source: &Path, target: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("copying {}: {error}", source.display());
    if !source.is_dir() {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
        return std::fs::copy(source, target).map(|_| ()).map_err(failed);
    }
    std::fs::create_dir_all(target).map_err(failed)?;
    for entry in std::fs::read_dir(source).map_err(failed)? {
        let name = entry.map_err(failed)?.file_name();
        copy_tree(&source.join(&name), &target.join(&name))?;
    }
    Ok(())
}

/// Adds the loose transcripts to the earlier archive's. A cancelled call isn't recorded, so its
/// resumed run numbers its transcripts from a1-1 again: one whose name the archive already holds
/// with other contents goes under the attempt's next free run number, and the same copy is
/// skipped.
fn add_transcripts(source: &Path, target: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("copying {}: {error}", source.display());
    if !source.is_dir() {
        let mut target = target.to_path_buf();
        while target.exists() {
            if std::fs::read(&target).map_err(failed)? == std::fs::read(source).map_err(failed)? {
                return Ok(());
            }
            target = next_run(&target);
        }
        return copy_tree(source, &target);
    }
    std::fs::create_dir_all(target).map_err(failed)?;
    for entry in std::fs::read_dir(source).map_err(failed)? {
        let name = entry.map_err(failed)?.file_name();
        add_transcripts(&source.join(&name), &target.join(&name))?;
    }
    Ok(())
}

/// `a<attempt>-<run>.json` with the next run number, or any other name with `-2` before its
/// extension.
fn next_run(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = match stem
        .rsplit_once('-')
        .and_then(|(head, run)| Some((head, run.parse::<u64>().ok()?)))
    {
        Some((head, run)) => format!("{head}-{}.json", run + 1),
        None => format!("{stem}-2.json"),
    };
    path.with_file_name(name)
}

fn run_tar(args: &[&str]) -> Result<(), String> {
    let done = Command::new(TAR)
        .args(args)
        .output()
        .map_err(|e| format!("running {TAR}: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    Err(format!(
        "{TAR} {} exited {}: {}",
        args[0],
        done.status,
        String::from_utf8_lossy(&done.stderr).trim()
    ))
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::experiments::store::{CallRow, new_id};
    use serde_json::{Value, json};

    /// A state folder and store holding one experiment whose plan names a dataset outside its
    /// folder, with one draft call, one event, skills, pinned skills, views, and a transcript.
    struct Fixture {
        _root: tempfile::TempDir,
        state: PathBuf,
        store: ExperimentStore,
        id: String,
    }

    impl Fixture {
        fn new() -> Fixture {
            let root = tempfile::tempdir().unwrap();
            let state = root.path().join("state");
            let dataset = root.path().join("shared/data-v5");
            put(&dataset.join("items/i1.json"), r#"{"id": "i1"}"#);
            put(
                &dataset.join("answers/i1.json"),
                r#"{"id": "i1", "real": "ship"}"#,
            );
            let store = ExperimentStore::open(&root.path().join("runs.db")).unwrap();
            let id = new_id();
            let plan = json!({"question": "q", "dataset": dataset.display().to_string()});
            store.create(&id, &plan).unwrap();
            let row = CallRow {
                call_id: "draft/i1/base",
                step: "draft",
                item_id: "i1",
                arm_id: Some("base"),
            };
            store
                .record_call(&id, &row, true, &json!({"answer": {"reply": "hi"}}), 5)
                .unwrap();
            store
                .append_event(&id, "done", "Finished", &json!({}))
                .unwrap();
            let folder = state.join("experiments").join(&id);
            put(&folder.join("skills/base/SKILL.md"), "Be brief.\n");
            put(&folder.join("pinned-skills/base/SKILL.md"), "Be brief.\n");
            put(&folder.join("views.json"), "[]");
            put(
                &folder.join("transcripts/draft/i1/base/a1-1.json"),
                r#"{"steps": []}"#,
            );
            Fixture {
                _root: root,
                state,
                store,
                id,
            }
        }

        fn folder(&self) -> PathBuf {
            self.state.join("experiments").join(&self.id)
        }

        fn archive(&self) -> PathBuf {
            self.state
                .join("archives")
                .join(format!("{}.tar.xz", self.id))
        }

        fn members(&self) -> Vec<String> {
            let listed = tar(&["-tJf", &self.archive().display().to_string()]);
            let mut members: Vec<String> = listed
                .lines()
                .map(|line| {
                    line.trim_start_matches("./")
                        .trim_end_matches('/')
                        .to_string()
                })
                .filter(|line| !line.is_empty() && line != ".")
                .collect();
            members.sort();
            members
        }

        fn member(&self, name: &str) -> String {
            let archive = self.archive().display().to_string();
            tar(&["-xOJf", &archive, &format!("./{name}")])
        }
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn tar(args: &[&str]) -> String {
        let done = std::process::Command::new("/usr/bin/tar")
            .args(args)
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        String::from_utf8(done.stdout).unwrap()
    }

    #[test]
    fn the_archive_holds_the_rows_the_folder_and_the_dataset_and_replaces_the_transcripts() {
        let fixture = Fixture::new();

        let archived = write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        assert_eq!(archived.path, fixture.archive());
        assert_eq!(
            archived.bytes,
            std::fs::metadata(fixture.archive()).unwrap().len()
        );
        let members = fixture.members();
        for member in [
            "calls.jsonl",
            "dataset/answers/i1.json",
            "dataset/items/i1.json",
            "events.jsonl",
            "experiment.json",
            "pinned-skills/base/SKILL.md",
            "skills/base/SKILL.md",
            "transcripts/draft/i1/base/a1-1.json",
            "views.json",
        ] {
            assert!(
                members.iter().any(|m| m == member),
                "{member} in {members:?}"
            );
        }
        let experiment: Value = serde_json::from_str(&fixture.member("experiment.json")).unwrap();
        assert_eq!(experiment["experiment_id"], json!(fixture.id));
        let calls: Vec<Value> = fixture
            .member("calls.jsonl")
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["call_id"], "draft/i1/base");
        assert_eq!(calls[0]["result"]["answer"]["reply"], "hi");
        assert_eq!(fixture.member("events.jsonl").lines().count(), 1);
        assert!(!fixture.folder().join("transcripts").exists());
        assert!(fixture.folder().join("skills/base/SKILL.md").exists());
        assert!(
            !fixture
                .state
                .join("archives")
                .join(format!(".staging-{}", fixture.id))
                .exists()
        );
    }

    #[test]
    fn a_skill_link_that_points_at_nothing_is_archived_as_a_link() {
        let fixture = Fixture::new();
        // A link to a file beside the arm's folder, which the pinned copy keeps as a link.
        let pinned = fixture
            .state
            .join("experiments")
            .join(&fixture.id)
            .join("pinned-skills/base/notes.md");
        std::os::unix::fs::symlink("../notes.md", &pinned).unwrap();

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        assert!(
            fixture
                .members()
                .contains(&"pinned-skills/base/notes.md".to_string())
        );
        assert_eq!(fixture.member("pinned-skills/base/SKILL.md"), "Be brief.\n");
    }

    #[test]
    fn a_skill_link_to_an_outside_folder_is_archived_as_the_link_not_its_files() {
        let fixture = Fixture::new();
        let outside = fixture.state.parent().unwrap().join("notes");
        put(&outside.join("private.md"), "mine\n");
        let pinned = fixture
            .state
            .join("experiments")
            .join(&fixture.id)
            .join("pinned-skills/base/refs");
        std::os::unix::fs::symlink(&outside, &pinned).unwrap();

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        let members = fixture.members();
        assert!(
            members.contains(&"pinned-skills/base/refs".to_string()),
            "{members:?}"
        );
        assert!(
            !members.iter().any(|m| m.ends_with("private.md")),
            "{members:?}"
        );
    }

    #[test]
    fn a_dataset_link_is_archived_as_the_link() {
        let fixture = Fixture::new();
        let dataset = fixture.state.parent().unwrap().join("shared/data-v5");
        std::os::unix::fs::symlink(".", dataset.join("self")).unwrap();

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        let members = fixture.members();
        assert!(members.contains(&"dataset/self".to_string()), "{members:?}");
        assert!(
            !members.iter().any(|m| m.starts_with("dataset/self/")),
            "{members:?}"
        );
        assert_eq!(
            fixture.member("dataset/answers/i1.json"),
            r#"{"id": "i1", "real": "ship"}"#
        );
    }

    #[test]
    fn the_archive_holds_the_answers_the_run_read_through_a_link() {
        let fixture = Fixture::new();
        let shared = fixture.state.parent().unwrap().join("shared");
        std::fs::rename(shared.join("data-v5/answers"), shared.join("answers-v1")).unwrap();
        std::os::unix::fs::symlink("../answers-v1", shared.join("data-v5/answers")).unwrap();
        // An item linked one by one, too.
        std::fs::rename(shared.join("data-v5/items/i1.json"), shared.join("i1.json")).unwrap();
        std::os::unix::fs::symlink("../../i1.json", shared.join("data-v5/items/i1.json")).unwrap();

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        assert_eq!(
            fixture.member("dataset/answers/i1.json"),
            r#"{"id": "i1", "real": "ship"}"#
        );
        assert_eq!(fixture.member("dataset/items/i1.json"), r#"{"id": "i1"}"#);
    }

    #[test]
    fn the_archives_events_read_oldest_first() {
        let fixture = Fixture::new();
        fixture
            .store
            .append_event(&fixture.id, "archived", "Archived", &json!({}))
            .unwrap();

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        let phases: Vec<String> = fixture
            .member("events.jsonl")
            .lines()
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["phase"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(phases, ["done", "archived"]);
    }

    #[test]
    fn only_the_user_can_read_the_archives() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let archives = fixture.state.join("archives");
        std::fs::create_dir_all(&archives).unwrap();
        std::fs::set_permissions(&archives, std::fs::Permissions::from_mode(0o755)).unwrap();

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&archives), 0o700);
        assert_eq!(mode(&fixture.archive()), 0o600);
    }

    #[test]
    fn archiving_again_after_a_resume_keeps_the_earlier_runs_transcripts() {
        let fixture = Fixture::new();
        write(&fixture.store, &fixture.state, &fixture.id).unwrap();
        put(
            &fixture.folder().join("transcripts/draft/i1/base/a2-1.json"),
            r#"{"steps": []}"#,
        );

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        let members = fixture.members();
        for member in [
            "transcripts/draft/i1/base/a1-1.json",
            "transcripts/draft/i1/base/a2-1.json",
        ] {
            assert!(
                members.iter().any(|m| m == member),
                "{member} in {members:?}"
            );
        }
        assert!(!fixture.folder().join("transcripts").exists());
    }

    #[test]
    fn a_resumed_calls_transcript_with_an_archived_ones_name_is_kept_beside_it() {
        let fixture = Fixture::new();
        write(&fixture.store, &fixture.state, &fixture.id).unwrap();
        // A cancelled call isn't recorded, so its resumed run numbers its transcript a1-1 again.
        put(
            &fixture.folder().join("transcripts/draft/i1/base/a1-1.json"),
            r#"{"steps": ["resumed"]}"#,
        );

        write(&fixture.store, &fixture.state, &fixture.id).unwrap();

        assert_eq!(
            fixture.member("transcripts/draft/i1/base/a1-1.json"),
            r#"{"steps": []}"#
        );
        assert_eq!(
            fixture.member("transcripts/draft/i1/base/a1-2.json"),
            r#"{"steps": ["resumed"]}"#
        );
        // Archiving the same copy again adds nothing.
        put(
            &fixture.folder().join("transcripts/draft/i1/base/a1-2.json"),
            r#"{"steps": ["resumed"]}"#,
        );
        write(&fixture.store, &fixture.state, &fixture.id).unwrap();
        let transcripts: Vec<String> = fixture
            .members()
            .into_iter()
            .filter(|m| m.starts_with("transcripts/draft/i1/base/a"))
            .collect();
        assert_eq!(transcripts.len(), 2, "{transcripts:?}");
    }

    #[test]
    fn an_unreadable_earlier_archive_fails_the_write_and_keeps_the_loose_transcripts() {
        let fixture = Fixture::new();
        put(&fixture.archive(), "not an archive");

        let failed = write(&fixture.store, &fixture.state, &fixture.id);

        assert!(failed.is_err());
        assert!(
            fixture
                .folder()
                .join("transcripts/draft/i1/base/a1-1.json")
                .exists()
        );
        assert_eq!(
            std::fs::read_to_string(fixture.archive()).unwrap(),
            "not an archive"
        );
    }

    #[test]
    fn a_missing_dataset_fails_the_write_and_keeps_the_loose_transcripts() {
        let fixture = Fixture::new();
        let plan = fixture.store.get(&fixture.id).unwrap().unwrap().plan;
        std::fs::remove_dir_all(plan["dataset"].as_str().unwrap()).unwrap();

        let failed = write(&fixture.store, &fixture.state, &fixture.id);

        assert!(failed.is_err());
        assert!(fixture.folder().join("transcripts").exists());
        assert!(!fixture.archive().exists());
    }
}
