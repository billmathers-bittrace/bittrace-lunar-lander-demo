use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

pub(super) const FREEZE_SCHEMA: &str = "bittrace.lander.policy_freeze.v1";
pub(super) const OBJECTIVES: [&str; 3] = ["main", "rotate", "right"];
pub(super) const COMPONENT_FILES: [&str; 7] = [
    "export-request.json",
    "evaluator/descriptor.json",
    "evaluator/graph.dll",
    "evaluator/graph.h",
    "native/manifest.json",
    "native/vectors/core-results.json",
    "native/NOTICE",
];
pub(super) const MAX_BYTES: usize = 64 << 20;
const RUNTIME_MARKER: &str = "RUNTIME-SHA256SUMS";
const RUNTIME_FILES: [&str; 4] = [
    "evaluator/descriptor.json",
    "evaluator/graph.dll",
    "evaluator/graph.h",
    "native/NOTICE",
];
// SHA-256 of the audited runtime subset of the frozen 12/12/12 bundle.
const RELEASE_RUNTIME_SHA256: &str =
    "cbeb64663d82c8ffb41d22c47654d14f0ccf78c1c91930d7354788d6158a0a7f";

pub struct VerifiedBundle {
    checksums: Option<String>,
    runtime_only: bool,
}

impl VerifiedBundle {
    pub fn runtime_only(&self) -> bool {
        self.runtime_only
    }

    /// The digest from the manifest validated when this bundle was opened.
    /// Recheck the actual descriptor bytes before using them to admit a DLL.
    pub fn digest_for(&self, path: &str) -> Option<&str> {
        self.checksums.as_deref()?.lines().find_map(|line| {
            let (digest, member) = line.split_once("  ")?;
            (path == member).then_some(digest)
        })
    }
}

pub(super) fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn read(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("Read {}: {e}", path.display()))?;
    if bytes.len() > MAX_BYTES {
        return Err(format!(
            "{} exceeds the {MAX_BYTES}-byte file budget.",
            path.display()
        ));
    }
    Ok(bytes)
}

pub(super) fn checksum_text(parent: &Path) -> Result<String, String> {
    checksum_files(parent, &COMPONENT_FILES)
}

fn checksum_files(parent: &Path, members: &[&str]) -> Result<String, String> {
    let mut sums = format!(
        "{}  policy.json\n",
        sha(&read(&parent.join("policy.json"))?)
    );
    for name in OBJECTIVES {
        for file in members {
            let rel = format!("{name}/{file}");
            sums.push_str(&format!("{}  {rel}\n", sha(&read(&parent.join(&rel))?)));
        }
    }
    Ok(sums)
}

/// Development candidates can refer to their native run directories. A frozen
/// policy is relocatable and every selected component is pinned prior to load.
pub fn verify_policy_bundle(policy: &Path, manifest: &Value) -> Result<(), String> {
    verified_bundle(policy, manifest).map(drop)
}

pub fn verified_bundle(policy: &Path, manifest: &Value) -> Result<VerifiedBundle, String> {
    verify_with_release_digest(policy, manifest, RELEASE_RUNTIME_SHA256)
}

fn exists(path: &Path) -> Result<bool, String> {
    path.try_exists()
        .map_err(|e| format!("Inspect {}: {e}", path.display()))
}

fn verify_with_release_digest(
    policy: &Path,
    manifest: &Value,
    release_digest: &str,
) -> Result<VerifiedBundle, String> {
    let parent = policy.parent().unwrap_or_else(|| Path::new("."));
    let sums = parent.join("SHA256SUMS");
    let runtime_sums = parent.join(RUNTIME_MARKER);
    let runtime_only = exists(&runtime_sums)?;
    let full = exists(&sums)?;
    let frozen_name = policy.file_name() == Some(std::ffi::OsStr::new("policy.json"));
    // A policy.json in the installed models/current directory always requires
    // its frozen checksums, including when both manifest markers are missing.
    let preset = frozen_name && parent.file_name() == Some(std::ffi::OsStr::new("current"));
    let frozen =
        manifest.get("freeze").is_some() || runtime_only || preset || (frozen_name && full);
    if !frozen {
        return Ok(VerifiedBundle {
            checksums: None,
            runtime_only: false,
        });
    }
    if manifest["freeze"]["schema_version"] != FREEZE_SCHEMA || !frozen_name {
        return Err("Invalid frozen policy manifest or filename.".into());
    }
    if !full && !runtime_only {
        return Err("Frozen policy checksum manifest is missing. Restore RUNTIME-SHA256SUMS from the runtime package or SHA256SUMS from the full bundle.".into());
    }
    for name in OBJECTIVES {
        if manifest["models"][name]["evaluator"] != format!("{name}/evaluator/descriptor.json")
            || manifest["models"][name]["export_request"] != format!("{name}/export-request.json")
        {
            return Err(format!("Unexpected frozen component path for {name}."));
        }
    }
    let checksums = if runtime_only {
        if full {
            return Err(
                "Conflicting full and runtime bundle manifests. Restore the verified bundle."
                    .into(),
            );
        }
        for name in OBJECTIVES {
            for member in [
                "export-request.json",
                "native/manifest.json",
                "native/vectors/core-results.json",
            ] {
                if exists(&parent.join(name).join(member))? {
                    return Err("Found a full-bundle artifact beside the runtime manifest. Restore the verified bundle.".into());
                }
            }
        }
        let listed = read(&runtime_sums)?;
        if sha(&listed) != release_digest {
            return Err(
                "Runtime checksum manifest differs from this game's verified model release.".into(),
            );
        }
        let actual = checksum_files(parent, &RUNTIME_FILES)?;
        if listed != actual.as_bytes() {
            return Err(
                "Runtime model file checksum mismatch. Restore the verified runtime bundle.".into(),
            );
        }
        actual
    } else {
        let listed = read(&sums)?;
        let actual = checksum_text(parent)?;
        if listed != actual.as_bytes() {
            return Err("Frozen policy SHA256SUMS mismatch. Restore the verified bundle.".into());
        }
        actual
    };
    Ok(VerifiedBundle {
        checksums: Some(checksums),
        runtime_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> (Fixture, Value, String) {
        let name = format!(
            "lander-runtime-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = Fixture(std::env::temp_dir().join(name));
        fs::create_dir(&dir.0).unwrap();
        let mut manifest = json!({"freeze":{"schema_version": FREEZE_SCHEMA},"models":{}});
        for name in OBJECTIVES {
            manifest["models"][name] = json!({
                "evaluator":format!("{name}/evaluator/descriptor.json"),
                "export_request":format!("{name}/export-request.json")
            });
            for file in RUNTIME_FILES {
                let path = dir.0.join(name).join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, format!("{name} {file}")).unwrap();
            }
        }
        fs::write(
            dir.0.join("policy.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let text = checksum_files(&dir.0, &RUNTIME_FILES).unwrap();
        let pin = sha(text.as_bytes());
        fs::write(dir.0.join(RUNTIME_MARKER), text).unwrap();
        (dir, manifest, pin)
    }

    #[test]
    fn altered_runtime_dll_fails_even_after_rewriting_local_checksums() {
        let (dir, manifest, pin) = fixture();
        let policy = dir.0.join("policy.json");
        let verify = || verify_with_release_digest(&policy, &manifest, &pin);
        let bundle = verify().unwrap();
        assert!(bundle.runtime_only());
        assert_eq!(
            bundle.digest_for("main/evaluator/descriptor.json"),
            Some(sha(b"main evaluator/descriptor.json").as_str())
        );
        fs::write(dir.0.join("main/evaluator/graph.dll"), b"changed").unwrap();
        assert!(verify().is_err());
        fs::write(
            dir.0.join(RUNTIME_MARKER),
            checksum_files(&dir.0, &RUNTIME_FILES).unwrap(),
        )
        .unwrap();
        assert!(verify().is_err());
    }

    #[test]
    fn runtime_requires_its_pins_and_never_replaces_a_damaged_full_bundle() {
        let (dir, manifest, pin) = fixture();
        let policy = dir.0.join("policy.json");
        let verify = || verify_with_release_digest(&policy, &manifest, &pin);
        fs::write(dir.0.join("SHA256SUMS"), b"broken full bundle").unwrap();
        assert!(verify().is_err());
        fs::remove_file(dir.0.join("SHA256SUMS")).unwrap();
        fs::write(dir.0.join("right/export-request.json"), b"mixed").unwrap();
        assert!(verify().is_err());
        fs::remove_file(dir.0.join("right/export-request.json")).unwrap();
        assert!(verify().is_ok());
        fs::remove_file(dir.0.join(RUNTIME_MARKER)).unwrap();
        assert!(verify().is_err());
    }
}
