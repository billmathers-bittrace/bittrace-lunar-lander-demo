//! Compile the verified C99 graphs and the arcade UART firmware. No programmer I/O.
#[path = "../forge_workspace.rs"]
mod forge_workspace;

use bittrace_lunar_lander::evaluator::verify_policy_bundle;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

type Result<T> = std::result::Result<T, String>;

struct Options {
    policy: PathBuf,
    out: PathBuf,
    bin: Option<PathBuf>,
    dfp: Option<PathBuf>,
    forge: Option<OsString>,
    exports: Option<PathBuf>,
}

const HELP:&str = "forge-avr-build --out FRESH_DIRECTORY [--policy models-local/current/policy.json] [--toolchain AVR_GCC_BIN] [--device-pack AVR_Dx_DFP] [--forge-exe PATH | --exports DIRECTORY]
The compiler must target avr128da48. Use a current AVR GCC distribution or pass the matching Microchip device pack. Existing exports are located through the frozen request. --exports accepts <directory>/<main|rotate|right>/inference/c. FORGE_EXE can regenerate missing official exports.";

fn options() -> Result<Option<Options>> {
    let mut o = Options {
        policy: "models-local/current/policy.json".into(),
        out: PathBuf::new(),
        bin: None,
        dfp: None,
        forge: env::var_os("FORGE_EXE"),
        exports: None,
    };
    let mut args = env::args_os().skip(1);
    while let Some(key) = args.next() {
        if key == "--help" || key == "-h" {
            println!("{HELP}");
            return Ok(None);
        }
        let value = args
            .next()
            .ok_or_else(|| format!("Missing value for {}", key.to_string_lossy()))?;
        match key.to_str() {
            Some("--policy") => o.policy = value.into(),
            Some("--out") => o.out = value.into(),
            Some("--toolchain") => o.bin = Some(value.into()),
            Some("--device-pack") => o.dfp = Some(value.into()),
            Some("--forge-exe") => o.forge = Some(value),
            Some("--exports") => o.exports = Some(value.into()),
            _ => return Err(format!("Unknown option. {HELP}")),
        }
    }
    if o.out.as_os_str().is_empty() {
        return Err(HELP.into());
    }
    for path in [&mut o.bin, &mut o.dfp].into_iter().flatten() {
        *path = std::path::absolute(&*path).map_err(|e| e.to_string())?;
    }
    Ok(Some(o))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|e| format!("Read {}: {e}", path.display()))
}
fn write(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    fs::write(path, data).map_err(|e| format!("Write {}: {e}", path.display()))
}
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn json_file(path: &Path) -> Result<Value> {
    serde_json::from_slice(&read(path)?).map_err(|e| format!("Parse {}: {e}", path.display()))
}

fn run(cmd: &mut Command) -> Result<String> {
    let result = cmd
        .output()
        .map_err(|e| format!("Start {:?}: {e}", cmd.get_program()))?;
    if !result.status.success() {
        return Err(format!(
            "{cmd:?} failed ({}): {}{}",
            result.status,
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

fn tool(o: &Options, name: &str) -> Command {
    let file = format!("avr-{name}{}", env::consts::EXE_SUFFIX);
    Command::new(
        o.bin
            .as_ref()
            .map_or_else(|| PathBuf::from(&file), |bin| bin.join(&file)),
    )
}

fn gcc(o: &Options) -> Command {
    let mut cmd = tool(o, "gcc");
    cmd.args([
        "-mmcu=avr128da48",
        "-std=c99",
        "-Os",
        "-ffunction-sections",
        "-fdata-sections",
        "-fstack-usage",
    ]);
    if let Some(dfp) = &o.dfp {
        let dev = dfp.join("gcc/dev/avr128da48");
        cmd.arg(format!("-B{}/", dev.display()))
            .arg(format!("-I{}", dfp.join("include").display()));
    }
    cmd
}

fn graph_source(
    o: &Options,
    component: &Path,
    request: &mut Value,
    work: &Path,
    name: &str,
) -> Result<PathBuf> {
    if let Some(root) = &o.exports {
        return Ok(root.join(name).join("inference/c"));
    }
    if let Some(saved) = request["output_directory"].as_str() {
        let code = Path::new(saved).join("inference/c");
        if code.join("graph.c").is_file() {
            return Ok(code);
        }
    }
    let Some(exe) = &o.forge else {
        return Err(format!(
            "Missing original C99 export for {name}. Provide --forge-exe or --exports."
        ));
    };
    let output = fs::canonicalize(work)
        .map_err(|e| e.to_string())?
        .join(format!("{name}-native-export"));
    request["output_directory"] = json!(output);
    let req = work.join(format!("{name}-export-request.json"));
    let input = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    write(&req, &input)?;
    let result = run(Command::new(exe)
        .arg("export-model")
        .env(
            "FORGE_EXECUTION_REQUEST_BYTES",
            input.len().max(65_536).to_string(),
        )
        .stdin(Stdio::from(fs::File::open(req).map_err(|e| e.to_string())?)))?;
    write(&work.join(format!("{name}-export-response.json")), result)?;
    let vectors = read(&output.join("vectors/core-results.json"))?;
    if vectors != read(&component.join("native/vectors/core-results.json"))? {
        return Err(format!(
            "{name}: regenerated native reference vectors differ from freeze"
        ));
    }
    Ok(output.join("inference/c"))
}

fn compile_graph(
    o: &Options,
    base: &Path,
    work: &Path,
    source: &Path,
    policy: &Value,
    name: &str,
    features: &[&str],
) -> Result<Vec<PathBuf>> {
    let component = base.join(name);
    let descriptor = json_file(&component.join("evaluator/descriptor.json"))?;
    let expected = serde_json::to_value([features]).map_err(|e| e.to_string())?;
    if policy["models"][name]["features"] != expected
        || descriptor["input_bytes"] != features.len() * 8
    {
        return Err(format!(
            "{name}: frozen feature group differs from AVR protocol v1"
        ));
    }
    let request_bytes = read(&component.join("export-request.json"))?;
    let mut request: Value = serde_json::from_slice(&request_bytes).map_err(|e| e.to_string())?;
    let model_bytes = serde_json::to_vec(&request["model"]).map_err(|e| e.to_string())?;
    if descriptor["request_sha256"] != hash(&request_bytes)
        || policy["models"][name]["terminal_sha256"] != hash(&model_bytes)
    {
        return Err(format!(
            "{name}: source request or terminal identity differs from the frozen policy"
        ));
    }
    let code = graph_source(o, &component, &mut request, work, name)?;
    // Stage and compile these exact bytes so a changed export cannot be linked
    // between hash verification and compilation.
    let stage = work.join(name);
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let mut pins = Vec::new();
    for (file, field) in [("graph.c", "source_sha256"), ("graph.h", "header_sha256")] {
        let bytes = read(&code.join(file))?;
        if descriptor[field] != hash(&bytes) {
            return Err(format!(
                "{name}/{file} differs from the pinned Forge export"
            ));
        }
        write(&stage.join(file), bytes)?;
    }
    for (unit, object) in [
        (stage.join("graph.c"), "model"),
        (source.join("model_port.c"), "port"),
    ] {
        let mut cmd = gcc(o);
        for symbol in ["encode", "stage", "infer_heads", "infer"] {
            cmd.arg(format!("-Dbt_graph_{symbol}=bt_{name}_{symbol}"));
        }
        cmd.arg(format!("-DMODEL_DECISION=lander_{name}_decide"))
            .arg(format!("-DFEATURE_COUNT={}", features.len()))
            .arg("-I")
            .arg(&stage);
        if object == "port" {
            cmd.args(["-Wall", "-Wextra", "-Werror"]);
        }
        let obj = stage.join(format!("{object}.o"));
        run(cmd.arg("-c").arg(unit).arg("-o").arg(&obj))?;
        pins.push(obj);
    }
    Ok(pins)
}

/// Validate all data records and count precisely the addresses written by this
/// image, including any flash-mapped constants in separately located sections.
fn flash_usage(hex: &str) -> Result<usize> {
    let mut used = vec![false; 128 * 1024];
    let mut base = 0usize;
    let mut eof = false;
    for line in hex.lines() {
        let line = line.strip_prefix(':').ok_or("Invalid Intel HEX record")?;
        if !line.len().is_multiple_of(2) || !line.bytes().all(|c| c.is_ascii_hexdigit()) || eof {
            return Err("Malformed or trailing Intel HEX data".into());
        }
        let raw = (0..line.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&line[i..i + 2], 16).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>>>()?;
        if raw.len() < 5
            || raw.len() != usize::from(raw[0]) + 5
            || raw.iter().fold(0u8, |s, &b| s.wrapping_add(b)) != 0
        {
            return Err("Invalid Intel HEX checksum or record size".into());
        }
        let address = usize::from(u16::from_be_bytes([raw[1], raw[2]]));
        let length = usize::from(raw[0]);
        match (raw[3], length) {
            (0, _) => {
                let start = base + address;
                let slots = used
                    .get_mut(start..start + length)
                    .ok_or("HEX contains addresses outside AVR application flash")?;
                if slots.iter().any(|u| *u) {
                    return Err("Overlapping Intel HEX records".into());
                }
                slots.fill(true);
            }
            (1, 0) => eof = true,
            (kind @ (2 | 4), 2) => {
                base = usize::from(u16::from_be_bytes([raw[4], raw[5]]))
                    << if kind == 2 { 4 } else { 16 };
            }
            _ => return Err("Unexpected record in firmware HEX".into()),
        }
    }
    if !eof {
        return Err("Missing HEX end record".into());
    }
    Ok(used.into_iter().filter(|used| *used).count())
}

fn build(o: &Options) -> Result<()> {
    let policy_bytes = read(&o.policy)?;
    let policy: Value = serde_json::from_slice(&policy_bytes).map_err(|e| e.to_string())?;
    if policy["freeze"]["schema_version"] != "bittrace.lander.policy_freeze.v1" {
        return Err("Select a frozen policy.json with SHA256SUMS".into());
    }
    verify_policy_bundle(&o.policy, &policy)?;
    let digest = hash(&policy_bytes);
    let version = run(tool(o, "gcc").arg("--version"))?;
    forge_workspace::create_private(&o.out)?;
    // GCC's Windows subprocesses expect native drive paths, while Forge uses
    // canonical verbatim paths for its protected export destination.
    let work = std::path::absolute(&o.out).map_err(|e| e.to_string())?;
    let base = o.policy.parent().ok_or("Invalid policy path")?;
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("firmware");
    let mut objects = Vec::new();
    for (name, features) in [
        ("main", &["score_pulse"][..]),
        ("rotate", &["score_rate_abs", "spin_abs"]),
        ("right", &["score_rate"]),
    ] {
        objects.extend(compile_graph(
            o, base, &work, &source, &policy, name, features,
        )?);
    }
    let bytes = Sha256::digest(&policy_bytes);
    let values = bytes
        .iter()
        .map(|v| format!("0x{v:02x}"))
        .collect::<Vec<_>>()
        .join(",");
    write(
        &work.join("policy_identity.h"),
        format!("static const unsigned char policy_sha256[32] = {{{values}}};\n"),
    )?;
    let glue = work.join("arcade_avr.o");
    run(gcc(o)
        .args(["-Wall", "-Wextra", "-Werror", "-I"])
        .arg(&work)
        .arg("-c")
        .arg(source.join("arcade_avr.c"))
        .arg("-o")
        .arg(&glue))?;
    objects.push(glue);
    let elf = work.join("arcade.elf");
    run(gcc(o)
        .arg("-Wl,--gc-sections,-Map=arcade.map")
        .args(objects)
        .arg("-o")
        .arg(&elf)
        .current_dir(&work))?;
    let hex = work.join("arcade.hex");
    run(tool(o, "objcopy")
        .args([
            "-O",
            "ihex",
            "-R",
            ".eeprom",
            "-R",
            ".fuse",
            "-R",
            ".lock",
            "-R",
            ".signature",
            "-R",
            ".user_signatures",
        ])
        .arg(&elf)
        .arg(&hex))?;
    let hex_bytes = read(&hex)?;
    let flash = flash_usage(std::str::from_utf8(&hex_bytes).map_err(|e| e.to_string())?)?;
    let sections = run(tool(o, "size").arg("-A").arg(&elf))?;
    write(&work.join("sections.txt"), &sections)?;
    let mut sram = 0usize;
    for line in sections.lines() {
        let mut words = line.split_whitespace();
        if matches!(words.next(), Some(".data" | ".bss" | ".noinit")) {
            sram += words
                .next()
                .ok_or("Incomplete section table")?
                .parse::<usize>()
                .map_err(|e| e.to_string())?;
        }
    }
    if flash == 0 || sram >= 16_384 {
        return Err("Firmware exceeds board memory or has no flash content".into());
    }
    let report = json!({
        "device": "avr128da48", "compiler": version.lines().next(),
        "policy_sha256": digest, "hex_sha256": hash(&hex_bytes),
        "flash_image_bytes": flash, "static_sram_bytes": sram,
        "sram_after_statics_before_stack_bytes": 16384 - sram,
        "clock_hz": 24000000, "timer_hz": 375000, "baud": 115200
    });
    write(
        &work.join("build.json"),
        serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
    )?;
    println!("{}\n{report}", hex.display());
    Ok(())
}

fn main() -> ExitCode {
    match options().and_then(|o| o.as_ref().map_or(Ok(()), build)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("AVR firmware build: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::flash_usage;

    #[test]
    fn counts_high_flash_constants_and_rejects_nonflash_or_corrupt_records() {
        let hex = ":0100000000FF\n:020000040001F9\n:01800000AAD5\n:00000001FF";
        assert_eq!(flash_usage(hex).unwrap(), 2);
        assert!(flash_usage(&hex.replace("0001F9", "00807A")).is_err());
        assert!(flash_usage(&hex.replace("AAD5", "AAC5")).is_err());
    }
}
