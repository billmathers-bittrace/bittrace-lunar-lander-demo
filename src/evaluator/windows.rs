use super::pins::{MAX_BYTES, read, sha};
use serde_json::{Value, json};
mod freeze;
pub use freeze::freeze_policy;
use sha2::{Digest, Sha256};
use std::{
    cell::{RefCell, RefMut},
    ffi::c_void,
    fs::{self, OpenOptions},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    ptr,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const DESCRIPTOR: &str = "bittrace.lander.evaluator.v1";
const NATIVE_MANIFEST: &str = "bittrace.forge.graph_export_manifest.v1";
fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("Invalid package JSON: {e}"))
}
fn number(v: &Value, key: &str) -> Result<usize, String> {
    v[key]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n > 0 && n <= MAX_BYTES)
        .ok_or_else(|| format!("Invalid public export field {key}."))
}

type Infer = unsafe extern "C" fn(*const u8, usize, *mut c_void) -> i32;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

struct Module(*mut c_void);
impl Drop for Module {
    fn drop(&mut self) {
        // The module owns exactly one successful LoadLibraryExW reference.
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

pub struct Evaluator {
    _module: Module,
    infer: Infer,
    raw_size: usize,
    evidence_size: usize,
    tail: usize,
    output: RefCell<Vec<u64>>,
    request_digest: String,
}

// The C result has an array whose size varies with the selected graph, followed
// by MSVC x64 naturally aligned uint64_t, uint64_t, int64_t and uint8_t.
// Require the exact public struct/function declarations before using that ABI.
fn layout(header: &[u8]) -> Result<(usize, usize), String> {
    let header = std::str::from_utf8(header).map_err(|_| "Invalid public C header.")?;
    let compact: String = header.chars().filter(|c| !c.is_whitespace()).collect();
    if !compact.contains("typedefstruct{uint8_tevidence[BT_GRAPH_BYTES];uint64_ttarget_distance,reference_distance;int64_tscore;uint8_ttarget;}bt_graph_result;")
        || !compact.contains("intbt_graph_infer(constuint8_t*,size_t,bt_graph_result*);") {
        return Err("Unsupported bt_graph_result or bt_graph_infer ABI in public graph.h.".into());
    }
    let size = |name: &str| {
        header
            .lines()
            .find_map(|s| {
                let mut parts = s.split_whitespace();
                (parts.next() == Some("#define") && parts.next() == Some(name))
                    .then(|| parts.next()?.parse::<usize>().ok())
                    .flatten()
            })
            .filter(|&n| n > 0 && n <= MAX_BYTES)
            .ok_or_else(|| format!("Invalid {name} in graph.h."))
    };
    Ok((size("BT_GRAPH_INPUT_BYTES")?, size("BT_GRAPH_BYTES")?))
}

impl Evaluator {
    pub fn load(descriptor: &Path) -> Result<Self, String> {
        Self::load_pinned(descriptor, None)
    }

    pub fn load_pinned(descriptor: &Path, expected_sha256: Option<&str>) -> Result<Self, String> {
        let base = descriptor
            .parent()
            .ok_or("Descriptor needs a package directory.")?;
        let bytes = read(descriptor)?;
        if expected_sha256.is_some_and(|expected| expected != sha(&bytes)) {
            return Err("Evaluator descriptor differs from the verified policy bundle.".into());
        }
        let d = parse(&bytes)?;
        if d["schema_version"] != DESCRIPTOR
            || d["native_reference_rows"].as_u64().unwrap_or(0) == 0
        {
            return Err("Expected a parity-verified x64 Forge evaluator descriptor.".into());
        }
        let header = read(&base.join("graph.h"))?;
        if d["header_sha256"] != sha(&header) {
            return Err("Frozen graph.h checksum mismatch.".into());
        }
        let (raw_size, evidence_size) = layout(&header)?;
        if number(&d, "input_bytes")? != raw_size || number(&d, "evidence_bytes")? != evidence_size
        {
            return Err("Evaluator header dimensions differ from the descriptor.".into());
        }
        let request_digest = d["request_sha256"]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("Missing frozen export request SHA-256.")?
            .to_owned();
        let dll = base
            .join("graph.dll")
            .canonicalize()
            .map_err(|e| format!("Locate frozen graph.dll: {e}"))?;
        // Keep the image read-locked through verification and LoadLibraryEx.
        let mut image = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&dll)
            .map_err(|e| format!("Open frozen DLL {}: {e}", dll.display()))?;
        let mut digest = Sha256::new();
        std::io::copy(&mut image, &mut digest).map_err(|e| format!("Read frozen DLL: {e}"))?;
        if d["dll_sha256"] != format!("{:x}", digest.finalize()) {
            return Err("Frozen graph.dll checksum mismatch.".into());
        }
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        // Absolute verified image, system DLL dependencies only. C runtime is static.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), 0x800) };
        if module.is_null() {
            return Err(format!(
                "Load Windows x64 {}: {}",
                dll.display(),
                std::io::Error::last_os_error()
            ));
        }
        let module = Module(module);
        // Published graph.h signature and x64 calling convention checked above.
        let symbol = unsafe { GetProcAddress(module.0, c"bt_graph_infer".as_ptr().cast()) };
        if symbol.is_null() {
            return Err("Missing public bt_graph_infer export.".into());
        }
        let infer = unsafe { std::mem::transmute::<*mut c_void, Infer>(symbol) };
        let tail = evidence_size.div_ceil(8);
        Ok(Self {
            _module: module,
            infer,
            raw_size,
            evidence_size,
            tail,
            output: RefCell::new(vec![0; tail + 4]),
            request_digest,
        })
    }
    pub fn input_bytes(&self) -> usize {
        self.raw_size
    }
    pub fn request_sha256(&self) -> &str {
        &self.request_digest
    }
    fn run(&self, raw: &[u8]) -> Result<RefMut<'_, Vec<u64>>, String> {
        if raw.len() != self.raw_size {
            return Err(format!(
                "Frozen graph expects {} raw bytes, received {}.",
                self.raw_size,
                raw.len()
            ));
        }
        let mut out = self.output.borrow_mut();
        // Inputs are immutable and separate from this u64-aligned result storage,
        // sized from the compiled header. The module remains alive during each call.
        let status = unsafe { (self.infer)(raw.as_ptr(), raw.len(), out.as_mut_ptr().cast()) };
        if status != 1 {
            return Err(format!(
                "Frozen bt_graph_infer refused input (status {status})."
            ));
        }
        if out[self.tail + 3].to_le_bytes()[0] > 1 {
            return Err("Invalid native binary decision.".into());
        }
        Ok(out)
    }
    pub fn decide(&self, raw: &[u8]) -> Result<bool, String> {
        Ok(self.run(raw)?[self.tail + 3].to_le_bytes()[0] == 1)
    }
    fn verify(&self, raw: &[u8], expected: &Value) -> Result<(), String> {
        let out = self.run(raw)?;
        let evidence: Vec<u8> = out[..self.tail]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .take(self.evidence_size)
            .collect();
        let label = if out[self.tail + 3].to_le_bytes()[0] == 1 {
            "TARGET"
        } else {
            "REFERENCE"
        };
        if expected["decision"] != label
            || expected["target_distance"] != out[self.tail]
            || expected["reference_distance"] != out[self.tail + 1]
            || expected["score"] != out[self.tail + 2] as i64
            || evidence
                != hex(expected["evidence_hex"]
                    .as_str()
                    .ok_or("Missing native evidence.")?)?
        {
            return Err(
                "Generated evaluator disagreed with Forge native terminal reference.".into(),
            );
        }
        Ok(())
    }
}

fn hex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return Err("Invalid packed reference hex.".into());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| "Invalid packed reference hex.".into())
        })
        .collect()
}

fn check_export_identity(request: &Value, manifest: &Value) -> Result<(), String> {
    let root = request["model"]["identity_sha256"].as_str();
    let heads = request["heads"]
        .as_array()
        .ok_or("No frozen Heads in export request.")?;
    let order = manifest["ordered_heads"]
        .as_array()
        .ok_or("No Head order in native manifest.")?;
    if root.is_none()
        || root != manifest["model_identity"].as_str()
        || heads.len() != order.len()
        || heads.is_empty()
        || !heads
            .iter()
            .zip(order)
            .enumerate()
            .all(|(i, (head, port))| {
                let id = head["identity_sha256"].as_str();
                id.is_some()
                    && id == port["head_identity"].as_str()
                    && port["ordinal"].as_u64() == Some(i as u64)
            })
    {
        return Err(
            "Frozen request identities differ from the exported graph or its ordered Heads.".into(),
        );
    }
    Ok(())
}

/// Compile unmodified generated source against its original header, check native
/// reference rows, then publish the DLL, header and descriptor together.
pub fn build_package(request: &Path) -> Result<PathBuf, String> {
    let request = request
        .canonicalize()
        .map_err(|e| format!("Locate frozen request: {e}"))?;
    let request_bytes = read(&request)?;
    let request_digest = sha(&request_bytes);
    let request_data = parse(&request_bytes)?;
    if request_data["schema_version"] != "bittrace.forge.graph_export_request.v1" {
        return Err("Expected a binary graph export request.".into());
    }
    let base = request.parent().ok_or("Export request has no parent.")?;
    let directory = base.join("evaluator");
    let dest = directory.join("descriptor.json");
    let export = Path::new(
        request_data["output_directory"]
            .as_str()
            .ok_or("Missing native export output_directory.")?,
    );
    if !export.is_absolute() {
        return Err("Native output_directory must be absolute.".into());
    }
    if directory.exists() {
        let existing = Evaluator::load(&dest)?;
        let manifest = read(&export.join("manifest.json"))?;
        check_export_identity(&request_data, &parse(&manifest)?)?;
        if existing.request_sha256() == request_digest
            && parse(&read(&dest)?)?["native_manifest_sha256"] == sha(&manifest)
        {
            return Ok(dest);
        }
        return Err("An evaluator with a different frozen request or native export already exists. Use a fresh run directory.".into());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let staging = base.join(format!("evaluator-build-{}-{stamp}", std::process::id()));
    fs::create_dir(&staging).map_err(|e| format!("Create evaluator staging directory: {e}"))?;
    let built = build_and_verify(&staging, export, &request_data, &request_digest);
    if let Err(e) = built {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    if let Err(e) = fs::rename(&staging, &directory) {
        let _ = fs::remove_dir_all(&staging);
        if let Ok(existing) = Evaluator::load(&dest)
            && existing.request_sha256() == request_digest
        {
            return Ok(dest);
        }
        return Err(format!("Publish verified evaluator: {e}"));
    }
    Ok(dest)
}

fn verify_rows(
    evaluator: &Evaluator,
    inputs: &[Value],
    results: &[Value],
) -> Result<Vec<Vec<u8>>, String> {
    if inputs.is_empty() || inputs.len() != results.len() {
        return Err("Native reference input/output row count mismatch.".into());
    }
    let mut observations = Vec::with_capacity(inputs.len());
    for (i, (input, output)) in inputs.iter().zip(results).enumerate() {
        let mut raw = Vec::with_capacity(evaluator.input_bytes());
        for head in input["inputs_hex"]
            .as_array()
            .ok_or("Missing public parity inputs_hex.")?
        {
            raw.extend(hex(head
                .as_str()
                .ok_or("Expected hex for ordered Head input.")?)?);
        }
        let rows = output["rows"]
            .as_array()
            .filter(|r| r.len() == 1)
            .ok_or("Expected one native terminal row per observation.")?;
        evaluator
            .verify(&raw, &rows[0]["terminal"])
            .map_err(|e| format!("Native parity row {i}: {e}"))?;
        observations.push(raw);
    }
    Ok(observations)
}

fn build_and_verify(
    stage: &Path,
    export: &Path,
    request: &Value,
    request_digest: &str,
) -> Result<(), String> {
    let sums =
        String::from_utf8(read(&export.join("SHA256SUMS"))?).map_err(|_| "Invalid SHA256SUMS")?;
    let checked = |name: &str| -> Result<Vec<u8>, String> {
        let bytes = read(&export.join(name))?;
        let digest = sha(&bytes);
        if !sums
            .lines()
            .any(|line| line.trim_end() == format!("{digest}  {name}"))
        {
            return Err(format!("Native exporter checksum mismatch for {name}."));
        }
        Ok(bytes)
    };
    let header = checked("inference/c/graph.h")?;
    let source = checked("inference/c/graph.c")?;
    let manifest = checked("manifest.json")?;
    let vectors = checked("vectors/core-results.json")?;
    let m = parse(&manifest)?;
    check_export_identity(request, &m)?;
    let reference = parse(&vectors)?;
    let (raw_size, evidence_size) = layout(&header)?;
    if m["schema_version"] != NATIVE_MANIFEST
        || m["generator"] != "NATIVE_STATIC_C99_GRAPH_V1"
        || m["fitting_count"] != 0
        || reference["fitting_count"] != 0
        || number(&m, "raw_input_bytes")? != raw_size
        || number(&m, "evidence_bytes")? != evidence_size
    {
        return Err(
            "Expected a zero-fit static Forge graph with matching public manifest and header."
                .into(),
        );
    }
    let inputs = request["parity_input"]["rows"]
        .as_array()
        .ok_or("Missing native reference inputs.")?;
    let results = reference["rows"]
        .as_array()
        .ok_or("Missing native reference rows.")?;
    if inputs.is_empty()
        || inputs.len() != results.len()
        || inputs.len() != number(&m, "parity_rows")?
    {
        return Err("Native reference row counts disagree.".into());
    }
    for (name, data) in [("graph.h", &header), ("graph.c", &source)] {
        fs::write(stage.join(name), data).map_err(|e| format!("Stage generated {name}: {e}"))?;
    }
    let compiler = Command::new("cl.exe")
        .current_dir(stage)
        .args([
            "/nologo",
            "/std:c11",
            "/W4",
            "/WX",
            "/O2",
            "/MT",
            "/LD",
            "/TC",
            "graph.c",
            "/Fegraph.dll",
            "/link",
            "/MACHINE:X64",
            "/EXPORT:bt_graph_infer",
        ])
        .output()
        .map_err(|e| format!("Start cl.exe in a Visual Studio x64 Developer PowerShell: {e}"))?;
    if !compiler.status.success() {
        return Err(format!(
            "Generated graph compilation failed: {} {}",
            String::from_utf8_lossy(&compiler.stdout),
            String::from_utf8_lossy(&compiler.stderr)
        ));
    }
    let mut d = json!({"schema_version":DESCRIPTOR,"request_sha256":request_digest,"header_sha256":sha(&header),"source_sha256":sha(&source),
        "dll_sha256":sha(&read(&stage.join("graph.dll"))?),"native_manifest_sha256":sha(&manifest),"native_vectors_sha256":sha(&vectors),
        "model_identity":m["model_identity"],"input_bytes":raw_size,"evidence_bytes":evidence_size,"native_reference_rows":inputs.len()});
    let descriptor = stage.join("descriptor.json");
    let write = |data: &Value| {
        fs::write(
            &descriptor,
            serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("Write evaluator descriptor: {e}"))
    };
    write(&d)?;
    let evaluator = Evaluator::load(&descriptor)?;
    let observations = verify_rows(&evaluator, inputs, results)?;
    let mut timings = Vec::with_capacity(1000);
    for i in 0..1000 {
        let raw = &observations[i % observations.len()];
        let now = Instant::now();
        std::hint::black_box(evaluator.decide(raw)?);
        timings.push(now.elapsed().as_nanos() as u64);
    }
    timings.sort_unstable();
    d["in_process_ns"] =
        json!({"calls":timings.len(),"median":timings[499],"p95":timings[949],"max":timings[999]});
    write(&d)?;
    for name in ["graph.c", "graph.obj", "graph.lib", "graph.exp"] {
        let path = stage.join(name);
        if path.exists() {
            fs::remove_file(path)
                .map_err(|e| format!("Clean generated intermediate {name}: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_swapped_heads_or_another_native_graph() {
        let req = json!({"model":{"identity_sha256":"graph"},"heads":[{"identity_sha256":"a"},{"identity_sha256":"b"}]});
        let mut manifest = json!({"model_identity":"graph","ordered_heads":[{"ordinal":0,"head_identity":"a"},{"ordinal":1,"head_identity":"b"}]});
        assert!(check_export_identity(&req, &manifest).is_ok());
        manifest["ordered_heads"].as_array_mut().unwrap().swap(0, 1);
        assert!(check_export_identity(&req, &manifest).is_err());
        manifest["ordered_heads"].as_array_mut().unwrap().swap(0, 1);
        manifest["model_identity"] = json!("different-graph");
        assert!(check_export_identity(&req, &manifest).is_err());
    }
}
