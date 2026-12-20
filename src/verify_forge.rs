//! Compare a complete, causal game trace with fresh native frozen inference.
use std::{
    path::Path,
    time::{Duration, Instant},
};

use crate::{
    features::History,
    forge_play::ForgePolicy,
    game::{Action, Course, Game, LayoutFamily, Outcome, TICKS_PER_SECOND},
};

const REFERENCE_BATCH: usize = 64;
const MAX_TICKS: u32 = 600 * TICKS_PER_SECOND;

pub fn command(args: &[String]) -> Result<(), String> {
    let mut model = None;
    let mut forge_exe = None;
    let mut course = Course::TrainingFlats;
    let mut family = LayoutFamily::Development;
    let mut seed = 0;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .filter(|s| !s.starts_with("--"))
            .ok_or_else(|| format!("verify-forge requires a value after {flag}."))?;
        match flag.as_str() {
            "--model" => model = Some(Path::new(value)),
            "--forge-exe" => forge_exe = Some(Path::new(value)),
            "--seed" => {
                seed = value
                    .parse()
                    .map_err(|_| "Use an unsigned 64-bit --seed.")?
            }
            "--family" => {
                family = LayoutFamily::parse(value)
                    .ok_or("Choose development, validation, or holdout for --family.")?
            }
            "--course" => {
                course = Course::ALL
                    .into_iter()
                    .find(|c| c.slug() == value)
                    .ok_or_else(|| {
                        format!(
                            "Unknown course '{value}'. Choose {}.",
                            Course::ALL.map(Course::slug).join(", ")
                        )
                    })?
            }
            _ => return Err(format!("Unknown verify-forge option {flag}.")),
        }
    }
    let model = model.ok_or("verify-forge requires --model PATH to a frozen, packaged policy.")?;
    let mut compiled = ForgePolicy::load(model, forge_exe, false)?;
    let mut native = ForgePolicy::load(model, forge_exe, true)?;
    let mut game = Game::with_family(course, seed, family);
    let mut reference_game = game.clone();

    // Warm the evaluator before timing. The measured episode starts with a fresh history.
    let mut warm = History::default();
    for _ in 0..64 {
        compiled.decide(&mut warm, &game.observe())?;
    }
    let mut history = History::default();
    let mut rows = Vec::new();
    let mut requested = Vec::new();
    let mut latency = Vec::new();
    loop {
        let state = game.observe();
        if state.outcome != Outcome::Flying {
            break;
        }
        if state.tick >= MAX_TICKS {
            return Err(format!(
                "{} seed {seed} exceeded {MAX_TICKS} ticks.",
                course.name()
            ));
        }
        let start = Instant::now();
        let row = history.encode(&state);
        let output = compiled
            .decide_batch(std::slice::from_ref(&row))
            .map_err(|e| format!("Compiled Forge decision failed at tick {}: {e}", state.tick))?;
        let [action] = output.as_slice() else {
            return Err(format!(
                "Expected one compiled action at tick {}, got {}.",
                state.tick,
                output.len()
            ));
        };
        let elapsed = start.elapsed();
        rows.push(row);
        requested.push(*action);
        latency.push(elapsed);
        game.step(*action);
    }

    // Reference launches are outside the measured flight. Each accepted
    // prefix reaches the same state and history from the same seeded start.
    for (chunk, expected) in rows
        .chunks(REFERENCE_BATCH)
        .zip(requested.chunks(REFERENCE_BATCH))
    {
        let first = reference_game.observe().tick;
        let received = native.decide_batch(chunk).map_err(|e| {
            format!(
                "Native Forge failed for {} seed {seed}, starting at tick {first}: {e}",
                course.name()
            )
        })?;
        compare_actions(first, expected, &received)
            .map_err(|e| format!("{} / {} / seed {seed}: {e}", family.slug(), course.slug()))?;
        for action in received {
            reference_game.step(action);
        }
    }
    let end = game.observe();
    if reference_game.observe() != end {
        return Err("Native and compiled flights reached different terminal observations.".into());
    }
    print_timing(&mut latency);
    println!(
        "Forge full-round parity PASS | {} | {} | seed {} | {}/{} requested actions matched | {:?} | score {} | main {}% | turn {}%",
        game.family().slug(),
        course.slug(),
        seed,
        requested.len(),
        end.tick,
        end.outcome,
        end.score,
        end.fuel,
        end.turn_fuel
    );
    Ok(())
}

fn compare_actions(first: u32, compiled: &[Action], native: &[Action]) -> Result<(), String> {
    if native.len() != compiled.len() {
        return Err(format!(
            "Native Forge returned {} actions for {} feature rows at tick {first}.",
            native.len(),
            compiled.len()
        ));
    }
    for (i, (a, b)) in compiled.iter().zip(native).enumerate() {
        if a != b {
            return Err(format!(
                "Requested-action mismatch at tick {}: compiled {a:?}, native {b:?}. Check the frozen export, feature order, and evaluator package.",
                first + i as u32
            ));
        }
    }
    Ok(())
}

fn print_timing(samples: &mut [Duration]) {
    // A new game always starts flying and accumulates at least one sample.
    samples.sort_unstable();
    let n = samples.len();
    let median = (samples[(n - 1) / 2] + samples[n / 2]) / 2;
    let p95 = samples[(n * 95).div_ceil(100) - 1];
    let deadline = Duration::from_secs_f64(1.0 / f64::from(TICKS_PER_SECOND));
    let missed = samples.iter().filter(|&&d| d >= deadline).count();
    let micros = |d: Duration| d.as_secs_f64() * 1_000_000.0;
    println!(
        "Compiled decision timing | {n} flight ticks | feature preparation + inference | median {:.3} us | p95 {:.3} us | max {:.3} us | deadline misses {missed}/{n} at {} Hz",
        micros(median),
        micros(p95),
        micros(samples[n - 1]),
        TICKS_PER_SECOND
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mismatch_identifies_first_wrong_tick_and_rejects_short_replies() {
        let expected = [Action::Thrust, Action::RotateRight, Action::Coast];
        assert!(compare_actions(64, &expected, &expected).is_ok());
        let actual = [Action::Thrust, Action::RotateLeft, Action::Coast];
        assert!(
            compare_actions(64, &expected, &actual)
                .unwrap_err()
                .contains("tick 65")
        );
        assert!(compare_actions(64, &expected, &actual[..2]).is_err());
    }
}
