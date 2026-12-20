mod avr;
mod comparison;
mod dataset;
mod desktop;
mod features;
mod forge;
mod forge_play;
mod forge_workspace;
mod game;
mod high_scores;
mod render;
mod rule;
mod runner;
mod verify_avr;
mod verify_forge;

use std::{env, ffi::OsString, path::PathBuf, process::ExitCode};

use desktop::Mode;
use game::Course;

fn installed_policy() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let bin = exe.parent()?;
    // A portable copy keeps the model next to the game. Cargo puts the EXE
    // two directories below the checkout, beside its debug or release files.
    for relative in [
        "models/current/policy.json",
        "models-local/current/policy.json",
    ] {
        let portable = bin.join(relative);
        if portable.is_file() {
            return Some(portable);
        }
    }
    let target = bin.parent()?;
    if target.file_name()? != "target" {
        return None;
    }
    let project = target.parent()?;
    let model = project.join("models-local/current/policy.json");
    (project.join("Cargo.toml").is_file() && model.is_file()).then_some(model)
}

const HELP: &str = "\
BitTrace Lunar Lander

  bittrace-lunar-lander [play [--course SLUG] [--seed N] [--mode human|rule|forge|avr] [--model PATH] [--port PORT] [--record PATH]]
  bittrace-lunar-lander bench [--course SLUG] [--rounds N] [--seed N] [--family FAMILY]
  bittrace-lunar-lander record --out PATH [--course SLUG] [--seed N] [--family FAMILY]
  bittrace-lunar-lander dataset [--out DIR] [--train N] [--validation N]
  bittrace-lunar-lander replay PATH
  bittrace-lunar-lander check-forge [--forge-exe PATH | PATH]
  bittrace-lunar-lander verify-forge --model PATH [--course SLUG] [--seed N] [--family FAMILY] [--forge-exe PATH]
  bittrace-lunar-lander verify-avr --model PATH [--port PORT] [--course SLUG] [--seed N] [--family FAMILY] [--out FRESH.csv]

Courses: training-flats, crater-rim, needle-valley, switchback-basin
Benchmark families: development, validation, holdout
Forge benchmark: bench --mode forge --model PATH [--engine exported|reference] [--paired-out PATH]
Desktop: Tab cycles Human, Rule (PC), Forge (PC), Forge (AVR). AVR detects a connected
         Curiosity Nano, or accepts --port PORT. At a USB fault, R/Enter reconnects and
         resumes the flight. F selects Forge (PC) directly.
AVR headless: bench|record --mode avr --model PATH [--port PORT]
Controls: Enter launch, left/right apply torque, Up or Space thrust, R retry, Tab change player,
          1/2/3/4 course, N new layout, D start/stop demo, P pause, Esc exit.
Set FORGE_EXE to omit the executable path from check-forge.";

fn play(args: &[OsString]) -> Result<(), String> {
    let mut course = Course::TrainingFlats;
    let mut seed = 0;
    let mut mode = Mode::Human;
    let mut record = None;
    let mut model = None;
    let mut port = None;
    let mut forge_exe = None;
    let mut options = args.iter();
    while let Some(option) = options.next() {
        let flag = option.to_str().ok_or("Invalid play option")?;
        let value = options
            .next()
            .ok_or_else(|| format!("Missing value for {flag}"))?;
        match flag {
            "--course" => {
                course = Course::ALL
                    .into_iter()
                    .find(|entry| Some(entry.slug()) == value.to_str())
                    .ok_or("Unknown course. See --help for course names.")?;
            }
            "--mode" => {
                mode = match value.to_str() {
                    Some("human") => Mode::Human,
                    Some("rule") => Mode::Rule,
                    Some("forge") => Mode::Forge,
                    Some("avr") => Mode::ForgeAvr,
                    _ => return Err("Choose --mode human, rule, forge, or avr.".into()),
                };
            }
            "--seed" => {
                seed = value
                    .to_str()
                    .and_then(|n| n.parse().ok())
                    .ok_or("--seed requires an unsigned 64-bit integer")?;
            }
            "--record" => record = Some(PathBuf::from(value)),
            "--model" => model = Some(PathBuf::from(value)),
            "--port" => {
                port = Some(
                    value
                        .to_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or("--port requires a device name such as COM3 or /dev/ttyACM0.")?
                        .to_owned(),
                );
            }
            "--forge-exe" => forge_exe = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown play option {flag}. See --help.")),
        }
    }
    let pilots = desktop::PilotConfig {
        model: model.or_else(installed_policy),
        forge_exe,
        port,
    };
    desktop::play(course, seed, mode, record.as_deref(), pilots)
}

fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let command = args.next().unwrap_or_else(|| "play".into());
    let args: Vec<_> = args.collect();
    match command.to_str() {
        Some("play") => play(&args),
        Some("check-forge") => forge::check(&args),
        Some(
            name @ ("bench" | "record" | "replay" | "dataset" | "verify-forge" | "verify-avr"),
        ) => {
            let args = args
                .into_iter()
                .map(|arg| {
                    arg.into_string()
                        .map_err(|_| "Headless arguments must be valid Unicode".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            match name {
                "dataset" => dataset::command(&args),
                "verify-forge" => verify_forge::command(&args),
                "verify-avr" => verify_avr::command(&args),
                _ => runner::command(name, &args),
            }
        }
        Some("--help" | "-h" | "help") => {
            println!("{HELP}");
            Ok(())
        }
        _ => Err(format!(
            "Unknown command {}. See --help.",
            command.to_string_lossy()
        )),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("BitTrace Lunar Lander: {error}");
            ExitCode::FAILURE
        }
    }
}
