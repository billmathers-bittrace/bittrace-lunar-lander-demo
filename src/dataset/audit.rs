//! Replay stored demonstrations to compare actual labels with the canonical
//! rule on identical states. No model or reserved family is used here.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
};

use crate::{
    features::{History, NAMES},
    game::{Action, Course, Game, LayoutFamily, Outcome},
    rule,
};

#[derive(Clone, Default)]
struct Count {
    rows: u64,
    main: u64,
    rotate: u64,
    right: u64,
    changed: u64,
    changed_main: u64,
    changed_rot: u64,
}
impl Count {
    fn add(&mut self, action: Action, baseline: Action) {
        self.rows += 1;
        self.main += u64::from(action.thrusting());
        self.rotate += u64::from(action.rotation() != 0);
        self.right += u64::from(action.rotation() > 0);
        self.changed += u64::from(action != baseline);
        self.changed_main += u64::from(action.thrusting() != baseline.thrusting());
        self.changed_rot += u64::from(action.rotation() != baseline.rotation());
    }
    fn line(&self, out: &mut impl Write, label: &str) -> io::Result<()> {
        writeln!(
            out,
            "{label},{},{},{},{},{},{},{}",
            self.rows,
            self.main,
            self.rotate,
            self.right,
            self.changed,
            self.changed_main,
            self.changed_rot
        )
    }
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn audit(dir: &Path, filename: &str, family: LayoutFamily) -> io::Result<()> {
    let mut input = BufReader::new(File::open(dir.join(filename))?).lines();
    let header = input
        .next()
        .transpose()?
        .ok_or_else(|| invalid("Empty CSV"))?;
    let names: Vec<_> = header.split(',').skip(5).collect();
    // A later feature version can append columns. Existing observations must
    // still reproduce every column from the recorded version.
    if names.len() < 41 || !NAMES.starts_with(&names) {
        return Err(invalid("Unknown feature schema."));
    }
    let index = |name| {
        names
            .iter()
            .position(|&n| n == name)
            .expect("required audit feature")
    };
    let (load, phase, gap) = (index("engine_load"), index("phase"), index("rate_gap"));
    let mut limits = vec![(i32::MAX, i32::MIN, 0_u64, 0_u64); names.len()];
    let mut courses = vec![Count::default(); Course::ALL.len()];
    let mut pulse = vec![vec![Count::default(); 8]; 6];
    let mut rotation = vec![Count::default(); 7];
    let mut rarity = vec![Count::default(); 5];
    let mut previous = String::new();
    let mut course_index = 0;
    let mut game = Game::new(Course::TrainingFlats, 0);
    let mut history = History::default();
    for row in input {
        let row = row?;
        let mut cells = row.split(',');
        let episode = cells.next().ok_or_else(|| invalid("Missing episode"))?;
        if episode != previous {
            if !previous.is_empty() && game.observe().outcome != Outcome::Landed {
                return Err(invalid(format!("Incomplete demonstration {previous}")));
            }
            let stem = episode
                .strip_prefix(family.slug())
                .and_then(|s| s.strip_prefix('-'))
                .ok_or_else(|| invalid("Wrong episode family"))?;
            let (course, seed) = stem
                .rsplit_once('-')
                .ok_or_else(|| invalid("Missing layout seed"))?;
            course_index = Course::ALL
                .iter()
                .position(|c| c.slug() == course)
                .ok_or_else(|| invalid(course))?;
            game = Game::with_family(
                Course::ALL[course_index],
                seed.parse().map_err(|_| invalid(seed))?,
                family,
            );
            history = History::default();
            previous = episode.into();
        }
        let o = game.observe();
        let mut next = || {
            cells
                .next()
                .and_then(|v| v.parse::<i32>().ok())
                .ok_or_else(|| invalid("Expected integer column"))
        };
        let (tick, main, rot, right) = (next()?, next()?, next()?, next()?);
        if tick != o.tick as i32
            || !matches!(main, 0 | 1)
            || !matches!((rot, right), (0, -1) | (1, 0) | (1, 1))
        {
            return Err(invalid(format!(
                "Invalid tick or labels in {episode} at {tick}"
            )));
        }
        let action = Action::from_input(rot == 1 && right == 0, rot == 1 && right == 1, main == 1);
        let baseline = rule::decide(&o);
        let f = history.encode(&o);
        for (i, (low, high, negative, zero)) in limits.iter_mut().enumerate() {
            let value = next()?;
            if value != f[i] {
                return Err(invalid(format!(
                    "Feature {} diverged in {episode} at tick {tick}.",
                    names[i]
                )));
            }
            *low = (*low).min(value);
            *high = (*high).max(value);
            *negative += u64::from(value < 0);
            *zero += u64::from(value == 0);
        }
        if cells.next().is_some() || game.step(action) != action {
            return Err(invalid("Unexpected column or illegal action"));
        }
        courses[course_index].add(action, baseline);
        let pbin = [1, 25, 50, 75, 100].partition_point(|&cut| f[load] >= cut);
        pulse[pbin][f[phase] as usize].add(action, baseline);
        let rbin = [-11, -3, 0, 1, 4, 12].partition_point(|&cut| f[gap] >= cut);
        rotation[rbin].add(action, baseline);
        for (bin, on) in rarity.iter_mut().zip([
            o.turn_fuel <= 15,
            o.fuel <= 12,
            o.pad_y - o.y <= 30,
            o.ridge_clearance < 30,
            (o.pad_left + o.pad_right - 2 * o.x).abs() <= 24,
        ]) {
            if on {
                bin.add(action, baseline);
            }
        }
    }
    if game.observe().outcome != Outcome::Landed {
        return Err(invalid("Incomplete final demonstration"));
    }
    let mut out = BufWriter::new(File::create(
        dir.join(format!("{}-action-audit.csv", family.slug())),
    )?);
    writeln!(
        out,
        "group,rows,main_on,rotating,right,teacher_changed_action,teacher_changed_main,teacher_changed_rotation"
    )?;
    for (c, stat) in Course::ALL.iter().zip(courses) {
        stat.line(&mut out, c.slug())?;
    }
    for (i, label) in ["0", "1..24", "25..49", "50..74", "75..99", "100+"]
        .iter()
        .enumerate()
    {
        for (j, stat) in pulse[i].iter().enumerate() {
            stat.line(&mut out, &format!("load={label} phase={j}"))?;
        }
    }
    for (bin, stat) in [
        "<=-12", "-11..-4", "-3..-1", "zero", "1..3", "4..11", ">=12",
    ]
    .iter()
    .zip(rotation)
    {
        stat.line(&mut out, &format!("rate_gap {bin}"))?;
    }
    for (label, stat) in [
        "turn<=15",
        "main<=12",
        "altitude<=30",
        "ridge_clearance<30",
        "center_distance<=12",
    ]
    .iter()
    .zip(rarity)
    {
        stat.line(&mut out, label)?;
    }
    out.flush()?;
    let mut range_file = BufWriter::new(File::create(
        dir.join(format!("{}-feature-ranges.csv", family.slug())),
    )?);
    writeln!(range_file, "feature,min,max,negative,zero")?;
    for (name, (min, max, neg, zero)) in names.iter().zip(limits) {
        writeln!(range_file, "{name},{min},{max},{neg},{zero}")?;
    }
    range_file.flush()
}

pub(super) fn run(dir: &Path) -> Result<(), String> {
    for (family, name) in [
        (LayoutFamily::Development, "train.csv"),
        (LayoutFamily::Validation, "development.csv"),
    ] {
        audit(dir, name, family)
            .map_err(|e| format!("Could not audit {}: {e}", dir.join(name).display()))?;
    }
    println!(
        "Wrote replay-checked action counts and feature ranges under {}.",
        dir.display()
    );
    Ok(())
}
