//! Offline demonstrations. Only the training workflow can compare alternate
//! legal futures. The live player has access to features::History alone.
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

use crate::{
    features::{History, NAMES, contract_sha256},
    game::{Action, Course, Game, LayoutFamily, Observation, Outcome},
    rule,
};

#[path = "dataset/audit.rs"]
mod audit;

// Transfer speed, heading feedback, reserve-conserving deadband, terrain
// margin. Variant zero is exactly the PC rule. Every candidate starts from
// the same layout and advances solely through Game::step.
const GUIDES: [(i32, i32, bool, i32); 8] = [
    (80, 4, false, 0),
    (95, 2, false, 0),
    (80, 2, false, 0),
    (90, 3, true, 0),
    (95, 2, false, 28),
    (80, 2, true, 45),
    (95, 1, true, 0),
    (85, 3, false, 0),
];
const MAX_TICKS: u32 = 3600;
const SCORE_GUIDE: usize = GUIDES.len();

#[derive(Clone, Copy)]
enum Teachers {
    Branches,
    Steady,
    Score,
}

fn expert(o: &Observation, variant: usize) -> Action {
    if variant == SCORE_GUIDE {
        return rule::score_teacher(o);
    }
    if variant == 0 {
        return rule::decide(o);
    }
    let (speed, gain, conserve, margin) = GUIDES[variant];
    let mut guide = *o;
    if conserve {
        guide.turn_fuel = guide.turn_fuel.min(25);
    }
    if margin > 0 && o.ridge_distance > 0 {
        // Keep additional clearance on a crossing. The saved label is the
        // actual control that fired, while model inputs use the real state.
        guide.pad_y = guide.pad_y.min(o.y + 290 + o.ridge_clearance - margin);
    }
    rule::guided(&guide, speed, gain)
}

fn fly(start: &Game, variant: usize) -> (i32, Vec<Action>) {
    let mut game = start.clone();
    let mut actions = Vec::new();
    while game.observe().outcome == Outcome::Flying && game.observe().tick < MAX_TICKS {
        let action = expert(&game.observe(), variant);
        actions.push(game.step(action));
    }
    (game.observe().score, actions)
}

struct Selection {
    variant: usize,
    baseline: i32,
    score: i32,
    actions: Vec<Action>,
}

fn select(start: &Game, teachers: Teachers) -> Selection {
    let (baseline, actions) = fly(start, 0);
    let mut winner = Selection {
        variant: 0,
        baseline,
        score: baseline,
        actions,
    };
    if !matches!(teachers, Teachers::Branches) {
        let variant = if matches!(teachers, Teachers::Score) {
            SCORE_GUIDE
        } else {
            match start.course() {
                Course::NeedleValley => 7,
                Course::SwitchbackBasin => 1,
                _ => 0,
            }
        };
        if variant != 0 {
            let (score, actions) = fly(start, variant);
            winner = Selection {
                variant,
                baseline,
                score,
                actions,
            };
        }
        return winner;
    }
    if matches!(
        start.course(),
        Course::NeedleValley | Course::SwitchbackBasin
    ) {
        for variant in 1..GUIDES.len() {
            let (score, actions) = fly(start, variant);
            if score > winner.score {
                winner = Selection {
                    variant,
                    baseline,
                    score,
                    actions,
                };
            }
        }
    }
    winner
}

#[derive(Default)]
struct Counts {
    rows: usize,
    main: usize,
    rotate: usize,
    right: usize,
    landed: u32,
    baseline_landed: u32,
    improved: u32,
    scores: i64,
    baseline_scores: i64,
}

fn write_split(
    dir: &Path,
    family: LayoutFamily,
    filename: &str,
    first: u64,
    count: u32,
    teachers: Teachers,
) -> io::Result<()> {
    let partial = dir.join(format!("{filename}.partial"));
    let mut csv = BufWriter::new(File::create(&partial)?);
    writeln!(csv, "episode,tick,main,rotate,right,{}", NAMES.join(","))?;
    let details = dir.join(format!("{}-rounds.csv", family.slug()));
    let mut rounds = BufWriter::new(File::create(details)?);
    writeln!(
        rounds,
        "course,seed,rule_score,teacher_score,teacher_variant,ticks"
    )?;
    for course in Course::ALL {
        let mut stats = Counts::default();
        for index in 0..count {
            let seed = first + u64::from(index);
            let mut game = Game::with_family(course, seed, family);
            let selection = select(&game, teachers);
            writeln!(
                rounds,
                "{},{},{},{},{},{}",
                course.slug(),
                seed,
                selection.baseline,
                selection.score,
                selection.variant,
                selection.actions.len()
            )?;
            stats.baseline_landed += u32::from(selection.baseline > 0);
            stats.improved += u32::from(selection.score > selection.baseline);
            stats.scores += i64::from(selection.score);
            stats.baseline_scores += i64::from(selection.baseline);
            if selection.score <= 0 {
                continue;
            }
            stats.landed += 1;
            let mut history = History::default();
            let episode = format!("{}-{}-{seed}", family.slug(), course.slug());
            for action in selection.actions {
                let o = game.observe();
                let features = history.encode(&o);
                let main = action.thrusting();
                let rotate = action.rotation() != 0;
                let right = if rotate {
                    i32::from(action.rotation() > 0)
                } else {
                    -1
                };
                write!(
                    csv,
                    "{episode},{},{},{},{right}",
                    o.tick,
                    i32::from(main),
                    i32::from(rotate)
                )?;
                for value in features {
                    write!(csv, ",{value}")?;
                }
                writeln!(csv)?;
                let fired = game.step(action);
                debug_assert_eq!(action, fired);
                stats.rows += 1;
                stats.main += usize::from(main);
                stats.rotate += usize::from(rotate);
                stats.right += usize::from(right == 1);
            }
            debug_assert_eq!(selection.score, game.observe().score);
        }
        println!(
            "{} {}: rule {}/{} avg {:.1}, teacher {}/{} avg {:.1}, strict improvements {}, rows {}, main {}, rotating {}, right while rotating {}",
            family.slug(),
            course.slug(),
            stats.baseline_landed,
            count,
            stats.baseline_scores as f64 / f64::from(count),
            stats.landed,
            count,
            stats.scores as f64 / f64::from(count),
            stats.improved,
            stats.rows,
            stats.main,
            stats.rotate,
            stats.right
        );
    }
    csv.flush()?;
    rounds.flush()?;
    drop(csv);
    fs::rename(partial, dir.join(filename))
}

pub fn command(args: &[String]) -> Result<(), String> {
    if let [option, dir] = args
        && option == "--audit"
    {
        return audit::run(Path::new(dir));
    }
    let mut dir = PathBuf::from("data-local/forge");
    let mut train = 24;
    let mut validation = 12;
    let mut teachers = Teachers::Branches;
    let mut args = args.iter();
    while let Some(key) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("Missing value for {key}"))?;
        match key.as_str() {
            "--out" => dir = PathBuf::from(value),
            "--teacher" => {
                teachers = match value.as_str() {
                    "steady" => Teachers::Steady,
                    "score" => Teachers::Score,
                    "branches" => Teachers::Branches,
                    _ => return Err("Choose --teacher branches, steady, or score".into()),
                }
            }
            "--train" | "--validation" => {
                let count = value
                    .parse::<u32>()
                    .ok()
                    .filter(|v| (1..=10000).contains(v))
                    .ok_or("Choose a layout count from 1 through 10000")?;
                if key == "--train" {
                    train = count;
                } else {
                    validation = count;
                }
            }
            _ => return Err(format!("Unknown dataset option {key}")),
        }
    }
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    for (family, name, seed, count) in [
        (LayoutFamily::Development, "train.csv", 10_000, train),
        (
            LayoutFamily::Validation,
            "development.csv",
            200_000,
            validation,
        ),
    ] {
        write_split(&dir, family, name, seed, count, teachers)
            .map_err(|e| format!("Cannot write {}: {e}", dir.join(name).display()))?;
    }
    fs::write(
        dir.join("feature-contract.sha256"),
        format!("{}\n", contract_sha256()),
    )
    .map_err(|e| format!("Cannot write feature contract: {e}"))?;
    Ok(())
}
