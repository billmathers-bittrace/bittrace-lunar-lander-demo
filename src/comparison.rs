use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::game::{Course, LayoutFamily, Observation, Outcome};

#[derive(Default)]
struct PairTotals {
    attempts: u64,
    both_landed: u64,
    rule_only: u64,
    forge_only: u64,
    score_delta: i64,
}

/// A paired row records two independent flights from the same starting layout.
/// A missing completion footer identifies a partial run after an I/O or policy error.
pub struct PairedReport {
    file: BufWriter<File>,
    totals: Vec<(Course, PairTotals)>,
}

impl PairedReport {
    pub fn create(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        let mut file = BufWriter::new(File::create_new(path).map_err(|e| {
            format!(
                "Cannot create {}: {e}. Choose a fresh path.",
                path.display()
            )
        })?);
        writeln!(file, "family,course,seed,rule_landed,forge_landed,rule_score,forge_score,rule_main_pct,forge_main_pct,rule_turn_pct,forge_turn_pct,rule_ticks,forge_ticks")
            .map_err(|e| e.to_string())?;
        Ok(Self {
            file,
            totals: Vec::new(),
        })
    }

    pub fn record(
        &mut self,
        course: Course,
        family: LayoutFamily,
        seed: u64,
        rule: &Observation,
        forge: &Observation,
    ) -> Result<(), String> {
        if rule.outcome == Outcome::Flying || forge.outcome == Outcome::Flying {
            return Err("Both players must finish the round before recording a pair.".into());
        }
        let r = rule.outcome == Outcome::Landed;
        let f = forge.outcome == Outcome::Landed;
        writeln!(
            self.file,
            "{},{},{},{},{},{},{},{},{},{},{},{},{}",
            family.slug(),
            course.slug(),
            seed,
            u8::from(r),
            u8::from(f),
            rule.score,
            forge.score,
            rule.fuel,
            forge.fuel,
            rule.turn_fuel,
            forge.turn_fuel,
            rule.tick,
            forge.tick
        )
        .map_err(|e| format!("Could not write paired result: {e}"))?;
        let idx = self
            .totals
            .iter()
            .position(|(c, _)| *c == course)
            .unwrap_or_else(|| {
                self.totals.push((course, PairTotals::default()));
                self.totals.len() - 1
            });
        let totals = &mut self.totals[idx].1;
        totals.attempts += 1;
        totals.both_landed += u64::from(r && f);
        totals.forge_only += u64::from(!r && f);
        totals.rule_only += u64::from(r && !f);
        totals.score_delta += i64::from(forge.score) - i64::from(rule.score);
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), String> {
        writeln!(
            self.file,
            "# complete,{} pairs",
            self.totals.iter().map(|(_, t)| t.attempts).sum::<u64>()
        )
        .and_then(|()| self.file.flush())
        .map_err(|e| format!("Could not finish paired report: {e}"))?;
        for (course, t) in self.totals {
            println!(
                "{} | {} pairs | both landed {} | Rule only {} | Forge only {} | neither {} | Forge minus Rule score per attempt {:+.2}",
                course.name(),
                t.attempts,
                t.both_landed,
                t.rule_only,
                t.forge_only,
                t.attempts - t.both_landed - t.rule_only - t.forge_only,
                t.score_delta as f64 / t.attempts as f64
            );
        }
        Ok(())
    }
}
