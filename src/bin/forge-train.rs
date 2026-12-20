//! Train reproducible binary game policies using the public Windows CPU starter
//! workflow template. All inputs, native responses, and exports stay local.
#[path = "../forge_workspace.rs"]
mod forge_workspace;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;
const NAMES: [&str; 3] = ["main", "rotate", "right"];

fn groups(name: &str, attempt: usize) -> Vec<Vec<&'static str>> {
    if attempt >= 8 {
        let (primary, secondary, dynamics) = match (attempt >= 12, name) {
            (true, "main") => (
                vec!["score_pulse"],
                vec!["score_load", "score_lift_error", "phase"],
                vec!["score_ridge_margin", "dvy8", "main_fuel"],
            ),
            (true, "rotate") => (
                vec!["score_rate_abs", "spin_abs"],
                vec!["score_angle_excess", "turn_authority"],
                vec!["score_turn_cost", "score_spin_cost", "dtilt8"],
            ),
            (true, _) => (
                vec!["score_rate"],
                vec!["score_turn_cost", "score_angle_gap"],
                vec!["score_side_error", "spin", "dspin8"],
            ),
            (false, "main") => (
                vec!["pulse_margin"],
                vec!["pulse_margin_fast", "ridge_vy_error"],
                vec!["engine_load", "phase", "main_fuel"],
            ),
            (false, "rotate") => (
                vec!["tracking_rate_abs", "spin_abs"],
                vec!["torque_cost_abs", "angle_excess"],
                vec!["angular_stop_gap", "turn_fuel", "turn_authority"],
            ),
            _ => (
                vec!["tracking_rate"],
                vec!["tracking_rate_fast", "torque_cost"],
                vec!["capture_rate", "terrain_tilt_gap", "spin"],
            ),
        };
        return match attempt % 4 {
            0 => vec![primary],
            1 => vec![primary, secondary],
            2 => vec![primary, secondary, dynamics],
            _ => vec![secondary, dynamics],
        };
    }
    let views: [[&str; 4]; 3] = match name {
        "main" => [
            ["engine_load", "phase", "vy_error", "altitude"],
            ["main_authority", "gravity", "main_fuel", "dy8"],
            ["safety_height", "vx", "tilt", "spin"],
        ],
        "rotate" => [
            ["rate_gap_abs", "spin_abs", "tilt_gap_abs", "turn_authority"],
            ["turn_fuel", "altitude", "tilt", "spin"],
            ["dspin8", "dtilt8", "vx_error", "dx_pad"],
        ],
        _ => [
            ["rate_gap", "tilt_gap", "spin", "vx_error"],
            ["vx", "dx_pad", "dspin8", "dtilt8"],
            ["tilt", "side_demand", "lift_demand", "altitude"],
        ],
    };
    if attempt >= 4 {
        let (focus, ridge) = match name {
            "main" => (
                vec!["engine_load", "phase"],
                vec!["ridge_stop_margin", "vy_error"],
            ),
            "rotate" => (
                vec!["rate_gap_abs", "spin_abs"],
                vec!["tilt_gap_abs", "turn_authority"],
            ),
            _ => (vec!["rate_gap"], vec!["rate_gap_soft", "vx_error_fast"]),
        };
        return match attempt % 4 {
            0 => vec![focus],
            1 => vec![focus, ridge],
            2 => vec![vec![focus[0]], views[0][1..].to_vec()],
            _ => vec![focus, ridge, vec!["ahead_ballistic_margin", "dspin8"]],
        };
    }
    match attempt % 4 {
        0 => vec![views[0][..2].to_vec(), views[1].to_vec()],
        1 => views.into_iter().map(|g| g.to_vec()).collect(),
        2 => vec![vec![views[0][0]], views[0][1..].to_vec(), views[2].to_vec()],
        _ => vec![views[0].to_vec(), views[2][..2].to_vec()],
    }
}

fn load(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).map_err(|e| format!("Read {}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Parse {}: {e}", path.display()))
}

fn write(path: &Path, value: &Value) -> Result<()> {
    fs::write(path, serde_json::to_vec(value).map_err(|e| e.to_string())?)
        .map_err(|e| format!("Write {}: {e}", path.display()))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sign(object: &mut Value) -> Result<()> {
    object
        .as_object_mut()
        .ok_or("Invalid workflow template object")?
        .remove("identity_sha256");
    object["identity_sha256"] = json!(digest(
        &serde_json::to_vec(object).map_err(|e| e.to_string())?
    ));
    Ok(())
}

fn pinned(path: &Path) -> Result<Value> {
    let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
    Ok(json!({"file":path,"sha256":digest(&fs::read(&path).map_err(|e| e.to_string())?)}))
}

fn read_pinned(reference: &Value) -> Result<Value> {
    let path = Path::new(
        reference["file"]
            .as_str()
            .ok_or("Missing frozen artifact path")?,
    );
    if pinned(path)?["sha256"] != reference["sha256"] {
        return Err(format!(
            "Frozen artifact digest changed: {}",
            path.display()
        ));
    }
    load(path)
}

fn native(exe: &Path, dir: &Path, verb: &str, input: &Path) -> Result<Value> {
    let stdin = fs::File::open(input).map_err(|e| e.to_string())?;
    let request_bytes = stdin
        .metadata()
        .map_err(|e| e.to_string())?
        .len()
        .max(65_536);
    let reply = dir.join(format!("{verb}.json"));
    let stdout = fs::File::create(&reply).map_err(|e| e.to_string())?;
    let stderr = fs::File::create(dir.join(format!("{verb}.stderr"))).map_err(|e| e.to_string())?;
    let mut process = Command::new(exe)
        .env("FORGE_EXECUTION_REQUEST_BYTES", request_bytes.to_string())
        .arg(verb)
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|e| format!("Launch {verb}: {e}"))?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = process
            .try_wait()
            .map_err(|e| format!("Wait for {verb}: {e}"))?
        {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(1_200) {
            let _ = process.kill();
            let _ = process.wait();
            return Err(format!(
                "Forge {verb} exceeded 20 minutes; retained attempt in {}",
                dir.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let bytes = fs::read(reply).map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!(
            "{verb} refused in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&bytes)
                .chars()
                .take(1200)
                .collect::<String>()
        ));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid {verb} JSON: {e}"))
}

struct Example {
    id: String,
    labels: [i32; 3],
    features: Vec<i32>,
}

struct Data {
    names: HashMap<String, usize>,
    rows: Vec<Example>,
}

impl Data {
    fn read(path: &Path) -> Result<Self> {
        let contents =
            fs::read_to_string(path).map_err(|e| format!("Read {}: {e}", path.display()))?;
        let mut lines = contents.lines();
        let header: Vec<_> = lines.next().ok_or("Empty data table")?.split(',').collect();
        if header.get(..5) != Some(&["episode", "tick", "main", "rotate", "right"]) {
            return Err(format!("Unexpected header in {}", path.display()));
        }
        let mut rows = Vec::new();
        for (n, line) in lines.enumerate() {
            let fields: Vec<_> = line.split(',').collect();
            if fields.len() != header.len() {
                return Err(format!("Wrong column count on line {}", n + 2));
            }
            let numbers = fields[2..]
                .iter()
                .map(|s| s.parse::<i32>().map_err(|e| format!("Row {}: {e}", n + 2)))
                .collect::<Result<Vec<_>>>()?;
            rows.push(Example {
                id: format!("{}-{}", fields[0], fields[1]),
                labels: [numbers[0], numbers[1], numbers[2]],
                features: numbers[3..].to_vec(),
            });
        }
        let names = header[5..]
            .iter()
            .enumerate()
            .map(|(i, k)| (k.to_string(), i))
            .collect();
        Ok(Self { names, rows })
    }

    fn selected(
        &self,
        label: usize,
        seed: u64,
        pairs: usize,
        weight_recovery: bool,
    ) -> Result<Vec<&Example>> {
        let mut sides = [Vec::new(), Vec::new()];
        let mut random = seed;
        for row in &self.rows {
            if label == 2 && row.labels[1] != 1 {
                continue;
            }
            if let Ok(side @ 0..=1) = usize::try_from(row.labels[label]) {
                let difficult = weight_recovery
                    && ["altitude", "ridge_clearance"].iter().any(|name| {
                        self.names
                            .get(*name)
                            .is_some_and(|index| row.features[*index] < 50)
                    });
                // Favor the last part of an approach and tight terrain clearance
                // without duplicating examples or changing the natural dev draw.
                let priority = next(&mut random) / if difficult { 3 } else { 1 };
                sides[side].push((priority, row));
            }
        }
        for side in &mut sides {
            side.sort_unstable_by_key(|e| e.0);
        }
        let take = sides[0].len().min(sides[1].len()).min(pairs);
        if take < 4 {
            return Err(format!(
                "Need at least four examples per role for {}",
                NAMES[label]
            ));
        }
        Ok((0..take)
            .flat_map(|i| [sides[0][i].1, sides[1][i].1])
            .collect())
    }

    fn input(&self, row: &Example, names: &[&str]) -> Result<String> {
        let mut hex = String::new();
        for name in names {
            let idx = self
                .names
                .get(*name)
                .ok_or_else(|| format!("Feature {name} missing from data"))?;
            use std::fmt::Write as _;
            for byte in i64::from(row.features[*idx]).to_le_bytes() {
                write!(hex, "{byte:02x}").expect("String write");
            }
        }
        Ok(hex)
    }
}

fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut x = *state;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

struct Experiment {
    exe: PathBuf,
    dir: PathBuf,
    template: Value,
    train: Data,
    dev: Data,
}

fn resources(
    stage: &mut Value,
    population: usize,
    generations: usize,
    inputs: usize,
    rows: usize,
) -> Result<()> {
    let r = &mut stage["resources"];
    r["candidate_limit"] = json!(population * generations);
    r["generation_limit"] = json!(generations);
    r["population_size"] = json!(population);
    r["max_inputs"] = json!(inputs);
    r["max_rows_per_split"] = json!(rows);
    r["max_history_bytes"] = json!(2_147_483_648u64);
    r["max_aggregate_evidence_bytes"] = json!(2_147_483_648u64);
    r["max_wall_seconds"] = json!(180);
    r["max_cpu_seconds"] = json!(150);
    sign(r)
}

impl Experiment {
    fn fit(&self, label: usize, attempt: usize, seed: u64) -> Result<Value> {
        let name = NAMES[label];
        let dir = self.dir.join(format!("{name}-{attempt}"));
        forge_workspace::create_private(&dir)?;
        let mut random = seed.wrapping_add((label * 131 + attempt * 527) as u64);
        let seed = next(&mut random) as u32;
        let budgets = if attempt < 4 {
            [8, 12, 16]
        } else {
            [12, 16, 20]
        };
        let pop = budgets[(next(&mut random) % 3) as usize];
        let generations = budgets[(next(&mut random) % 3) as usize];
        let views = groups(name, attempt);
        let tr = self.train.selected(
            label,
            u64::from(seed),
            if attempt < 4 { 128 } else { 384 },
            attempt >= 4,
        )?;
        let dev = self
            .dev
            .selected(label, 740_911 + label as u64, 96, false)?;
        let row_limit = tr.len().max(dev.len());
        let mut workflow = self.template.clone();
        let identity = digest(format!("Arcade observation and action {name} v1").as_bytes());
        workflow["customer"] =
            json!({"customer":"BitTrace Lunar Lander","rights":"SYNTHETIC_NO_CUSTOMER_DATA"});
        workflow["dataset_version"] = json!("arcade-observations-v1");
        workflow["roles"]["target_label"] = json!(format!("apply-{name}"));
        workflow["roles"]["reference_label"] = json!(format!("release-{name}"));
        workflow["roles"]["physical_role"] = json!(identity);
        workflow["workspace"] = json!(fs::canonicalize(&dir).map_err(|e| e.to_string())?);
        workflow["workflow_id"] = json!("evolution");
        let mut heads = Vec::new();
        let mut lesos = Vec::new();
        for (i, features) in views.iter().enumerate() {
            let id = format!("view{i}");
            let implementation = digest(features.join(",").as_bytes());
            let sensor = digest(format!("Game telemetry: {}", features.join(",")).as_bytes());
            let mut head = self.template["heads"][0].clone();
            head["resources"]["max_rows_per_split"] = json!(row_limit);
            sign(&mut head["resources"])?;
            head["id"] = json!(id);
            let plan = &mut head["plan"];
            plan["head_id"] = json!(id);
            plan["sensor"]["identity"] = json!(sensor);
            plan["sensor"]["channel"] = json!(format!("arcade-{id}"));
            plan["representation"]["feature_count"] = json!(features.len());
            plan["representation"]["source_implementation"] = json!(implementation);
            plan["feature_order"] = json!(features);
            let count = features.len();
            let bits: Vec<usize> = (0..count)
                .map(|i| 64 / count + usize::from(i < 64 % count))
                .collect();
            plan["encoding"]["bits_per_feature"] = json!(bits);
            sign(plan)?;
            let plan_hash = plan["identity_sha256"].clone();
            for (split, data, chosen, key) in [
                ("TRAIN", &self.train, &tr, "train_file"),
                ("DEVELOPMENT", &self.dev, &dev, "development_file"),
            ] {
                let mut rows = Vec::with_capacity(chosen.len());
                for (index, row) in chosen.iter().enumerate() {
                    rows.push(json!({
                        "eligible": true,
                        "input_hex": data.input(row,features)?,
                        "origin_id": format!("{split}-{}",row.id),
                        "role": if row.labels[label]==1 { "TARGET" } else { "REFERENCE" },
                        "row_id": format!("{split}-{index}")
                    }));
                }
                let mut batch = json!({
                    "head_plan": plan_hash,
                    "rows": rows,
                    "schema_version": "bittrace.forge.head_source_batch.v1",
                    "sensor": sensor,
                    "split_class": split
                });
                sign(&mut batch)?;
                let file = dir.join(format!("{id}-{split}.json"));
                write(&file, &batch)?;
                head[key] = pinned(&file)?;
            }
            resources(&mut head["column"], pop, generations, 1, row_limit)?;
            let search = &mut head["column"]["search"];
            if attempt >= 8 {
                search["allowed_k"] = if attempt.is_multiple_of(2) {
                    json!([1, 2, 3])
                } else {
                    json!([1, 2, 3, 5])
                };
                search["allowed_primitives"] = json!(["AND", "IDENTITY", "NOT", "XOR"]);
                search["crossover_probability"] = json!([2, 3]);
            }
            search["seed"] = json!(next(&mut random) as u32);
            search["population_size"] = json!(pop);
            search["generation_count"] = json!(generations);
            heads.push(head);
            let mut leso = self.template["lesos"][0].clone();
            if attempt >= 8 {
                leso["envelope"]["authorized_k_values"] = json!([1, 2, 3]);
            }
            leso["id"] = json!(format!("leso{i}"));
            leso["columns"] = json!([id]);
            leso["search"]["population_size"] = json!(pop);
            leso["search"]["generation_limit"] = json!(generations);
            leso["search"]["unique_candidate_limit"] = json!(pop * generations);
            leso["search"]["seed"] = json!(next(&mut random) as u32);
            resources(&mut leso, pop, generations, 2, row_limit)?;
            lesos.push(leso);
        }
        workflow["heads"] = json!(heads);
        workflow["lesos"] = json!(lesos);
        let eso = &mut workflow["eso"];
        if attempt >= 8 {
            eso["search"]["k_values"] = json!([1, 2, 3]);
        }
        eso["application_plan_identity"] = json!(digest(format!("arcade-{name}-v1").as_bytes()));
        eso["target_identity"] = json!(identity);
        eso["search"]["population_size"] = json!(pop);
        eso["search"]["generation_count"] = json!(generations);
        resources(eso, pop, generations, views.len().max(3), row_limit)?;
        let path = dir.join("workflow.json");
        write(&path, &workflow)?;
        println!(
            "{name} attempt {attempt} seed {seed} population {pop} x {generations} generations, {} heads",
            views.len()
        );
        let valid = native(&self.exe, &dir, "workflow-validate", &path)?;
        if valid["valid"] != true {
            return Err(format!("{name}: workflow validation refused"));
        }
        let size = native(&self.exe, &dir, "workflow-size", &path)?;
        if size["known_reservations_sufficient"] != true {
            return Err(format!(
                "{name}: insufficient reservations; see {}",
                dir.display()
            ));
        }
        let result = native(&self.exe, &dir, "workflow-run", &path)?;
        if result["state"] != "COMPLETED" {
            return Err(format!(
                "{name} did not complete full evolution in {}",
                dir.display()
            ));
        }
        let frozen_heads = result["head_models"]
            .as_array()
            .ok_or("Missing head_models")?
            .iter()
            .map(read_pinned)
            .collect::<Result<Vec<_>>>()?;
        let model = read_pinned(&result["terminal_model"])?;
        let mut parity = Vec::with_capacity(dev.len());
        for row in &dev {
            let inputs = views
                .iter()
                .map(|view| self.dev.input(row, view))
                .collect::<Result<Vec<_>>>()?;
            parity.push(json!({ "inputs_hex": inputs }));
        }
        let export = json!({
            "schema_version": "bittrace.forge.graph_export_request.v1",
            "heads": frozen_heads,
            "model": model,
            "parity_input": { "rows": parity },
            "resources": workflow["eso"]["resources"],
            "output_directory": fs::canonicalize(&dir).map_err(|e|e.to_string())?.join("export")
        });
        let proof = dir.join("export-request.json");
        write(&proof, &export)?;
        native(&self.exe, &dir, "export-model", &proof)?;
        let vectors = load(&dir.join("export/vectors/core-results.json"))?;
        let actual = vectors["rows"]
            .as_array()
            .ok_or("Missing export reference vectors")?;
        if vectors["fitting_count"] != 0 || actual.len() != dev.len() {
            return Err("Unexpected reference row count or refit".into());
        }
        let mut correct = 0;
        for (got, row) in actual.iter().zip(&dev) {
            let decision = got["rows"][0]["terminal"]["decision"]
                .as_str()
                .ok_or("Missing native decision")?;
            if !matches!(decision, "TARGET" | "REFERENCE") {
                return Err(format!("Unknown native decision {decision}"));
            }
            correct += usize::from((decision == "TARGET") == (row.labels[label] == 1));
        }

        let summary = json!({
            "export_request": format!("{name}-{attempt}/export-request.json"),
            "evaluator": format!("{name}-{attempt}/evaluator/descriptor.json"),
            "features": views, "attempt": attempt, "seed": seed,
            "population": pop, "generations": generations,
            "train_rows": tr.len(), "development_rows": dev.len(),
            "development_correct": correct, "terminal_sha256": result["terminal_model"]["sha256"]
        });
        write(&dir.join("metadata.json"), &summary)?;
        println!(
            "{name}-{attempt}: {correct}/{} balanced native development decisions",
            dev.len()
        );
        Ok(summary)
    }
}

fn run() -> Result<()> {
    let mut opts = HashMap::new();
    let mut args = env::args().skip(1);
    while let Some(key) = args.next() {
        if key == "--help" || key == "-h" {
            println!(
                "forge-train --template PATH --data DIR --out FRESH_DIR [--forge-exe PATH] [--start-attempt N] [--attempts N] [--seed N]\nUse the Windows CPU starter workflow.json. The data directory contains train.csv, development.csv and feature-contract.sha256."
            );
            return Ok(());
        }
        let value = args
            .next()
            .ok_or_else(|| format!("Missing value for {key}"))?;
        if opts.insert(key, value).is_some() {
            return Err("Duplicate option".into());
        }
    }
    let exe = opts
        .remove("--forge-exe")
        .map(PathBuf::from)
        .or_else(|| env::var_os("FORGE_EXE").map(PathBuf::from))
        .ok_or("Pass --forge-exe PATH or set FORGE_EXE")?;
    let template =
        load(Path::new(&opts.remove("--template").ok_or(
            "Pass --template <public Windows CPU starter workflow.json>",
        )?))?;
    let dir = PathBuf::from(
        opts.remove("--out")
            .ok_or("Pass --out <fresh local run directory>")?,
    );
    let data = PathBuf::from(
        opts.remove("--data")
            .unwrap_or_else(|| "data-local/forge".into()),
    );
    let attempts: usize = opts
        .remove("--attempts")
        .unwrap_or_else(|| "4".into())
        .parse()
        .map_err(|_| "Invalid attempt count")?;
    let seed: u64 = opts
        .remove("--seed")
        .unwrap_or_else(|| "7122026".into())
        .parse()
        .map_err(|_| "Invalid seed")?;
    let start: usize = opts
        .remove("--start-attempt")
        .unwrap_or_else(|| "0".into())
        .parse()
        .map_err(|_| "Invalid first attempt")?;
    if !opts.is_empty() || attempts == 0 || attempts > 100 || start > 1000 {
        return Err("Unknown option or invalid attempt budget".into());
    }
    let experiment = Arc::new(Experiment {
        exe,
        dir: dir.clone(),
        template,
        train: Data::read(&data.join("train.csv"))?,
        dev: Data::read(&data.join("development.csv"))?,
    });
    forge_workspace::create_private(&dir)?;
    let fingerprint = fs::read_to_string(data.join("feature-contract.sha256"))
        .map_err(|e| format!("Read encoder contract in {}: {e}", data.display()))?;
    let fingerprint = fingerprint.trim();
    if fingerprint.len() != 64 || !fingerprint.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid feature-contract.sha256".into());
    }
    write(
        &dir.join("experiment.json"),
        &json!({
            "train":pinned(&data.join("train.csv"))?,
            "development":pinned(&data.join("development.csv"))?,
            "forge":pinned(&experiment.exe)?,
            "feature_contract_sha256":fingerprint,
            "first_attempt":start,"attempts":attempts,"seed":seed,
            "sampling":"Balanced per output; attempts >=4 give close-ground/low-altitude examples three times the training weight. Uniform balanced development sample."
        }),
    )?;
    let mut best = vec![Value::Null; 3];
    for attempt in start..start + attempts {
        let jobs: Vec<_> = (0..3)
            .map(|label| {
                let e = Arc::clone(&experiment);
                std::thread::spawn(move || e.fit(label, attempt, seed))
            })
            .collect();
        let mut summaries = Vec::new();
        let mut errors = Vec::new();
        for (i, job) in jobs.into_iter().enumerate() {
            match job.join().map_err(|_| "Training worker stopped")? {
                Ok(summary) => summaries.push(summary),
                Err(error) => errors.push(format!("{}: {error}", NAMES[i])),
            }
        }
        if !errors.is_empty() {
            write(&dir.join(format!("failed-{attempt}.json")), &json!(errors))?;
            return Err(errors.join("\n"));
        }
        let manifest = |selected: &[Value]| {
            json!({
                "schema_version": "bittrace.lander.forge_policy.v1",
                "feature_contract_sha256": fingerprint,
                "feature_count": experiment.train.names.len(),
                "models": { "main": selected[0], "rotate": selected[1], "right": selected[2] }
            })
        };
        write(
            &dir.join(format!("candidate-{attempt}.json")),
            &manifest(&summaries),
        )?;
        for (i, s) in summaries.into_iter().enumerate() {
            if best[i].is_null()
                || s["development_correct"].as_u64() > best[i]["development_correct"].as_u64()
            {
                best[i] = s
            }
        }
        write(&dir.join("diagnostic-best.json"), &manifest(&best))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Forge training: {e}");
            ExitCode::FAILURE
        }
    }
}
