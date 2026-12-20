//! Replay one complete frozen PC flight on the attached arcade board, including
//! the direction decision on ticks when the rotation jet is off.
use crate::{
    avr::{AvrDecision, AvrPolicy, discover_port},
    features::{FeatureRow, History},
    forge_play::{ForgePolicy, action_from_bits},
    game::{Action, Course, Game, LayoutFamily, Observation, Outcome, TICKS_PER_SECOND},
};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Options<'a> {
    model: &'a Path,
    port: Option<&'a str>,
    course: Course,
    family: LayoutFamily,
    seed: u64,
    out: PathBuf,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self, String> {
        let (mut model, mut port, mut out) = (None, None, None);
        let mut course = Course::TrainingFlats;
        let mut family = LayoutFamily::Development;
        let mut seed = 0;
        let mut seen = HashSet::new();
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            if !seen.insert(flag) {
                return Err(format!("Duplicate verify-avr option {flag}."));
            }
            let value = args
                .next()
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or_else(|| format!("Missing value for {flag}."))?;
            match flag.as_str() {
                "--model" => model = Some(Path::new(value)),
                "--port" => port = Some(value.as_str()),
                "--out" => out = Some(PathBuf::from(value)),
                "--course" => {
                    course = Course::ALL
                        .into_iter()
                        .find(|c| c.slug() == value)
                        .ok_or_else(|| {
                            format!(
                                "Unknown course {value}. Choose {}.",
                                Course::ALL.map(Course::slug).join(", ")
                            )
                        })?
                }
                "--family" => {
                    family = LayoutFamily::parse(value)
                        .ok_or("Choose development, validation, or holdout for --family.")?
                }
                "--seed" => {
                    seed = value
                        .parse()
                        .map_err(|_| "Use an unsigned 64-bit --seed.")?
                }
                _ => return Err(format!("Unknown verify-avr option {flag}.")),
            }
        }
        let out = out.unwrap_or_else(|| {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            Path::new("runs-local").join(format!(
                "avr-parity-{}-{seed}-{stamp}-{}.csv",
                course.slug(),
                std::process::id()
            ))
        });
        Ok(Self {
            model: model.ok_or("verify-avr requires --model PATH to the frozen PC package.")?,
            port,
            course,
            family,
            seed,
            out,
        })
    }
}

struct Reference {
    ticks: Vec<(FeatureRow, u8)>,
    end: Observation,
}

fn reference(pc: &mut ForgePolicy, mut game: Game) -> Result<Reference, String> {
    let mut history = History::default();
    let mut ticks = Vec::new();
    loop {
        let state = game.observe();
        if state.outcome != Outcome::Flying {
            return Ok(Reference { ticks, end: state });
        }
        if state.tick >= 600 * TICKS_PER_SECOND {
            return Err("Frozen reference exceeded the ten-minute arcade round limit.".into());
        }
        let row = history.encode(&state);
        let bits = pc
            .exported_bits(&row)
            .map_err(|e| format!("PC model at tick {}: {e}", state.tick))?;
        if bits > 7 {
            return Err(format!(
                "PC model returned invalid button bits {bits} at tick {}.",
                state.tick
            ));
        }
        game.step(action_from_bits(bits));
        ticks.push((row, bits));
    }
}

fn compare(tick: u32, expected: u8, got: u8, reported: Action) -> Result<(), String> {
    if got != expected || reported != action_from_bits(expected) {
        Err(format!(
            "AVR parity mismatch at tick {tick}: PC bits {expected:03b} {:?}, board bits {got:03b} {reported:?} (right/rotate/main).",
            action_from_bits(expected)
        ))
    } else {
        Ok(())
    }
}

struct Trace {
    file: BufWriter<File>,
    prefix: String,
}

impl Trace {
    fn new(options: &Options<'_>, policy: &str, timer_hz: u32) -> Result<Self, String> {
        let path = &options.out;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)
                .map_err(|e| format!("Create trace directory {}: {e}", dir.display()))?;
        }
        let f = File::create_new(path)
            .map_err(|e| format!("Create {}: {e}. Choose a fresh --out path.", path.display()))?;
        let mut file = BufWriter::new(f);
        writeln!(file,"course,family,seed,policy_sha256,board_timer_hz,tick,pc_main,pc_rotate,pc_right,pc_action,avr_main,avr_rotate,avr_right,avr_action,applied_action,device_ns,round_trip_ns,status").map_err(|e|e.to_string())?;
        let prefix = format!(
            "{},{},{},{},{}",
            options.course.slug(),
            options.family.slug(),
            options.seed,
            policy,
            timer_hz
        );
        Ok(Self { file, prefix })
    }

    fn record(
        &mut self,
        tick: u32,
        wanted: u8,
        reply: Option<&AvrDecision>,
        applied: Option<Action>,
        status: &str,
    ) -> Result<(), String> {
        let f = &mut self.file;
        let mut write_row = || -> std::io::Result<()> {
            write!(
                f,
                "{},{},{},{},{},{:?},",
                self.prefix,
                tick,
                wanted & 1,
                (wanted >> 1) & 1,
                (wanted >> 2) & 1,
                action_from_bits(wanted)
            )?;
            if let Some(r) = reply {
                write!(
                    f,
                    "{},{},{},{:?},",
                    r.bits & 1,
                    (r.bits >> 1) & 1,
                    (r.bits >> 2) & 1,
                    r.action
                )?;
                if let Some(action) = applied {
                    write!(f, "{action:?}")?;
                }
                writeln!(
                    f,
                    ",{},{},{status}",
                    r.device_time.as_nanos(),
                    r.round_trip.as_nanos()
                )?;
            } else {
                writeln!(f, ",,,,,,,{status}")?;
            }
            if status != "match" {
                f.flush()?;
            }
            Ok(())
        };
        write_row().map_err(|e| format!("Write AVR step trace at tick {tick}: {e}"))
    }
}

#[derive(Debug, PartialEq)]
struct Timing {
    median: Duration,
    p95: Duration,
    max: Duration,
    over_budget: usize,
}

fn timing(samples: &mut [Duration]) -> Option<Timing> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    let n = samples.len();
    let a = samples[(n - 1) / 2];
    let b = samples[n / 2];
    let deadline = Duration::from_secs_f64(1.0 / f64::from(TICKS_PER_SECOND));
    Some(Timing {
        median: a + (b - a) / 2,
        p95: samples[(n * 95).div_ceil(100) - 1],
        max: samples[n - 1],
        over_budget: samples.iter().filter(|&&s| s >= deadline).count(),
    })
}

fn report_timing(label: &str, samples: &mut [Duration]) {
    if let Some(t) = timing(samples) {
        let us = |d: Duration| d.as_secs_f64() * 1_000_000.0;
        println!(
            "{label}: median {:.2} us, p95 {:.2} us, max {:.2} us; {}/{} at or above one game tick ({} Hz).",
            us(t.median),
            us(t.p95),
            us(t.max),
            t.over_budget,
            samples.len(),
            TICKS_PER_SECOND
        );
    }
}

pub fn command(args: &[String]) -> Result<(), String> {
    let opt = Options::parse(args)?;
    let port = discover_port(opt.port)?;
    let game = Game::with_family(opt.course, opt.seed, opt.family);
    let mut pc = ForgePolicy::load(opt.model, None, false)?;
    let reference = reference(&mut pc, game.clone())?;
    let mut board = AvrPolicy::connect(opt.model, &port)?;
    if board.fingerprint() != pc.fingerprint() {
        return Err(format!(
            "Connected AVR policy {} differs from frozen PC policy {}.",
            board.fingerprint(),
            pc.fingerprint()
        ));
    }
    let mut trace = Trace::new(&opt, pc.fingerprint(), board.timer_hz())?;
    println!(
        "AVR parity trace {} | {} | {} | seed {} | {} reference decisions | {port} | board timer {} Hz",
        opt.out.display(),
        opt.course.name(),
        opt.family.slug(),
        opt.seed,
        reference.ticks.len(),
        board.timer_hz()
    );

    let mut board_game = game;
    let mut device = Vec::with_capacity(reference.ticks.len());
    let mut transport = Vec::with_capacity(reference.ticks.len());
    for (i, (row, wanted)) in reference.ticks.iter().enumerate() {
        let tick = i as u32;
        let reply = match board.step_row(row) {
            Ok(reply) => reply,
            Err(e) => {
                trace.record(tick, *wanted, None, None, "link-error")?;
                return Err(format!(
                    "AVR reply failed at tick {tick}: {e}. Partial trace: {}.",
                    opt.out.display()
                ));
            }
        };
        if let Err(e) = compare(tick, *wanted, reply.bits, reply.action) {
            trace.record(tick, *wanted, Some(&reply), None, "mismatch")?;
            return Err(format!("{e} Trace: {}.", opt.out.display()));
        }
        let applied = board_game.step(reply.action);
        let last = i + 1 == reference.ticks.len();
        if last && board_game.observe() != reference.end {
            trace.record(tick, *wanted, Some(&reply), Some(applied), "state-mismatch")?;
            return Err(format!(
                "AVR actions produced a different terminal game state after tick {tick}."
            ));
        }
        trace.record(
            tick,
            *wanted,
            Some(&reply),
            Some(applied),
            if last { "complete" } else { "match" },
        )?;
        device.push(reply.device_time);
        transport.push(reply.round_trip);
    }
    let end = reference.end;
    println!(
        "Physical AVR matched all three PC model outputs on all {} ticks, {} button decisions. Final {:?}, {} points, {}% main fuel, {}% turn fuel.",
        reference.ticks.len(),
        reference.ticks.len() * 3,
        end.outcome,
        end.score,
        end.fuel,
        end.turn_fuel
    );
    report_timing("On-board compute", &mut device);
    report_timing("Host serial round trip", &mut transport);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unused_direction_bit_still_requires_exact_board_agreement() {
        assert_eq!(action_from_bits(0), action_from_bits(4));
        assert!(
            compare(93, 0, 4, Action::Coast)
                .unwrap_err()
                .contains("tick 93")
        );
        assert!(compare(8, 7, 7, Action::ThrustLeft).is_err());
        assert!(compare(8, 7, 7, Action::ThrustRight).is_ok());
    }

    #[test]
    fn timing_uses_midpoint_median_and_nearest_rank_p95() {
        let mut d = [20_000, 3, 1, 9].map(Duration::from_micros);
        assert_eq!(
            timing(&mut d),
            Some(Timing {
                median: Duration::from_micros(6),
                p95: Duration::from_micros(20_000),
                max: Duration::from_micros(20_000),
                over_budget: 1
            })
        );
        assert!(timing(&mut []).is_none());
    }

    #[test]
    fn board_verification_defaults_to_discovery_and_accepts_a_port_override() {
        let mut args = vec!["--model".to_owned(), "policy.json".to_owned()];
        assert_eq!(Options::parse(&args).unwrap().port, None);
        args.extend(["--port", "COM12", "--seed", "19"].map(str::to_owned));
        let opt = Options::parse(&args).unwrap();
        assert_eq!((opt.port, opt.seed), (Some("COM12"), 19));
        args.extend(["--course", "unknown"].map(str::to_owned));
        assert!(Options::parse(&args).is_err());
    }

    #[test]
    fn board_verification_requires_a_model_and_a_value_for_explicit_port() {
        let args = ["--port", "COM12"].map(str::to_owned);
        assert!(
            Options::parse(&args)
                .err()
                .unwrap()
                .contains("requires --model")
        );
        let mut args = vec!["--model".into(), "policy.json".into(), "--port".into()];
        assert_eq!(
            Options::parse(&args).err().unwrap(),
            "Missing value for --port."
        );
        args.extend(["--seed", "19"].map(str::to_owned));
        assert_eq!(
            Options::parse(&args).err().unwrap(),
            "Missing value for --port."
        );
    }
}
