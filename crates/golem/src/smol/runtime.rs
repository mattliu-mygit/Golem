//! The sandbox runtime document (the `sandbox_runtime` setting, which `settings::apply` passes
//! as `SMOLMACHINES_RUNTIME`; see examples/smol-runtime.example.json): a content-addressed image,
//! the guest environment, the image's executables, each machine's memory, and a timeout.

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
#[cfg(test)]
fn content_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn schema_version() -> String {
    "1".into()
}

fn default_memory() -> u64 {
    // Smol's default is about 232 MiB, too little for an agent, which was killed with exit
    // code 137 about a minute into each arm.
    4096
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxRuntime {
    #[serde(default = "schema_version")]
    pub schema_version: String,
    pub image: String,
    pub image_digest: String,
    pub timeout_seconds: i64,
    pub environment_overrides: BTreeMap<String, String>,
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
    /// Checks the document and resolves its paths (`SandboxRuntime` validation). A local
    /// image's digest isn't checked here, since that reads the whole image, hundreds of MB, and
    /// every read of a draft's plan checks the document: [`SandboxRuntime::verify_image`] does,
    /// when the daemon pins the plan before its first model call.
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
        if !IMAGE_DIGEST.is_match(&self.image_digest) {
            return Err("image_digest must be a complete sha256 digest".into());
        }
        let local = expand(Path::new(&self.image));
        if local.is_file() {
            let local = local.canonicalize().map_err(|e| e.to_string())?;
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

    /// Checks that a local image (a file, which [`SandboxRuntime::validate`] resolved) has
    /// `image_digest`, reading it through once; an OCI reference names its digest itself.
    pub fn verify_image(&self) -> Result<(), String> {
        let image = Path::new(&self.image);
        if !image.is_file() {
            return Ok(());
        }
        let mut file = std::fs::File::open(image).map_err(|e| format!("{}: {e}", self.image))?;
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher).map_err(|e| format!("{}: {e}", self.image))?;
        if format!("sha256:{}", hex::encode(hasher.finalize())) != self.image_digest {
            return Err("local Smol image does not match image_digest".into());
        }
        Ok(())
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

    fn document() -> Value {
        json!({
            "image": format!("ghcr.io/x/runtime@sha256:{}", "a".repeat(64)),
            "image_digest": format!("sha256:{}", "a".repeat(64)),
            "timeout_seconds": 60,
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
        let cases: Vec<(&str, Value, &str)> = vec![
            ("extra", json!("x"), "unknown field"),
            ("network_enabled", json!(true), "unknown field"),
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
            ("executables", json!(["python", "python"]), "unique bare"),
            ("memory_mib", json!(128), "at least 256"),
        ];
        for (field, value, message) in cases {
            let mut doc = document();
            doc[field] = value;
            let error = parse(doc).unwrap_err();
            assert!(error.contains(message), "{field}: {error}");
        }
    }

    #[test]
    fn a_local_image_resolves_and_its_digest_is_verified_apart() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("agent.smolmachine");
        std::fs::write(&image, b"image bytes").unwrap();
        let mut doc = document();
        doc["image"] = json!(image);
        doc["image_digest"] = json!(content_digest(b"image bytes"));
        let runtime = parse(doc.clone()).unwrap();
        assert_eq!(
            runtime.image,
            image.canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(runtime.memory_mib, 4096);
        assert_eq!(runtime.verify_image(), Ok(()));
        // Another digest loads, since loading doesn't read the image, but fails the check.
        doc["image_digest"] = json!(format!("sha256:{}", "b".repeat(64)));
        let other = parse(doc).unwrap();
        assert!(other.verify_image().unwrap_err().contains("does not match"));
    }

    #[test]
    fn the_example_runtime_loads() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/smol-runtime.example.json"
        );
        let runtime = load(path).unwrap();
        assert_eq!(runtime.guest_home(), "/root");
        assert!(runtime.executables.iter().any(|name| name == "devin"));
    }
}
