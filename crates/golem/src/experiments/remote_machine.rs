//! Tool-using calls on an execution provider: a [`vm::Source`] and [`Machine`] over a provider's
//! environments, which `vm` uses as it uses Smol machines when `[golem] tool_calls` names a
//! provider (`vm::Sandbox::from_placement`).
//!
//! ```text
//! a warm source:  create from tools_image, reaching only the call's allowed hosts, with the
//!                 secret DEVIN_CREDS; snapshot it; delete it
//! each branch:    create from that snapshot; put each shared folder read-only at its guest path
//!                 (/skill); the call's files go in, and its answer and transcript come out, by
//!                 put and get; delete the environment when the call ends
//! the end:        delete the snapshot (when the experiment's Sandbox is dropped)
//! ```
//!
//! A snapshot captures only the environment's workdir (/workspace), so the shared folders, which
//! live outside it, are put into each branch rather than into the warm environment. They are
//! read-only through the modes in the tar: files lose their write bits and folders are 0555,
//! which a provider applies after their contents. A command running as root ignores modes.

use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use execution_provider::client::Provider as ExecutionProvider;
use execution_provider::error::Error;
use execution_provider::types::{
    CreateRequest, EnvironmentDefinition, EnvironmentId, ExecRequest, Network, Resources,
    SnapshotId,
};

use super::placement::Placement;
use super::remote_calls::{
    CALL_GRACE_SECONDS, Ended, Environment, Failed, MESSAGE_LIMIT, WARM_LIFETIME_SECONDS,
    run_command,
};
use super::vm::{Factory, Source};
use crate::smol::Failure;
use crate::smol::machine::{Cancelled, ExecError, ExecOptions, ExecResult, Machine, MachineSpec};

/// The folder commands start in, and the one a snapshot captures.
const WORKDIR: &str = "/workspace";
/// What one tool-using call's environment may use; memory is the Sandbox's.
const CPU: &str = "2";
const DEFAULT_MEMORY_MIB: u64 = 4096;
/// The provider secret holding Devin's login, the only agent tool-using steps run.
const LOGIN_SECRET: &str = "DEVIN_CREDS";
/// The timeout of a command `vm` runs without options.
const DEFAULT_EXEC_TIMEOUT_SECONDS: u64 = 60;

/// What every environment of one experiment's tool-using calls shares: the provider and its name
/// in the config, the labels, and how long a call's environment may live.
struct Tools {
    provider: Arc<ExecutionProvider>,
    name: String,
    labels: BTreeMap<String, String>,
    call_lifetime: u64,
}

/// A factory making each warm source on `placement`'s provider, with environments labelled
/// `labels`, whose calls run for at most `timeout_seconds`.
pub fn factory(
    placement: &Placement,
    labels: BTreeMap<String, String>,
    timeout_seconds: u64,
) -> Factory {
    let tools = Arc::new(Tools {
        provider: placement.provider.clone(),
        name: placement.name.clone(),
        labels,
        call_lifetime: timeout_seconds.saturating_add(CALL_GRACE_SECONDS),
    });
    Box::new(move |name, image, spec| {
        Ok(Box::new(ProviderSource::create(tools.clone(), name, image, spec)?) as Box<dyn Source>)
    })
}

impl Tools {
    /// A create request for an environment of `image` reaching only `spec`'s hosts, living
    /// `lifetime` seconds at most; `key` makes a retried create find the first.
    fn request(
        &self,
        key: &str,
        image: &str,
        spec: &MachineSpec,
        lifetime: u64,
        from_snapshot: Option<SnapshotId>,
    ) -> CreateRequest {
        let most = self.provider.capabilities().max_lifetime_seconds;
        let memory = spec.memory_mib.unwrap_or(DEFAULT_MEMORY_MIB);
        CreateRequest {
            definition: EnvironmentDefinition {
                image: image.to_string(),
                install: None,
                workdir: WORKDIR.into(),
                resources: Resources {
                    cpu: CPU.into(),
                    memory: format!("{memory}Mi"),
                },
                lifetime_seconds: lifetime.clamp(1, most.max(1)),
                network: Network::Allow {
                    hosts: spec.allow_hosts.clone(),
                },
                secrets: vec![LOGIN_SECRET.into()],
                services: None,
            },
            labels: self.labels.clone(),
            idempotency_key: key.to_string(),
            from_snapshot,
        }
    }

    /// A provider's error, as one line naming the provider, what failed, and the error's kind.
    fn error(&self, doing: &str, error: Error) -> String {
        let first_line = error.message.lines().next().unwrap_or_default();
        let message: String = first_line.chars().take(MESSAGE_LIMIT).collect();
        format!(
            "provider {} couldn't {doing}: {}: {message}",
            self.name, error.kind
        )
    }

    /// Creates the warm environment `name`, snapshots it, and deletes it. Where a warm snapshot
    /// comes into being, for a record of it to start.
    fn warm_snapshot(
        &self,
        name: &str,
        image: &str,
        spec: &MachineSpec,
    ) -> Result<SnapshotId, String> {
        let request = self.request(name, image, spec, WARM_LIFETIME_SECONDS, None);
        let id = self
            .provider
            .create(&request)
            .map_err(|e| self.error("create the warm environment", e))?;
        let warm = Environment {
            provider: &self.provider,
            id,
        };
        self.provider
            .snapshot(&warm.id)
            .map_err(|e| self.error("snapshot the warm environment", e))
    }

    /// Deletes a warm snapshot. Where it ends, for its record to end too.
    fn delete_snapshot(&self, snapshot: &SnapshotId) -> Result<(), String> {
        self.provider
            .delete_snapshot(snapshot)
            .map_err(|e| self.error(&format!("delete snapshot {}", snapshot.0), e))
    }
}

/// A warm environment's snapshot, which calls branch from, and the shared folders each branch
/// gets.
pub struct ProviderSource {
    tools: Arc<Tools>,
    image: String,
    spec: MachineSpec,
    /// Each shared folder as a read-only tar to put at `/`.
    volumes: Vec<Vec<u8>>,
    snapshot: Mutex<Option<SnapshotId>>,
}

impl ProviderSource {
    fn create(
        tools: Arc<Tools>,
        name: &str,
        image: &str,
        spec: &MachineSpec,
    ) -> Result<ProviderSource, String> {
        let volumes = spec
            .volumes
            .iter()
            .map(|(host, guest)| read_only(host, guest))
            .collect::<Result<Vec<_>, _>>()?;
        let snapshot = tools.warm_snapshot(name, image, spec)?;
        Ok(ProviderSource {
            tools,
            image: image.to_string(),
            spec: spec.clone(),
            volumes,
            snapshot: Mutex::new(Some(snapshot)),
        })
    }
}

impl Source for ProviderSource {
    fn branch(&self, name: &str) -> Result<Box<dyn Machine>, String> {
        let snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or("the warm snapshot was deleted")?;
        let tools = &self.tools;
        let request = tools.request(
            name,
            &self.image,
            &self.spec,
            tools.call_lifetime,
            Some(snapshot),
        );
        let id = tools
            .provider
            .create(&request)
            .map_err(|e| tools.error("create the call's environment", e))?;
        // Deleted when dropped, so a failed put leaves nothing behind.
        let machine = ProviderMachine {
            tools: tools.clone(),
            id,
            deleted: AtomicBool::new(false),
        };
        for tar in &self.volumes {
            tools
                .provider
                .put(&machine.id, "/", tar)
                .map_err(|e| tools.error("share the skill folder", e))?;
        }
        Ok(Box::new(machine))
    }

    fn delete(&self) -> Result<(), String> {
        let snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        match snapshot {
            Some(snapshot) => self.tools.delete_snapshot(&snapshot),
            None => Ok(()),
        }
    }
}

impl Drop for ProviderSource {
    fn drop(&mut self) {
        if let Err(error) = Source::delete(self) {
            eprintln!("golem: {error}");
        }
    }
}

/// The host folder `host` as a tar that puts it at the guest path `guest` when unpacked at `/`:
/// its folders 0555, its files without write bits, its symlinks as symlinks, nothing else.
fn read_only(host: &Path, guest: &str) -> Result<Vec<u8>, String> {
    let prefix = guest.trim_start_matches('/');
    let plain = !prefix.is_empty()
        && Path::new(prefix)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
    if !plain {
        return Err(format!(
            "the shared folder's guest path {guest} isn't plain"
        ));
    }
    let mut builder = tar::Builder::new(Vec::new());
    add(&mut builder, host, Path::new(prefix))
        .and_then(|()| builder.into_inner())
        .map_err(|error| format!("{} can't be shared: {error}", host.display()))
}

fn add(builder: &mut tar::Builder<Vec<u8>>, host: &Path, at: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(host)?;
    let mut header = tar::Header::new_gnu();
    header.set_mtime(metadata.mtime().max(0) as u64);
    let kind = metadata.file_type();
    if kind.is_dir() {
        header.set_entry_type(tar::EntryType::Directory);
        header.set_mode(0o555);
        header.set_size(0);
        builder.append_data(&mut header, at, std::io::empty())?;
        let mut entries: Vec<_> = std::fs::read_dir(host)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            add(builder, &entry.path(), &at.join(entry.file_name()))?;
        }
    } else if kind.is_symlink() {
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_mode(0o777);
        header.set_size(0);
        builder.append_link(&mut header, at, std::fs::read_link(host)?)?;
    } else if kind.is_file() {
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(metadata.permissions().mode() & 0o555);
        header.set_size(metadata.len());
        builder.append_data(&mut header, at, std::fs::File::open(host)?)?;
    }
    Ok(())
}

/// One call's environment, deleted by `delete` or when dropped.
pub struct ProviderMachine {
    tools: Arc<Tools>,
    id: EnvironmentId,
    deleted: AtomicBool,
}

impl Drop for ProviderMachine {
    fn drop(&mut self) {
        if let Err(error) = Machine::delete(self) {
            eprintln!("golem: {error}");
        }
    }
}

impl Machine for ProviderMachine {
    /// Puts a tar of the one file into its folder, which the provider makes when missing.
    fn write_file(
        &self,
        path: &str,
        data: &[u8],
        mode: Option<u32>,
        cancelled: Cancelled,
    ) -> Result<(), Failure> {
        if cancelled() {
            return Err(Failure::Cancelled);
        }
        let path = Path::new(path);
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(Failure::Error(format!(
                "{} isn't a file's path",
                path.display()
            )));
        };
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(mode.unwrap_or(0o644));
        header.set_size(data.len() as u64);
        let mut builder = tar::Builder::new(Vec::new());
        let tar = builder
            .append_data(&mut header, name, data)
            .and_then(|()| builder.into_inner())
            .map_err(|error| {
                Failure::Error(format!("{} can't be packed: {error}", path.display()))
            })?;
        self.tools
            .provider
            .put(&self.id, &folder.display().to_string(), &tar)
            .map_err(|e| Failure::Error(self.tools.error(&format!("write {}", path.display()), e)))
    }

    fn exec(
        &self,
        command: &[String],
        options: Option<&ExecOptions>,
    ) -> Result<ExecResult, ExecError> {
        let never = || false;
        let (env, cwd, timeout, cancelled): (_, _, _, Cancelled) = match options {
            Some(options) => (
                options.env.clone(),
                Some(options.workdir.to_string()),
                options.timeout,
                options.cancelled,
            ),
            None => (BTreeMap::new(), None, DEFAULT_EXEC_TIMEOUT_SECONDS, &never),
        };
        let request = ExecRequest {
            argv: command.to_vec(),
            cwd,
            env,
            timeout_seconds: timeout.max(1),
            stdin: false,
        };
        match run_command(&self.tools.provider, &self.id, &request, &[], &cancelled) {
            Ok(Ended::Exited {
                stdout,
                stderr,
                code,
            }) => Ok(ExecResult {
                exit_code: code,
                stdout,
                stderr,
            }),
            Ok(Ended::TimedOut { stderr, .. }) => Err(ExecError::Timeout(stderr)),
            Ok(Ended::Cancelled) => Err(ExecError::Cancelled),
            Err(Failed { doing, error }) => Err(ExecError::Other(
                self.tools.error(&format!("{doing} the command"), error),
            )),
        }
    }

    /// Gets the file at `path`, which must be one plain file: a folder, a symlink, or nothing
    /// there is an error.
    fn read_file(&self, path: &str, cancelled: Cancelled) -> Result<Vec<u8>, Failure> {
        if cancelled() {
            return Err(Failure::Cancelled);
        }
        let tar = self
            .tools
            .provider
            .get(&self.id, path)
            .map_err(|e| Failure::Error(self.tools.error(&format!("read {path}"), e)))?;
        let name = Path::new(path).file_name();
        let unreadable = |error: std::io::Error| Failure::Error(format!("{path}: {error}"));
        let mut archive = tar::Archive::new(tar.as_slice());
        let mut entries = archive.entries().map_err(unreadable)?;
        let not_plain = || Failure::Error(format!("{path} is not a plain file"));
        let mut entry = entries.next().ok_or_else(not_plain)?.map_err(unreadable)?;
        let named = entry.path().map_err(unreadable)?.file_name() == name;
        if !named || !entry.header().entry_type().is_file() {
            return Err(not_plain());
        }
        let mut content = Vec::new();
        entry.read_to_end(&mut content).map_err(unreadable)?;
        drop(entry);
        if entries.next().is_some() {
            return Err(not_plain());
        }
        Ok(content)
    }

    fn delete(&self) -> Result<(), String> {
        if self.deleted.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.tools.provider.delete(&self.id).map_err(|e| {
            self.tools
                .error(&format!("delete environment {}", self.id.0), e)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_folder_is_packed_read_only_under_its_guest_path() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        std::fs::create_dir_all(skill.join("examples")).unwrap();
        std::fs::write(skill.join("SKILL.md"), "Label it.").unwrap();
        std::fs::write(skill.join("examples/one.md"), "one").unwrap();
        std::fs::set_permissions(
            skill.join("SKILL.md"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let tar = read_only(&skill, "/skill").unwrap();
        let mut archive = tar::Archive::new(tar.as_slice());
        let found: Vec<(String, u32)> = archive
            .entries()
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let path = entry.path().unwrap().display().to_string();
                (path, entry.header().mode().unwrap())
            })
            .collect();
        assert_eq!(
            found,
            [
                ("skill".to_string(), 0o555),
                ("skill/SKILL.md".to_string(), 0o555),
                ("skill/examples".to_string(), 0o555),
                ("skill/examples/one.md".to_string(), 0o444),
            ]
        );
        assert!(read_only(&skill, "/").is_err());
        assert!(read_only(&skill, "/a/../b").is_err());
    }
}
