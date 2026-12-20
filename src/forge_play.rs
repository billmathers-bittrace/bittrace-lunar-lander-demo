//! Causal action selection using three frozen Forge binary terminal decisions.
use crate::{
    features::{FeatureRow, History, NAMES},
    forge_workspace::create_private,
    game::{Action, Observation, TICKS_PER_SECOND},
};
use bittrace_lunar_lander::evaluator::{Evaluator, VerifiedBundle, verified_bundle};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const COMPONENTS: [&str; 3] = ["main", "rotate", "right"];
const MAX_BYTES: usize = 16 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
static UNIQUE: AtomicU64 = AtomicU64::new(0);

fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("Open {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Read {}: {e}", path.display()))?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("{} exceeds {MAX_BYTES} bytes.", path.display()));
    }
    Ok(bytes)
}

fn read_json(path: &Path) -> Result<Value, String> {
    serde_json::from_slice(&read_bytes(path)?)
        .map_err(|e| format!("Invalid JSON in {}: {e}", path.display()))
}

fn model_path(parent: &Path, path: &Value, field: &str) -> Result<PathBuf, String> {
    let path = Path::new(
        path.as_str()
            .ok_or_else(|| format!("Missing model field {field}."))?,
    );
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!(
            "Expected a relative model package path for {field}."
        ));
    }
    Ok(parent.join(path))
}

struct FeatureGroups(Vec<Vec<usize>>);

impl FeatureGroups {
    fn parse(value: &Value) -> Result<Self, String> {
        let mut groups = Vec::new();
        for g in value
            .as_array()
            .ok_or("Model features must be groups of ordered feature names.")?
        {
            let mut indices = Vec::new();
            for feature in g
                .as_array()
                .ok_or("Expected an array of names per Forge Head.")?
            {
                let name = feature.as_str().ok_or("Expected a feature name.")?;
                indices.push(
                    NAMES
                        .iter()
                        .position(|&n| n == name)
                        .ok_or_else(|| format!("Model asks for unknown game feature '{name}'."))?,
                );
            }
            if indices.is_empty() {
                return Err("Empty feature group in model.".into());
            }
            groups.push(indices);
        }
        if groups.is_empty() {
            return Err("Model specifies no feature groups.".into());
        }
        Ok(Self(groups))
    }

    fn pack(&self, row: &FeatureRow, raw: &mut Vec<u8>) {
        raw.clear();
        for &i in self.0.iter().flatten() {
            raw.extend_from_slice(&i64::from(row[i]).to_le_bytes());
        }
    }

    fn native_input(&self, row: &FeatureRow) -> Value {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let inputs: Vec<String> = self
            .0
            .iter()
            .map(|g| {
                let mut hex = String::with_capacity(16 * g.len());
                for &i in g {
                    for b in i64::from(row[i]).to_le_bytes() {
                        hex.push(HEX[usize::from(b >> 4)] as char);
                        hex.push(HEX[usize::from(b & 15)] as char);
                    }
                }
                hex
            })
            .collect();
        json!({"inputs_hex":inputs})
    }
}

struct Workspace(PathBuf);

impl Workspace {
    fn create() -> Result<Self, String> {
        let parent = Path::new("runs-local");
        fs::create_dir_all(parent).map_err(|e| format!("Create reference run folder: {e}"))?;
        let parent = parent
            .canonicalize()
            .map_err(|e| format!("Resolve reference run folder: {e}"))?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = parent.join(format!(
            "reference-{}-{nonce}-{}",
            std::process::id(),
            UNIQUE.fetch_add(1, Ordering::Relaxed)
        ));
        create_private(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // Only this invocation's freshly created private run and its scratch children.
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct NativeGraph {
    request: Value,
    groups: FeatureGroups,
}

struct NativeReference {
    exe: PathBuf,
    work: Workspace,
    graphs: Vec<NativeGraph>,
}

impl NativeReference {
    fn infer(&self, rows: &[FeatureRow]) -> Result<Vec<Action>, String> {
        let decisions: Vec<Vec<bool>> = thread::scope(|scope| {
            let mut workers = Vec::new();
            for (i, graph) in self.graphs.iter().enumerate() {
                workers.push(scope.spawn(move || self.call(i, graph, rows)));
            }
            workers
                .into_iter()
                .map(|w| w.join().map_err(|_| "Forge reference worker stopped.")?)
                .collect::<Result<_, String>>()
        })?;
        Ok((0..rows.len())
            .map(|i| action(decisions[0][i], decisions[1][i], decisions[2][i]))
            .collect())
    }

    fn call(
        &self,
        index: usize,
        graph: &NativeGraph,
        rows: &[FeatureRow],
    ) -> Result<Vec<bool>, String> {
        let dir = self.work.0.join(COMPONENTS[index]);
        let output = dir.join("export");
        let mut req = graph.request.clone();
        req["output_directory"] = json!(
            output
                .to_str()
                .ok_or("Forge requires a Unicode output path.")?
        );
        req["parity_input"] =
            json!({"rows":rows.iter().map(|r| graph.groups.native_input(r)).collect::<Vec<_>>()});
        let input =
            serde_json::to_vec(&req).map_err(|e| format!("Serialize export request: {e}"))?;
        if input.len() > MAX_BYTES {
            return Err(
                "Reference input exceeds local request bound. Use fewer concurrent rounds.".into(),
            );
        }
        let request_file = dir.join("request.json");
        fs::write(&request_file, input).map_err(|e| format!("Write Forge input: {e}"))?;
        let reply = dir.join("reply.json");
        let stderr = dir.join("stderr.txt");
        let mut child = Command::new(&self.exe)
            .arg("export-model")
            .current_dir(&dir)
            .env("FORGE_EXECUTION_REQUEST_BYTES", MAX_BYTES.to_string())
            .stdin(File::open(&request_file).map_err(|e| e.to_string())?)
            .stdout(File::create(&reply).map_err(|e| e.to_string())?)
            .stderr(File::create(&stderr).map_err(|e| e.to_string())?)
            .spawn()
            .map_err(|e| format!("Start Forge export-model for {}: {e}", COMPONENTS[index]))?;
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if start.elapsed() < TIMEOUT => thread::sleep(Duration::from_millis(2)),
                other => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(match other {
                        Err(e) => format!("Wait for Forge: {e}"),
                        _ => format!(
                            "Forge export-model timed out after {} seconds.",
                            TIMEOUT.as_secs()
                        ),
                    });
                }
            }
        };
        if !status.success() {
            let mut message = String::new();
            for path in [&reply, &stderr] {
                if let Ok(f) = File::open(path) {
                    let _ = f.take(1024).read_to_string(&mut message);
                }
            }
            return Err(format!(
                "Forge export-model refused {} ({status}): {}",
                COMPONENTS[index],
                message.trim()
            ));
        }
        let out = read_json(&output.join("vectors/core-results.json"))?;
        let decisions = parse_decisions(&out, rows.len())?;
        // Export requires an absent destination on every call.
        fs::remove_dir_all(&output)
            .map_err(|e| format!("Release own temporary export {}: {e}", output.display()))?;
        Ok(decisions)
    }
}

fn parse_decisions(out: &Value, count: usize) -> Result<Vec<bool>, String> {
    if out["fitting_count"].as_u64() != Some(0) {
        return Err("Forge response did not confirm frozen inference.".into());
    }
    let rows = out["rows"]
        .as_array()
        .ok_or("Missing reference result rows.")?;
    if rows.len() != count {
        return Err(format!(
            "Forge returned {} rows for {count} observations.",
            rows.len()
        ));
    }
    rows.iter()
        .map(|r| {
            let [item] = r["rows"].as_array().map(Vec::as_slice).unwrap_or_default() else {
                return Err("Expected one terminal result per input row.".into());
            };
            match item["terminal"]["decision"].as_str() {
                Some("TARGET") => Ok(true),
                Some("REFERENCE") => Ok(false),
                _ => {
                    Err("Unexpected Forge terminal decision. Expected TARGET or REFERENCE.".into())
                }
            }
        })
        .collect()
}

struct DeployedGraph {
    evaluator: Evaluator,
    features: FeatureGroups,
    raw: Vec<u8>,
}

impl DeployedGraph {
    fn decide(&mut self, row: &FeatureRow) -> Result<bool, String> {
        self.features.pack(row, &mut self.raw);
        self.evaluator.decide(&self.raw)
    }
}

enum Backend {
    Exported(Vec<DeployedGraph>),
    Reference(NativeReference),
}

pub struct ForgePolicy {
    backend: Backend,
    fingerprint: String,
}

fn action(main: bool, rotate: bool, right: bool) -> Action {
    Action::from_input(rotate && !right, rotate && right, main)
}

fn graph_bits(graphs: &mut [DeployedGraph], row: &FeatureRow) -> Result<u8, String> {
    let main = graphs[0].decide(row)?;
    let rotate = graphs[1].decide(row)?;
    let right = graphs[2].decide(row)?;
    Ok(u8::from(main) | (u8::from(rotate) << 1) | (u8::from(right) << 2))
}

pub(crate) fn action_from_bits(bits: u8) -> Action {
    action(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0)
}

fn exported_action(graphs: &mut [DeployedGraph], row: &FeatureRow) -> Result<Action, String> {
    graph_bits(graphs, row).map(action_from_bits)
}

pub(crate) fn verified_manifest(
    model: &Path,
) -> Result<(Value, String, usize, VerifiedBundle), String> {
    let bytes = read_bytes(model)?;
    let manifest: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Invalid policy manifest {}: {e}", model.display()))?;
    let fingerprint = format!("{:x}", Sha256::digest(&bytes));
    if manifest["schema_version"] != "bittrace.lander.forge_policy.v1" {
        return Err("Expected a bittrace.lander.forge_policy.v1 frozen policy manifest.".into());
    }
    let bundle = verified_bundle(model, &manifest)?;
    if bundle
        .digest_for("policy.json")
        .is_some_and(|pin| pin != fingerprint)
    {
        return Err("Policy manifest differs from the verified bundle.".into());
    }
    let columns=manifest["feature_count"].as_u64().and_then(|n|usize::try_from(n).ok()).filter(|&n|(1..=NAMES.len()).contains(&n))
            .ok_or("Policy needs the training feature_count. Regenerate its manifest with the matching feature contract.")?;
    let contract = if columns == NAMES.len() {
        crate::features::contract_sha256()
    } else {
        crate::features::contract_prefix_sha256(columns)
    };
    if manifest["feature_contract_sha256"].as_str() != Some(contract.as_str()) {
        return Err("The frozen policy feature contract differs from this game's encoded features. Select the matching build and model.".into());
    }
    Ok((manifest, fingerprint, columns, bundle))
}

impl ForgePolicy {
    pub fn exported_bits(&mut self, row: &FeatureRow) -> Result<u8, String> {
        match &mut self.backend {
            Backend::Exported(graphs) => graph_bits(graphs, row),
            Backend::Reference(_) => {
                Err("Board parity requires the verified deployed PC evaluators.".into())
            }
        }
    }

    pub fn load(model: &Path, forge_exe: Option<&Path>, reference: bool) -> Result<Self, String> {
        let (manifest, fingerprint, columns, bundle) = verified_manifest(model)?;
        if reference && bundle.runtime_only() {
            return Err("Native Forge reference replay needs the full frozen model bundle and export requests. Use the installed policy for Forge PC or AVR play.".into());
        }
        let parent = model.parent().unwrap_or_else(|| Path::new("."));
        let mut deployed = Vec::new();
        let mut graphs = Vec::new();
        for key in COMPONENTS {
            let spec = &manifest["models"][key];
            let groups =
                FeatureGroups::parse(&spec["features"]).map_err(|e| format!("{key}: {e}"))?;
            if groups.0.iter().flatten().any(|&i| i >= columns) {
                return Err(format!(
                    "{key}: selected feature falls outside the policy's pinned {columns}-column contract."
                ));
            }
            if reference {
                let request = read_json(&model_path(
                    parent,
                    &spec["export_request"],
                    "export_request",
                )?)?;
                if request["schema_version"] != "bittrace.forge.graph_export_request.v1"
                    || request["heads"].as_array().map(Vec::len) != Some(groups.0.len())
                {
                    return Err(format!(
                        "Incompatible frozen export request or group count for {key}."
                    ));
                }
                graphs.push(NativeGraph { request, groups });
            } else {
                let descriptor = model_path(
                    parent,
                    &spec["evaluator"],
                    "evaluator (prepare and verify this model package before live play)",
                )?;
                let request_digest = if bundle.runtime_only() {
                    None
                } else {
                    let request = model_path(parent, &spec["export_request"], "export_request")?;
                    Some(format!("{:x}", Sha256::digest(read_bytes(&request)?)))
                };
                let evaluator = Evaluator::load_pinned(
                    &descriptor,
                    bundle.digest_for(&format!("{key}/evaluator/descriptor.json")),
                )?;
                if request_digest
                    .as_deref()
                    .is_some_and(|digest| digest != evaluator.request_sha256())
                {
                    return Err(format!(
                        "{key}: deployed evaluator was built for a different frozen export request."
                    ));
                }
                let raw_len: usize = groups.0.iter().map(|g| g.len() * 8).sum();
                if evaluator.input_bytes() != raw_len {
                    return Err(format!(
                        "{key}: game features encode {raw_len} bytes, exported graph expects {}.",
                        evaluator.input_bytes()
                    ));
                }
                deployed.push(DeployedGraph {
                    evaluator,
                    features: groups,
                    raw: Vec::with_capacity(raw_len),
                });
            }
        }
        let backend = if reference {
            let exe = forge_exe
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("FORGE_EXE").map(PathBuf::from))
                .ok_or("Native reference requires --forge-exe PATH or FORGE_EXE.")?
                .canonicalize()
                .map_err(|e| format!("Resolve Forge executable: {e}"))?;
            let schema =
                crate::forge::discover(&exe, "export-schema", "bittrace.forge.export_request.v1")?;
            if schema["graph_export"]["schema_version"] != "bittrace.forge.graph_export_request.v1"
            {
                return Err("Forge does not advertise graph export reference inference.".into());
            }
            let work = Workspace::create()?;
            for name in COMPONENTS {
                create_private(&work.0.join(name))?;
            }
            Backend::Reference(NativeReference { exe, work, graphs })
        } else {
            Backend::Exported(deployed)
        };
        let policy = Self {
            backend,
            fingerprint,
        };
        println!("Forge policy SHA-256 {}", policy.fingerprint());
        Ok(policy)
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn decide_batch(&mut self, rows: &[FeatureRow]) -> Result<Vec<Action>, String> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        match &mut self.backend {
            Backend::Reference(native) => native.infer(rows),
            Backend::Exported(graphs) => rows
                .iter()
                .map(|row| exported_action(graphs, row))
                .collect(),
        }
    }

    pub fn decide(&mut self, history: &mut History, obs: &Observation) -> Result<Action, String> {
        let row = history.encode(obs);
        match &mut self.backend {
            Backend::Exported(graphs) => exported_action(graphs, &row),
            Backend::Reference(native) => Ok(native.infer(&[row])?[0]),
        }
    }

    pub fn verify_live_budget(&mut self, obs: &Observation) -> Result<(), String> {
        if !matches!(self.backend, Backend::Exported(_)) {
            return Err("Use the parity-verified deployed evaluator for live play; native export reference is available headless.".into());
        }
        let mut history = History::default();
        let mut samples = [Duration::ZERO; 256];
        for sample in &mut samples {
            let start = Instant::now();
            self.decide(&mut history, obs)?;
            *sample = start.elapsed();
        }
        let budget = Duration::from_secs_f64(1.0 / f64::from(TICKS_PER_SECOND));
        println!("{}", warm_budget_report(&mut samples, budget)?);
        Ok(())
    }
}

fn warm_budget_report(samples: &mut [Duration; 256], budget: Duration) -> Result<String, String> {
    samples.sort_unstable();
    let p95 = samples[(samples.len() * 95).div_ceil(100) - 1];
    let max = samples[samples.len() - 1];
    let missed = samples.len() - samples.partition_point(|&sample| sample < budget);
    let report = format!(
        "Forge warm decisions (features and three models): p95 {:.3} ms, max {:.3} ms, deadline misses {missed}/{} at {:.2} ms.",
        p95.as_secs_f64() * 1000.0,
        max.as_secs_f64() * 1000.0,
        samples.len(),
        budget.as_secs_f64() * 1000.0
    );
    if p95 >= budget {
        Err(format!(
            "{report} The 95th percentile missed the live tick budget. Use bench --mode forge or retry after reducing host load."
        ))
    } else {
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc_warmup_accepts_an_isolated_stall_but_rejects_slow_p95() {
        let budget = Duration::from_secs_f64(1.0 / 60.0);
        let mut samples = [Duration::from_micros(1); 256];
        samples[7] = Duration::from_millis(90);
        let report = warm_budget_report(&mut samples, budget).unwrap();
        assert!(report.contains("max 90.000 ms"));
        assert!(report.contains("deadline misses 1/256"));
        // Nearest-rank p95 is sample 244: twelve misses fit above that rank.
        samples[244..].fill(budget);
        assert!(warm_budget_report(&mut samples, budget).is_ok());
        samples[243] = budget;
        let error = warm_budget_report(&mut samples, budget).unwrap_err();
        assert!(error.contains("deadline misses 13/256"));
    }

    #[test]
    fn native_and_exported_inputs_use_the_same_head_order_and_signed_width() {
        let groups = FeatureGroups::parse(&json!([["vy", "dx_pad"], ["vy"]])).unwrap();
        let mut row = [0; NAMES.len()];
        row[NAMES.iter().position(|n| *n == "vy").unwrap()] = -2;
        row[NAMES.iter().position(|n| *n == "dx_pad").unwrap()] = 256;
        let inputs = groups.native_input(&row);
        assert_eq!(
            inputs,
            json!({"inputs_hex":["feffffffffffffff0001000000000000","feffffffffffffff"]})
        );
        let mut packed = Vec::new();
        groups.pack(&row, &mut packed);
        assert_eq!(
            packed,
            [
                (-2i64).to_le_bytes(),
                256i64.to_le_bytes(),
                (-2i64).to_le_bytes()
            ]
            .concat()
        );
        assert!(FeatureGroups::parse(&json!([["missing-feature"]])).is_err());
    }

    #[test]
    fn native_reply_requires_exact_count_frozen_status_and_binary_verdict() {
        let good =
            json!({"fitting_count":0,"rows":[{"rows":[{"terminal":{"decision":"REFERENCE"}}]}]});
        assert_eq!(parse_decisions(&good, 1).unwrap(), vec![false]);
        assert!(parse_decisions(&good, 2).is_err());
        let mut fitted = good.clone();
        fitted["fitting_count"] = json!(1);
        assert!(parse_decisions(&fitted, 1).is_err());
        let mut invalid = good;
        invalid["rows"][0]["rows"][0]["terminal"]["decision"] = json!("unknown");
        assert!(parse_decisions(&invalid, 1).is_err());
    }
}
