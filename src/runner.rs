use std::{
    fmt::Write as _,
    fs::{self, File},
    io::{Read, Write as _},
    path::{Path, PathBuf},
};

use crate::{
    avr::{AvrDecision, AvrPolicy, discover_port},
    comparison::PairedReport,
    features::{FeatureRow, History},
    forge_play::ForgePolicy,
    game::{Action, Course, Game, LayoutFamily, Observation, Outcome},
    rule,
};

const VERSION: &str = "bittrace-lunar-lander-replay,5";
const V4: &str = "bittrace-lunar-lander-replay,4";
const V4_COLUMNS: &str = "tick,x,y,vx,vy,angle_deg,spin_deg_s,pad_left,pad_right,pad_y,gravity,main_fuel_pct,turn_fuel_pct,mass,score,outcome,requested_action";
const COLUMNS: &str = "tick,x,y,vx,vy,angle_deg,spin_deg_s,pad_left,pad_right,pad_y,gravity,main_fuel_pct,turn_fuel_pct,mass,score,ground_clearance,ahead_clearance,ridge_clearance,ridge_distance,outcome,requested_action";
const MAX_TICKS: usize = 36_000;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ROUNDS: u32 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Player {
    Human,
    Rule,
    Forge,
    ForgeAvr,
}

impl Player {
    fn slug(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Rule => "rule-pc",
            Self::Forge => "forge-pc",
            Self::ForgeAvr => "forge-avr",
        }
    }

    fn parse(slug: &str) -> Result<Self, String> {
        match slug {
            "human" => Ok(Self::Human),
            "rule-pc" => Ok(Self::Rule),
            "forge-pc" => Ok(Self::Forge),
            "forge-avr" => Ok(Self::ForgeAvr),
            _ => Err(format!("Unknown replay player '{slug}'.")),
        }
    }
}

fn course_from_slug(slug: &str) -> Result<Course, String> {
    Course::ALL
        .into_iter()
        .find(|course| course.slug() == slug)
        .ok_or_else(|| {
            format!(
                "Unknown course '{slug}'. Choose one of {}.",
                Course::ALL.map(|c| c.slug()).join(", ")
            )
        })
}

fn action_name(action: Action) -> &'static str {
    match action {
        Action::Coast => "coast",
        Action::RotateLeft => "rotate-left",
        Action::RotateRight => "rotate-right",
        Action::Thrust => "thrust",
        Action::ThrustLeft => "thrust-left",
        Action::ThrustRight => "thrust-right",
    }
}

fn action_from_name(name: &str) -> Result<Action, String> {
    [
        Action::Coast,
        Action::RotateLeft,
        Action::RotateRight,
        Action::Thrust,
        Action::ThrustLeft,
        Action::ThrustRight,
    ]
    .into_iter()
    .find(|&action| action_name(action) == name)
    .ok_or_else(|| format!("Unknown replay action '{name:.32}'."))
}

fn state_row(o: &Observation, action: &str, legacy: bool) -> String {
    let result = match o.outcome {
        Outcome::Flying => "flying".into(),
        Outcome::Landed => "landed".into(),
        Outcome::Crashed(reason) => format!("crashed-{}", reason.label().replace([',', '"'], "-")),
    };
    let mut row = format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        o.tick,
        o.x,
        o.y,
        o.vx,
        o.vy,
        o.angle,
        o.spin,
        o.pad_left,
        o.pad_right,
        o.pad_y,
        o.gravity,
        o.fuel,
        o.turn_fuel,
        o.mass,
        o.score,
    );
    if !legacy {
        write!(
            row,
            ",{},{},{},{}",
            o.ground_clearance, o.ahead_clearance, o.ridge_clearance, o.ridge_distance
        )
        .unwrap();
    }
    write!(row, ",{result},{action}").unwrap();
    row
}

fn run_rule(
    course: Course,
    seed: u64,
    family: LayoutFamily,
    mut on_action: impl FnMut(Action),
) -> Result<Observation, String> {
    let mut game = Game::with_family(course, seed, family);
    for _ in 0..MAX_TICKS {
        let action = rule::decide(&game.observe());
        on_action(action);
        game.step(action);
        let state = game.observe();
        if state.outcome != Outcome::Flying {
            return Ok(state);
        }
    }
    Err(format!(
        "{} seed {seed} exceeded {MAX_TICKS} ticks.",
        course.name()
    ))
}

fn encode_round(
    course: Course,
    seed: u64,
    family: LayoutFamily,
    player: Player,
    actions: &[Action],
) -> Result<String, String> {
    if actions.len() > MAX_TICKS {
        return Err(format!("A round can contain at most {MAX_TICKS} actions."));
    }
    let mut log = format!(
        "{VERSION}\nfamily,{}\ncourse,{}\nseed,{seed}\nplayer,{}\n{COLUMNS}\n",
        family.slug(),
        course.slug(),
        player.slug()
    );
    let mut game = Game::with_family(course, seed, family);
    for &action in actions {
        let state = game.observe();
        if state.outcome != Outcome::Flying {
            return Err(format!("Action after round ended at tick {}.", state.tick));
        }
        writeln!(log, "{}", state_row(&state, action_name(action), false)).unwrap();
        game.step(action);
    }
    let end = game.observe();
    if end.outcome == Outcome::Flying {
        return Err(format!("Round still in flight at tick {}.", end.tick));
    }
    writeln!(log, "{}", state_row(&end, "end", false)).unwrap();
    Ok(log)
}

pub fn save_round(
    path: &Path,
    course: Course,
    seed: u64,
    player: Player,
    actions: &[Action],
) -> Result<(), String> {
    save_round_in_family(
        path,
        course,
        seed,
        LayoutFamily::Development,
        player,
        actions,
    )
}

pub fn save_round_in_family(
    path: &Path,
    course: Course,
    seed: u64,
    family: LayoutFamily,
    player: Player,
    actions: &[Action],
) -> Result<(), String> {
    let log = encode_round(course, seed, family, player, actions)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    let mut file = File::create_new(path).map_err(|e| {
        format!(
            "Cannot create {}: {e}. Choose a fresh output filename.",
            path.display()
        )
    })?;
    file.write_all(log.as_bytes())
        .and_then(|()| file.flush())
        .map_err(|e| {
            format!(
                "Could not finish writing {}: {e}. The recording is incomplete.",
                path.display()
            )
        })
}

fn verify_log(log: &str) -> Result<(Course, u64, Player, Observation, LayoutFamily), String> {
    let mut lines = log.lines();
    let legacy = match lines.next() {
        Some(VERSION) => false,
        Some(V4) => true,
        Some("bittrace-lunar-lander-replay,1") => {
            return Err("Version 1 uses the earlier steering and braking physics. Record a new round with this build.".into());
        }
        Some("bittrace-lunar-lander-replay,2") => {
            return Err("Version 2 predates angular inertia and the current scoring rules. Record a new round with this build.".into());
        }
        Some("bittrace-lunar-lander-replay,3") => {
            return Err("Version 3 predates separate attitude-jet fuel and fuel-dependent mass. Record a new round with this build.".into());
        }
        _ => return Err("Unsupported replay format. This build reads versions 4 and 5.".into()),
    };
    fn field<'a>(line: Option<&'a str>, key: &str) -> Result<&'a str, String> {
        line.and_then(|v| v.strip_prefix(key))
            .filter(|v| !v.is_empty() && v.len() < 100)
            .ok_or_else(|| format!("Missing or invalid replay field '{key}'."))
    }
    let family =
        LayoutFamily::parse(field(lines.next(), "family,")?).ok_or("Unknown layout family.")?;
    let course = course_from_slug(field(lines.next(), "course,")?)?;
    if legacy && (family != LayoutFamily::Development || course == Course::SwitchbackBasin) {
        return Err("Version 4 covers the original three development courses.".into());
    }
    let seed = field(lines.next(), "seed,")?
        .parse::<u64>()
        .map_err(|_| "Invalid replay seed.")?;
    let player = Player::parse(field(lines.next(), "player,")?)?;
    if lines.next() != Some(if legacy { V4_COLUMNS } else { COLUMNS }) {
        return Err("Replay telemetry columns do not match this version.".into());
    }
    let mut game = Game::with_family(course, seed, family);
    for _ in 0..=MAX_TICKS {
        let state = game.observe();
        let line = lines
            .next()
            .ok_or_else(|| format!("Truncated replay at tick {}.", state.tick))?;
        if line.len() > 512 {
            return Err(format!("Oversized replay row at tick {}.", state.tick));
        }
        let action = line
            .rsplit_once(',')
            .map(|(_, a)| a)
            .ok_or_else(|| format!("Malformed row at tick {}.", state.tick))?;
        if state_row(&state, action, legacy) != line {
            return Err(format!(
                "Replay diverged at tick {}. Check the recording and game version.",
                state.tick
            ));
        }
        if state.outcome != Outcome::Flying {
            if action != "end" || lines.next().is_some() {
                return Err(format!(
                    "Expected exactly one terminal row at tick {}.",
                    state.tick
                ));
            }
            return Ok((course, seed, player, state, family));
        }
        game.step(action_from_name(action)?);
    }
    Err(format!("Replay exceeded {MAX_TICKS} ticks."))
}

struct Options {
    course: Option<Course>,
    seed: u64,
    rounds: u32,
    out: Option<String>,
    family: LayoutFamily,
    player: Player,
    model: Option<PathBuf>,
    forge_exe: Option<PathBuf>,
    reference: bool,
    paired_out: Option<PathBuf>,
    port: Option<String>,
}

fn options(name: &str, args: &[String]) -> Result<Options, String> {
    let mut config = Options {
        course: None,
        seed: 0,
        rounds: 64,
        out: None,
        family: LayoutFamily::Development,
        player: Player::Rule,
        model: None,
        forge_exe: None,
        reference: false,
        paired_out: None,
        port: None,
    };
    let mut seen = Vec::new();
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if seen.contains(&flag) {
            return Err(format!("Repeated option {flag}."));
        }
        seen.push(flag);
        let value = args
            .next()
            .ok_or_else(|| format!("{flag} requires a value."))?;
        match flag.as_str() {
            "--course" => config.course = Some(course_from_slug(value)?),
            "--family" => {
                config.family = LayoutFamily::parse(value)
                    .ok_or("Choose development, validation, or holdout.")?
            }
            "--mode" => {
                config.player = match value.as_str() {
                    "rule" => Player::Rule,
                    "forge" => Player::Forge,
                    "avr" => Player::ForgeAvr,
                    _ => return Err("Headless mode must be rule, forge, or avr.".into()),
                }
            }
            "--model" => config.model = Some(value.into()),
            "--forge-exe" => config.forge_exe = Some(value.into()),
            "--port" => config.port = Some(value.clone()),
            "--paired-out" if name == "bench" => config.paired_out = Some(value.into()),
            "--engine" => {
                config.reference = match value.as_str() {
                    "reference" => true,
                    "exported" => false,
                    _ => return Err("Choose --engine exported or --engine reference.".into()),
                }
            }
            "--seed" => {
                config.seed = value
                    .parse()
                    .map_err(|_| "Seed must be an unsigned 64-bit integer.")?
            }
            "--rounds" if name == "bench" => {
                config.rounds = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=MAX_ROUNDS).contains(n))
                    .ok_or_else(|| format!("Rounds must be between 1 and {MAX_ROUNDS}."))?;
            }
            "--out" if name == "record" => config.out = Some(value.clone()),
            _ => return Err(format!("Unknown {name} option '{flag}'.")),
        }
    }
    if config.player == Player::Rule && (config.model.is_some() || config.paired_out.is_some()) {
        return Err(
            "Use --mode forge or avr with a frozen model and optional paired output.".into(),
        );
    }
    if config.player != Player::Forge
        && (config.forge_exe.is_some() || seen.iter().any(|s| s.as_str() == "--engine"))
    {
        return Err("Use --mode forge for --forge-exe and --engine.".into());
    }
    if config.player != Player::ForgeAvr && config.port.is_some() {
        return Err("--port requires --mode avr.".into());
    }
    Ok(config)
}

impl Options {
    fn policy(&self) -> Result<Option<RunnerPolicy>, String> {
        let path = || {
            self.model
                .as_deref()
                .ok_or("Set --model PATH to a frozen Forge policy manifest.")
        };
        match self.player {
            Player::Forge => Ok(Some(RunnerPolicy::Pc(ForgePolicy::load(
                path()?,
                self.forge_exe.as_deref(),
                self.reference,
            )?))),
            Player::ForgeAvr => {
                let model = path()?;
                let port = discover_port(self.port.as_deref())?;
                Ok(Some(RunnerPolicy::Avr {
                    board: AvrPolicy::connect(model, &port)?,
                    timing: AvrTiming::default(),
                }))
            }
            _ => Ok(None),
        }
    }
}

#[derive(Default)]
struct AvrTiming {
    count: u64,
    board_ns: u128,
    host_ns: u128,
    max_board_ns: u128,
    max_host_ns: u128,
    over_budget: u64,
}

impl AvrTiming {
    fn add(&mut self, s: &AvrDecision) {
        let chip = s.device_time.as_nanos();
        let rtt = s.round_trip.as_nanos();
        self.count += 1;
        self.board_ns += chip;
        self.host_ns += rtt;
        self.max_board_ns = self.max_board_ns.max(chip);
        self.max_host_ns = self.max_host_ns.max(rtt);
        self.over_budget +=
            u64::from(rtt * u128::from(crate::game::TICKS_PER_SECOND) > 1_000_000_000);
    }
    fn report(&self) {
        if self.count == 0 {
            return;
        }
        let ms = |ns: u128| ns as f64 / 1_000_000.0;
        println!(
            "AVR {} decisions: board inference mean {:.3} ms / max {:.3} ms; host serial round trip mean {:.3} ms / max {:.3} ms; {} over a 60 Hz tick.",
            self.count,
            ms(self.board_ns) / self.count as f64,
            ms(self.max_board_ns),
            ms(self.host_ns) / self.count as f64,
            ms(self.max_host_ns),
            self.over_budget
        );
    }
}

enum RunnerPolicy {
    Pc(ForgePolicy),
    Avr { board: AvrPolicy, timing: AvrTiming },
}

impl RunnerPolicy {
    fn decide_batch(&mut self, rows: &[FeatureRow]) -> Result<Vec<Action>, String> {
        match self {
            Self::Pc(p) => p.decide_batch(rows),
            Self::Avr { board, timing } => rows
                .iter()
                .map(|r| {
                    let sample = board.step_row(r)?;
                    timing.add(&sample);
                    Ok(sample.action)
                })
                .collect(),
        }
    }
    fn report(&self) {
        if let Self::Avr { timing, .. } = self {
            timing.report();
        }
    }
}

struct Flight {
    game: Game,
    history: History,
    actions: Vec<Action>,
}

// Advance independent games in lockstep. Each policy receives only that game's
// current observation and its own history; finished flights never enter a batch.
fn fly_batch(
    scenarios: &[(Course, u64)],
    family: LayoutFamily,
    policy: &mut RunnerPolicy,
    record: bool,
) -> Result<Vec<Flight>, String> {
    let mut flights: Vec<_> = scenarios
        .iter()
        .map(|&(course, seed)| Flight {
            game: Game::with_family(course, seed, family),
            history: History::default(),
            actions: Vec::new(),
        })
        .collect();
    let mut slots = Vec::with_capacity(flights.len());
    let mut rows = Vec::with_capacity(flights.len());
    let mut timings = Vec::new();
    for _ in 0..=MAX_TICKS {
        let started = record.then(std::time::Instant::now);
        slots.clear();
        rows.clear();
        for (i, f) in flights.iter_mut().enumerate() {
            let obs = f.game.observe();
            if obs.outcome == Outcome::Flying {
                slots.push(i);
                rows.push(f.history.encode(&obs));
            }
        }
        if slots.is_empty() {
            if !timings.is_empty() {
                timings.sort_unstable();
                let n = timings.len();
                let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
                println!(
                    "Forge decision latency, {n} single-game ticks including observation and features: median {:.4} ms, p95 {:.4} ms, max {:.4} ms.",
                    ms(timings[n / 2]),
                    ms(timings[n * 95 / 100]),
                    ms(timings[n - 1])
                );
            }
            return Ok(flights);
        }
        let actions = policy.decide_batch(&rows)?;
        if let Some(start) = started {
            timings.push(start.elapsed());
        }
        if actions.len() != slots.len() {
            return Err("Forge returned a different number of actions than observations.".into());
        }
        for (&i, a) in slots.iter().zip(actions) {
            let f = &mut flights[i];
            if record {
                f.actions.push(a);
            }
            f.game.step(a);
        }
    }
    Err(format!("Forge game exceeded {MAX_TICKS} ticks."))
}

#[derive(Default)]
struct CourseStats {
    rounds: u32,
    wins: u32,
    main_fuel_on_wins: i64,
    turn_fuel_on_wins: i64,
    total_score: i64,
    best_score: i32,
}

impl CourseStats {
    fn add(&mut self, end: &Observation) {
        self.rounds += 1;
        if end.outcome == Outcome::Landed {
            self.wins += 1;
            self.main_fuel_on_wins += i64::from(end.fuel);
            self.turn_fuel_on_wins += i64::from(end.turn_fuel);
            self.total_score += i64::from(end.score);
            self.best_score = self.best_score.max(end.score);
        }
    }

    fn mean_score(&self) -> f64 {
        self.total_score as f64 / f64::from(self.rounds)
    }

    fn mean_fuel_on_wins(&self) -> Option<(f64, f64)> {
        (self.wins > 0).then(|| {
            let wins = f64::from(self.wins);
            (
                self.main_fuel_on_wins as f64 / wins,
                self.turn_fuel_on_wins as f64 / wins,
            )
        })
    }
}

fn bench(config: Options) -> Result<(), String> {
    let last_seed = config
        .seed
        .checked_add(u64::from(config.rounds - 1))
        .ok_or("Seed range overflows u64. Choose a smaller starting seed or fewer rounds.")?;
    let courses = config.course.as_slice();
    let courses = if courses.is_empty() {
        &Course::ALL[..]
    } else {
        courses
    };
    let mut policy = config.policy()?;
    let mut paired = config
        .paired_out
        .as_deref()
        .map(PairedReport::create)
        .transpose()?;
    let backend = if config.player == Player::Rule {
        "Rule (PC)"
    } else if config.player == Player::ForgeAvr {
        "Forge (AVR)"
    } else if config.reference {
        "Forge (native reference)"
    } else {
        "Forge (exported PC)"
    };
    println!(
        "{backend} | {} layouts | seeds {}..={last_seed}",
        config.family.slug(),
        config.seed
    );
    println!(
        "{:<17} {:>7} {:>7} {:>10} {:>15} {:>15} {:>18} {:>10}",
        "Course",
        "Rounds",
        "Wins",
        "Landing %",
        "Mean main %/win",
        "Mean jets %/win",
        "Mean score/attempt",
        "Best score"
    );
    let mut totals: Vec<_> = courses.iter().map(|_| CourseStats::default()).collect();
    if let Some(policy) = policy.as_mut() {
        let mut scenarios =
            (config.seed..=last_seed).flat_map(|seed| courses.iter().map(move |&c| (c, seed)));
        let start = std::time::Instant::now();
        let mut ticks = 0u64;
        loop {
            let batch_size = if config.player == Player::ForgeAvr {
                1
            } else {
                64
            };
            let batch: Vec<_> = scenarios.by_ref().take(batch_size).collect();
            if batch.is_empty() {
                break;
            }
            for flight in fly_batch(&batch, config.family, policy, false)? {
                let course = flight.game.course();
                let seed = flight.game.seed();
                let end = flight.game.observe();
                let i = courses
                    .iter()
                    .position(|&c| c == course)
                    .expect("course from selected scenarios");
                totals[i].add(&end);
                ticks += u64::from(end.tick);
                if let Some(report) = paired.as_mut() {
                    let rule = run_rule(course, seed, config.family, |_| {})?;
                    report.record(course, config.family, seed, &rule, &end)?;
                }
            }
        }
        println!(
            "{ticks} Forge game ticks processed in {:.3} s (includes simulation and paired reporting).",
            start.elapsed().as_secs_f64()
        );
        policy.report();
    } else {
        for (&course, stats) in courses.iter().zip(&mut totals) {
            for seed in config.seed..=last_seed {
                stats.add(&run_rule(course, seed, config.family, |_| {})?);
            }
        }
    }
    for (&course, stats) in courses.iter().zip(totals) {
        let rate = 100.0 * f64::from(stats.wins) / f64::from(stats.rounds);
        let (main, jets) = stats.mean_fuel_on_wins().map_or_else(
            || ("n/a".into(), "n/a".into()),
            |(main, jets)| (format!("{main:.2}"), format!("{jets:.2}")),
        );
        println!(
            "{:<17} {:>7} {:>7} {:>9.2}% {:>15} {:>15} {:>18.2} {:>10}",
            course.name(),
            stats.rounds,
            stats.wins,
            rate,
            main,
            jets,
            stats.mean_score(),
            stats.best_score,
        );
    }
    if let Some(report) = paired {
        report.finish()?;
    }
    Ok(())
}

pub fn command(name: &str, args: &[String]) -> Result<(), String> {
    match name {
        "bench" => bench(options(name, args)?),
        "record" => {
            let config = options(name, args)?;
            let path = config
                .out
                .as_deref()
                .ok_or("Specify --out runs-local/round.csv (choose a fresh filename).")?;
            let course = config.course.unwrap_or(Course::TrainingFlats);
            let mut actions = Vec::new();
            let end = if let Some(mut policy) = config.policy()? {
                let mut flights =
                    fly_batch(&[(course, config.seed)], config.family, &mut policy, true)?;
                let flight = flights.pop().expect("one requested round");
                policy.report();
                actions = flight.actions;
                flight.game.observe()
            } else {
                run_rule(course, config.seed, config.family, |action| {
                    actions.push(action)
                })?
            };
            save_round_in_family(
                Path::new(path),
                course,
                config.seed,
                config.family,
                config.player,
                &actions,
            )?;
            println!(
                "Recorded {} / seed {} / {} ticks / {:?} to {path}",
                course.name(),
                config.seed,
                end.tick,
                end.outcome
            );
            Ok(())
        }
        "replay" => {
            let [path] = args else {
                return Err("Usage: replay <recording.csv>".into());
            };
            let file = File::open(path).map_err(|e| format!("Cannot open {path}: {e}"))?;
            let mut input = String::new();
            file.take(MAX_BYTES + 1)
                .read_to_string(&mut input)
                .map_err(|e| format!("Cannot read UTF-8 replay {path}: {e}"))?;
            if input.len() as u64 > MAX_BYTES {
                return Err(format!("Replay exceeds the {MAX_BYTES}-byte limit."));
            }
            let (course, seed, player, end, family) = verify_log(&input)?;
            println!(
                "Verified {} / {} / seed {seed} / {} / {} ticks / {:?} / main fuel {}% / attitude jets {}% / score {}",
                course.name(),
                family.slug(),
                player.slug(),
                end.tick,
                end.outcome,
                end.fuel,
                end.turn_fuel,
                end.score
            );
            Ok(())
        }
        _ => Err(format!("Unknown runner command '{name}'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avr_options_keep_board_and_pc_paths_distinct() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let c = options(
            "bench",
            &args(&["--mode", "avr", "--model", "policy.json", "--port", "COM3"]),
        )
        .unwrap();
        assert_eq!(c.player, Player::ForgeAvr);
        assert_eq!(c.port.as_deref(), Some("COM3"));
        assert_eq!(Player::parse(c.player.slug()).unwrap(), Player::ForgeAvr);
        assert!(options("record", &args(&["--mode", "avr", "--engine", "exported"])).is_err());
        assert!(options("bench", &args(&["--mode", "forge", "--port", "COM3"])).is_err());
        for command in ["bench", "record"] {
            let auto =
                options(command, &args(&["--mode", "avr", "--model", "policy.json"])).unwrap();
            assert_eq!(auto.player, Player::ForgeAvr);
            assert!(auto.port.is_none());
            assert!(options(command, &args(&["--mode", "rule", "--port", "COM3"])).is_err());
        }
    }

    fn example() -> (String, Observation) {
        let mut actions = Vec::new();
        let end = run_rule(Course::CraterRim, 42, LayoutFamily::Development, |action| {
            actions.push(action)
        })
        .unwrap();
        let text = encode_round(
            Course::CraterRim,
            42,
            LayoutFamily::Development,
            Player::Rule,
            &actions,
        )
        .unwrap();
        (text, end)
    }

    #[test]
    fn fresh_simulation_verifies_every_tick_and_score() {
        let (log, end) = example();
        assert_eq!(verify_log(&log).unwrap().3, end);
        assert_eq!(verify_log(&log.replace('\n', "\r\n")).unwrap().3, end);
        assert_eq!(log, example().0);
    }

    #[test]
    fn legacy_development_recording_uses_original_observation_layout() {
        let (log, end) = example();
        let mut lines = log.lines();
        assert_eq!(lines.next(), Some(VERSION));
        let mut old = format!("{V4}\n");
        for header in lines.by_ref().take(4) {
            writeln!(old, "{header}").unwrap();
        }
        assert_eq!(lines.next(), Some(COLUMNS));
        writeln!(old, "{V4_COLUMNS}").unwrap();
        for row in lines {
            let fields: Vec<_> = row.split(',').collect();
            // v4 retained all columns before the terrain measurements and the
            // final outcome/action pair after them.
            writeln!(
                old,
                "{},{},{}",
                fields[..15].join(","),
                fields[19],
                fields[20]
            )
            .unwrap();
        }
        let verified = verify_log(&old).unwrap();
        assert_eq!((verified.3, verified.4), (end, LayoutFamily::Development));
        assert!(verify_log(&old.replacen("family,development", "family,validation", 1)).is_err());
    }

    #[test]
    fn corrupt_incomplete_and_extended_logs_fail() {
        let (log, _) = example();
        assert!(verify_log(&log.replacen("\n0,", "\n9,", 1)).is_err());
        let last_row = log.trim_end().rfind('\n').unwrap();
        assert!(verify_log(&log[..last_row]).is_err());
        assert!(verify_log(&(log.clone() + "extra\n")).is_err());
        assert!(verify_log(&log.replace(",end\n", ",coast\n")).is_err());
        assert!(verify_log(&log.replace("replay,5", "replay,9")).is_err());
        for old in ["replay,1", "replay,2", "replay,3"] {
            assert!(
                verify_log(&log.replace("replay,5", old))
                    .unwrap_err()
                    .contains("Record a new round")
            );
        }
    }

    #[test]
    fn replay_drives_actual_actions_instead_of_recomputing_policy() {
        let mut game = Game::new(Course::NeedleValley, 9);
        let mut keys = Vec::new();
        while game.observe().outcome == Outcome::Flying && keys.len() < MAX_TICKS {
            let key = if keys.len() < 5 {
                Action::RotateRight
            } else {
                Action::Coast
            };
            keys.push(key);
            game.step(key);
        }
        let log = encode_round(
            Course::NeedleValley,
            9,
            LayoutFamily::Development,
            Player::Human,
            &keys,
        )
        .unwrap();
        assert!(matches!(game.observe().outcome, Outcome::Crashed(_)));
        assert_eq!(verify_log(&log).unwrap().3, game.observe());
        assert!(verify_log(&log.replacen(",coast\n", ",launch\n", 1)).is_err());
        let first_state = Game::new(Course::NeedleValley, 9).observe();
        for changed in [
            Observation {
                spin: first_state.spin + 1,
                ..first_state
            },
            Observation {
                turn_fuel: first_state.turn_fuel - 1,
                ..first_state
            },
            Observation {
                mass: first_state.mass + 1,
                ..first_state
            },
        ] {
            let changed_row = log.replacen(
                &state_row(&first_state, "rotate-right", false),
                &state_row(&changed, "rotate-right", false),
                1,
            );
            assert!(
                verify_log(&changed_row)
                    .unwrap_err()
                    .contains("diverged at tick 0")
            );
        }
        let changed_angle = log.replacen(",rotate-right\n", ",coast\n", 1);
        assert!(
            verify_log(&changed_angle)
                .unwrap_err()
                .contains("diverged at tick 1")
        );
    }

    #[test]
    fn replay_preserves_turn_requests_after_the_jet_tank_runs_dry() {
        let course = Course::TrainingFlats;
        let mut game = Game::new(course, 0);
        let mut commands = Vec::new();
        let mut unfired_row = None;
        while game.observe().outcome == Outcome::Flying && commands.len() < MAX_TICKS {
            let state = game.observe();
            // Opposite pulses hold the nose near vertical while draining the jets.
            let right = matches!(state.tick % 4, 0 | 3);
            let request = Action::from_input(!right, right, state.vy > 5);
            let fired = game.step(request);
            commands.push(request);
            if state.turn_fuel == 0 && unfired_row.is_none() {
                assert_ne!(request, fired);
                unfired_row = Some(state_row(&state, action_name(request), false));
            }
        }
        let log = encode_round(
            course,
            0,
            LayoutFamily::Development,
            Player::Human,
            &commands,
        )
        .unwrap();
        let row = unfired_row.expect("the jets should run dry before touchdown");
        assert!(log.lines().any(|line| line == row));
        assert_eq!(verify_log(&log).unwrap().3, game.observe());
    }

    #[test]
    fn benchmark_scores_every_attempt_and_averages_only_winners_fuel() {
        let initial = Game::new(Course::TrainingFlats, 0).observe();
        let mut stats = CourseStats::default();
        stats.add(&Observation {
            outcome: Outcome::Crashed(crate::game::Crash::Terrain),
            fuel: 100,
            score: 0,
            ..initial
        });
        assert_eq!(stats.mean_score(), 0.0);
        assert_eq!(stats.best_score, 0);
        assert_eq!(stats.mean_fuel_on_wins(), None);
        for (score, fuel, turn_fuel) in [(400, 10, 85), (800, 30, 75)] {
            stats.add(&Observation {
                outcome: Outcome::Landed,
                fuel,
                turn_fuel,
                score,
                ..initial
            });
        }
        assert_eq!((stats.wins, stats.rounds), (2, 3));
        assert_eq!(stats.mean_score(), 400.0);
        assert_eq!(stats.best_score, 800);
        assert_eq!(stats.mean_fuel_on_wins(), Some((20.0, 80.0)));
    }
}
