//! The sandbox runtime document (the `sandbox_runtime` setting, which `settings::apply` passes
//! as `SMOLMACHINES_RUNTIME`; see smol-runtime.example.json): a content-addressed image, the
//! guest environment, the image's executables, and each machine's memory. It also names a
//! workspace, a timeout, and runtime files, which the retired A/B check used; they are still
//! checked, so a document loads exactly when it did before.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};

static IMAGE_DIGEST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^sha256:[0-9a-f]{64}$").unwrap());
static BARE_EXECUTABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._+-]*$").unwrap());

/// `sha256:` and the hex SHA-256 of `bytes`.
fn content_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// A runtime file's guest path and mode: absolute, outside /workspace, and a permission mode.
fn check_target(path: &str, mode: u32) -> Result<(), String> {
    if !path.starts_with('/') || path.split('/').any(|part| part == "..") {
        return Err("runtime file target must be an absolute guest path".into());
    }
    let first = path.split('/').find(|p| !p.is_empty() && *p != ".");
    if first == Some("workspace") {
        return Err("runtime files must remain outside /workspace".into());
    }
    if mode > 0o777 {
        return Err("runtime file mode must be a Unix permission mode".into());
    }
    Ok(())
}

fn schema_version() -> String {
    "1".into()
}

fn private_mode() -> u32 {
    0o600
}

fn default_memory() -> u64 {
    // Smol's default is about 232 MiB, too little for an agent, which was killed with exit
    // code 137 about a minute into each arm.
    4096
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeFileSource {
    pub source: PathBuf,
    pub target: String,
    #[serde(default = "private_mode")]
    pub mode: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxRuntime {
    #[serde(default = "schema_version")]
    pub schema_version: String,
    pub workspace_root: PathBuf,
    pub image: String,
    pub image_digest: String,
    pub timeout_seconds: i64,
    /// Whether the retired A/B check's machines had network; experiments limit each machine to
    /// its provider's hosts instead.
    #[allow(
        dead_code,
        reason = "accepted so existing runtime documents still load"
    )]
    pub network_enabled: bool,
    pub environment_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub runtime_files: Vec<RuntimeFileSource>,
    /// Host variables the retired A/B check passed to its machines; accepted so existing
    /// documents still load, but experiments don't read it.
    #[serde(default)]
    #[allow(
        dead_code,
        reason = "accepted so existing runtime documents still load"
    )]
    pub passthrough_environment: Vec<String>,
    /// The executables the image provides. When listed, tasks may require only these.
    #[serde(default)]
    pub executables: Vec<String>,
    #[serde(default = "default_memory")]
    pub memory_mib: u64,
}

fn expand(path: &Path) -> PathBuf {
    crate::state::expand_user(&path.to_string_lossy())
}

impl SandboxRuntime {
    /// Checks the document and resolves its paths (`SandboxRuntime` validation).
    pub fn validate(mut self) -> Result<SandboxRuntime, String> {
        if self.schema_version != "1" {
            return Err("schema_version must be 1".into());
        }
        if self.timeout_seconds < 1 {
            return Err("timeout_seconds must be at least 1".into());
        }
        if self.memory_mib < 256 {
            return Err("memory_mib must be at least 256".into());
        }
        let root = expand(&self.workspace_root);
        if !root.is_dir() {
            return Err("workspace_root must be an existing directory".into());
        }
        self.workspace_root = root.canonicalize().map_err(|e| e.to_string())?;
        if !IMAGE_DIGEST.is_match(&self.image_digest) {
            return Err("image_digest must be a complete sha256 digest".into());
        }
        let local = expand(Path::new(&self.image));
        if local.is_file() {
            let local = local.canonicalize().map_err(|e| e.to_string())?;
            let bytes = std::fs::read(&local).map_err(|e| e.to_string())?;
            if content_digest(&bytes) != self.image_digest {
                return Err("local Smol image does not match image_digest".into());
            }
            self.image = local.to_string_lossy().into_owned();
        } else if !self.image.contains(&format!("@{}", self.image_digest)) {
            return Err("image must be a content-addressed OCI reference or local file".into());
        }
        let overrides = &self.environment_overrides;
        if overrides.is_empty() || overrides.keys().any(|k| k.trim().is_empty()) {
            return Err("environment_overrides must contain nonblank names".into());
        }
        if !overrides.contains_key("HOME") {
            return Err("environment_overrides must define guest HOME".into());
        }
        if overrides.get("PWD").map(String::as_str) != Some("/workspace") {
            return Err("environment_overrides must set PWD to /workspace".into());
        }
        for file in &mut self.runtime_files {
            let source = expand(&file.source);
            if !source.is_absolute() {
                return Err("runtime file source must be an absolute host path".into());
            }
            if source.is_symlink() || !source.is_file() {
                return Err(format!(
                    "runtime file source {} must be an existing non-symlink file",
                    source.display()
                ));
            }
            file.source = source.canonicalize().map_err(|e| e.to_string())?;
            check_target(&file.target, file.mode)?;
        }
        let targets: Vec<&str> = self
            .runtime_files
            .iter()
            .map(|f| f.target.as_str())
            .collect();
        if targets
            .iter()
            .enumerate()
            .any(|(i, t)| targets[..i].contains(t))
        {
            return Err("runtime file targets must be unique".into());
        }
        let names = &self.executables;
        if names
            .iter()
            .enumerate()
            .any(|(i, n)| names[..i].contains(n) || !BARE_EXECUTABLE.is_match(n))
        {
            return Err("executables must be unique bare executable names".into());
        }
        Ok(self)
    }

    pub fn guest_home(&self) -> &str {
        &self.environment_overrides["HOME"]
    }
}

/// `load_sandbox_runtime`.
pub fn load(path: &str) -> Result<SandboxRuntime, String> {
    let path = crate::state::expand_user(path);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let runtime: SandboxRuntime =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    runtime.validate()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn document(root: &Path) -> Value {
        json!({
            "workspace_root": root,
            "image": format!("ghcr.io/x/runtime@sha256:{}", "a".repeat(64)),
            "image_digest": format!("sha256:{}", "a".repeat(64)),
            "timeout_seconds": 60,
            "network_enabled": true,
            "environment_overrides": {"HOME": "/root", "PWD": "/workspace"},
        })
    }

    fn parse(value: Value) -> Result<SandboxRuntime, String> {
        serde_json::from_value::<SandboxRuntime>(value)
            .map_err(|e| e.to_string())?
            .validate()
    }

    #[test]
    fn the_document_is_closed_and_requires_guest_environment_and_digests() {
        let dir = tempfile::tempdir().unwrap();
        let cases: Vec<(&str, Value, &str)> = vec![
            ("extra", json!("x"), "unknown field"),
            ("environment_overrides", json!({"HOME": "/root"}), "PWD"),
            (
                "environment_overrides",
                json!({"PWD": "/workspace"}),
                "HOME",
            ),
            ("image_digest", json!("sha256:short"), "complete sha256"),
            (
                "image",
                json!("ghcr.io/x/runtime:latest"),
                "content-addressed",
            ),
            (
                "workspace_root",
                json!("/does/not/exist"),
                "existing directory",
            ),
            ("executables", json!(["python", "python"]), "unique bare"),
            ("memory_mib", json!(128), "at least 256"),
        ];
        for (field, value, message) in cases {
            let mut doc = document(dir.path());
            doc[field] = value;
            let error = parse(doc).unwrap_err();
            assert!(error.contains(message), "{field}: {error}");
        }
    }

    #[test]
    fn accepts_a_digest_verified_local_image_and_checks_runtime_files() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("agent.smolmachine");
        std::fs::write(&image, b"image bytes").unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, b"model = 'x'").unwrap();
        let mut doc = document(dir.path());
        doc["image"] = json!(image);
        doc["image_digest"] = json!(content_digest(b"image bytes"));
        doc["runtime_files"] = json!([{"source": config, "target": "/root/.codex/config.toml"}]);
        let runtime = parse(doc.clone()).unwrap();
        assert_eq!(
            runtime.image,
            image.canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(runtime.runtime_files[0].mode, 0o600);
        assert_eq!(runtime.memory_mib, 4096);
        doc["image_digest"] = json!(format!("sha256:{}", "b".repeat(64)));
        assert!(parse(doc.clone()).unwrap_err().contains("does not match"));
        doc["image_digest"] = json!(content_digest(b"image bytes"));
        doc["runtime_files"] = json!([{"source": config, "target": "/workspace/x"}]);
        assert!(
            parse(doc.clone())
                .unwrap_err()
                .contains("outside /workspace")
        );
        doc["runtime_files"] = json!([{"source": dir.path().join("missing"), "target": "/root/x"}]);
        assert!(
            parse(doc)
                .unwrap_err()
                .contains("must be an existing non-symlink file")
        );
    }
}
