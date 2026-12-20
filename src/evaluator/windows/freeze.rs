use super::{Evaluator, check_export_identity, number, parse, read, sha, verify_rows};
use crate::evaluator::pins::{FREEZE_SCHEMA, OBJECTIVES, checksum_text, verify_policy_bundle};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn member(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Read selected component {}: {e}", path.display()))?;
    if !canonical.starts_with(root) {
        return Err(format!(
            "Selected component is outside its model run: {}",
            path.display()
        ));
    }
    Ok(canonical)
}

fn relative_member(root: &Path, value: &Value) -> Result<PathBuf, String> {
    let p = Path::new(
        value
            .as_str()
            .ok_or("Missing component path in candidate.")?,
    );
    if p.as_os_str().is_empty()
        || p.components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err("Expected a relative component path inside the model run.".into());
    }
    member(root, &root.join(p))
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<(), String> {
    fs::write(path, bytes).map_err(|e| format!("Write {}: {e}", path.display()))
}

fn copy_graph(
    name: &str,
    spec: &mut Value,
    root: &Path,
    stage: &Path,
    already_frozen: bool,
) -> Result<usize, String> {
    let request_path = relative_member(root, &spec["export_request"])?;
    let evaluator_path = relative_member(root, &spec["evaluator"])?;
    let request_bytes = read(&request_path)?;
    let request = parse(&request_bytes)?;
    let descriptor_bytes = read(&evaluator_path)?;
    let descriptor = parse(&descriptor_bytes)?;
    if descriptor["request_sha256"] != sha(&request_bytes) {
        return Err(format!(
            "Frozen evaluator belongs to a different {name} request."
        ));
    }
    let native = if already_frozen {
        root.join(name).join("native")
    } else {
        PathBuf::from(
            request["output_directory"]
                .as_str()
                .ok_or("Missing native export directory.")?,
        )
    };
    let eval = evaluator_path
        .parent()
        .ok_or("Evaluator descriptor has no directory.")?;
    let manifest = read(&member(root, &native.join("manifest.json"))?)?;
    let vectors = read(&member(root, &native.join("vectors/core-results.json"))?)?;
    let header = read(&member(root, &eval.join("graph.h"))?)?;
    let image = read(&member(root, &eval.join("graph.dll"))?)?;
    for (key, bytes) in [
        ("native_manifest_sha256", &manifest),
        ("native_vectors_sha256", &vectors),
        ("header_sha256", &header),
        ("dll_sha256", &image),
    ] {
        if descriptor[key] != sha(bytes) {
            return Err(format!("Selected {name} has a {key} mismatch."));
        }
    }
    let m = parse(&manifest)?;
    let r = parse(&vectors)?;
    check_export_identity(&request, &m)?;
    let cols = m["ordered_heads"]
        .as_array()
        .ok_or("Missing ordered native Heads.")?;
    let groups = spec["features"]
        .as_array()
        .ok_or("Missing policy feature groups.")?;
    if groups.len() != cols.len()
        || !groups.iter().zip(cols).all(|(g, c)| {
            g.as_array().is_some_and(|features| {
                !features.is_empty()
                    && features
                        .iter()
                        .all(|s| s.as_str().is_some_and(|x| !x.is_empty()))
                    && c["input_bytes"].as_u64() == Some(features.len() as u64 * 8)
            })
        })
    {
        return Err(format!(
            "Feature-group widths do not match the selected {name} graph."
        ));
    }
    let inputs = request["parity_input"]["rows"]
        .as_array()
        .ok_or("No native parity inputs.")?;
    let outputs = r["rows"].as_array().ok_or("No native parity decisions.")?;
    if m["fitting_count"] != 0
        || r["fitting_count"] != 0
        || number(&m, "parity_rows")? != inputs.len()
        || number(&descriptor, "native_reference_rows")? != inputs.len()
    {
        return Err("Native zero-fit parity counts disagree.".into());
    }
    let dir = stage.join(name);
    for sub in ["native/vectors", "evaluator"] {
        fs::create_dir_all(dir.join(sub)).map_err(|e| format!("Prepare policy package: {e}"))?;
    }
    write(&dir.join("native/manifest.json"), manifest)?;
    write(&dir.join("native/vectors/core-results.json"), vectors)?;
    write(
        &dir.join("native/NOTICE"),
        read(&member(root, &native.join("NOTICE"))?)?,
    )?;
    write(&dir.join("export-request.json"), request_bytes)?;
    write(&dir.join("evaluator/graph.h"), header)?;
    write(&dir.join("evaluator/graph.dll"), image)?;
    let bundled_descriptor = dir.join("evaluator/descriptor.json");
    write(&bundled_descriptor, descriptor_bytes)?;
    // Validate the source image matched by dll_sha256. Keeping the staging
    // directory out of the Windows loader allows it to be renamed atomically.
    let evaluator = Evaluator::load(&evaluator_path)?;
    verify_rows(&evaluator, inputs, outputs)?;
    spec["export_request"] = json!(format!("{name}/export-request.json"));
    spec["evaluator"] = json!(format!("{name}/evaluator/descriptor.json"));
    Ok(inputs.len())
}

/// Create a new relocatable policy and validate each copied graph against every
/// original native reference observation before publishing the directory.
pub fn freeze_policy(candidate: &Path, destination: &Path) -> Result<PathBuf, String> {
    let candidate = candidate
        .canonicalize()
        .map_err(|e| format!("Locate candidate policy: {e}"))?;
    let root = candidate
        .parent()
        .ok_or("Candidate has no model run directory.")?;
    let candidate_bytes = read(&candidate)?;
    let mut policy = parse(&candidate_bytes)?;
    if policy["schema_version"] != "bittrace.lander.forge_policy.v1"
        || policy["models"]
            .as_object()
            .is_none_or(|m| m.len() != OBJECTIVES.len())
    {
        return Err("Expected a three-objective lander Forge policy manifest.".into());
    }
    verify_policy_bundle(&candidate, &policy)?;
    let already_frozen = policy.get("freeze").is_some();
    let name = destination
        .file_name()
        .ok_or("Provide a new destination directory name.")?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("Create policy parent: {e}"))?;
    let parent = parent.canonicalize().map_err(|e| e.to_string())?;
    let destination = parent.join(name);
    if destination.exists() {
        return Err(format!(
            "Policy destination already exists: {}",
            destination.display()
        ));
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let stage = parent.join(format!(".forge-freeze-{}-{stamp}", std::process::id()));
    fs::create_dir(&stage).map_err(|e| format!("Create fresh freeze directory: {e}"))?;
    let publish = (|| -> Result<(), String> {
        let mut rows = serde_json::Map::new();
        for name in OBJECTIVES {
            let count = copy_graph(
                name,
                &mut policy["models"][name],
                root,
                &stage,
                already_frozen,
            )?;
            rows.insert(name.into(), json!(count));
        }
        policy["freeze"] = json!({"schema_version":FREEZE_SCHEMA,"source_policy_sha256":sha(&candidate_bytes),"native_reference_rows":rows});
        let out = stage.join("policy.json");
        write(
            &out,
            serde_json::to_vec_pretty(&policy).map_err(|e| e.to_string())?,
        )?;
        write(&stage.join("SHA256SUMS"), checksum_text(&stage)?)?;
        verify_policy_bundle(&out, &policy)?;
        fs::rename(&stage, &destination).map_err(|e| {
            format!(
                "Publish new frozen policy at {}: {e}",
                destination.display()
            )
        })?;
        Ok(())
    })();
    if let Err(e) = publish {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    Ok(destination.join("policy.json"))
}
