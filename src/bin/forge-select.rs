//! Screen exported policies in complete validation flights through the game CLI.
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
    env,
    error::Error,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const HEADS: [&str; 3] = ["main", "rotate", "right"];
const COURSES: [&str; 4] = [
    "training-flats",
    "crater-rim",
    "needle-valley",
    "switchback-basin",
];
const USAGE: &str = "forge-select --models TRAINING_DIR [--game GAME_EXE] [--rounds 16] [--seed 20000] [--max-combinations 64] [--candidate N] [--out FRESH_DIR]";

struct Options {
    dir: PathBuf,
    game: PathBuf,
    out: PathBuf,
    tag: String,
    rounds: usize,
    seed: u64,
    limit: usize,
    candidate: Option<usize>,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut args = env::args().skip(1);
        let mut values = BTreeMap::new();
        while let Some(key) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| format!("Missing value for {key}"))?;
            if values.insert(key.clone(), value).is_some() {
                return Err(format!("Duplicate option {key}").into());
            }
        }
        let dir = PathBuf::from(values.remove("--models").ok_or(USAGE)?).canonicalize()?;
        let game = match values.remove("--game") {
            Some(s) => PathBuf::from(s),
            None => env::current_exe()?
                .with_file_name(format!("bittrace-lunar-lander{}", env::consts::EXE_SUFFIX)),
        }
        .canonicalize()?;
        let rounds = values
            .remove("--rounds")
            .as_deref()
            .unwrap_or("16")
            .parse::<usize>()?;
        let seed = values
            .remove("--seed")
            .as_deref()
            .unwrap_or("20000")
            .parse::<u64>()?;
        let limit = values
            .remove("--max-combinations")
            .as_deref()
            .unwrap_or("64")
            .parse::<usize>()?;
        let candidate = values
            .remove("--candidate")
            .map(|c| c.parse())
            .transpose()?;
        let tag = format!(
            "selection-{}-{}",
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
            std::process::id()
        );
        let out = values
            .remove("--out")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join(&tag));
        if let Some(key) = values.keys().next() {
            return Err(format!("Unknown option {key}. {USAGE}").into());
        }
        if !(1..=100_000).contains(&rounds)
            || !(1..=10_000).contains(&limit)
            || seed.checked_add(rounds.saturating_sub(1) as u64).is_none()
        {
            return Err(
                "Use 1-100000 rounds, 1-10000 combinations, and a non-overflowing seed range."
                    .into(),
            );
        }
        Ok(Self {
            dir,
            game,
            out,
            tag,
            rounds,
            seed,
            limit,
            candidate,
        })
    }
}

struct Candidate {
    id: usize,
    manifest: Value,
    accuracy: [u64; 3],
}

fn candidates(options: &Options) -> Result<Vec<Candidate>> {
    let mut list = Vec::new();
    for entry in fs::read_dir(&options.dir)? {
        let path = entry?.path();
        let Some(id) = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("candidate-"))
            .and_then(|s| s.strip_suffix(".json"))
            .and_then(|s| s.parse().ok())
        else {
            continue;
        };
        if options.candidate.is_some_and(|only| only != id) {
            continue;
        }
        let manifest: Value = serde_json::from_reader(File::open(&path)?)?;
        if manifest["schema_version"] != "bittrace.lander.forge_policy.v1" {
            return Err(format!("Unrecognized policy schema in {}", path.display()).into());
        }
        let mut accuracy = [0; 3];
        for (i, name) in HEADS.iter().enumerate() {
            let head = &manifest["models"][*name];
            let rows = head["development_rows"]
                .as_u64()
                .filter(|&n| n > 0)
                .ok_or("Missing development_rows")?;
            let correct = head["development_correct"]
                .as_u64()
                .filter(|&n| n <= rows)
                .ok_or("Invalid development_correct")?;
            accuracy[i] = (u128::from(correct) * 1_000_000 / u128::from(rows)) as u64;
            for property in ["evaluator", "export_request"] {
                let pin = head[property].as_str().ok_or_else(|| {
                    format!("Missing {property} for {name} in {}", path.display())
                })?;
                if !options.dir.join(pin).is_file() {
                    return Err(format!(
                        "Missing {name} {property}: {pin}. Package the candidate before selection."
                    )
                    .into());
                }
            }
        }
        list.push(Candidate {
            id,
            manifest,
            accuracy,
        });
    }
    list.sort_unstable_by_key(|c| c.id);
    if list.is_empty() {
        return Err(format!("No matching candidate-N.json in {}", options.dir.display()).into());
    }
    if list.windows(2).any(|w| w[0].id == w[1].id) {
        return Err("Duplicate numeric candidate ID.".into());
    }
    if list.iter().any(|c| {
        ["feature_count", "feature_contract_sha256"]
            .iter()
            .any(|field| c.manifest[*field] != list[0].manifest[*field])
    }) {
        return Err(
            "Candidates use different feature contracts. Select one compatible training run."
                .into(),
        );
    }
    Ok(list)
}

/// Diagonals visit the most promising validation-row combinations first under a cap.
/// Only closed-loop flights determine the winner.
fn combinations(list: &[Candidate], limit: usize) -> Vec<[usize; 3]> {
    let ranked: [Vec<usize>; 3] = std::array::from_fn(|head| {
        let mut indices = (0..list.len()).collect::<Vec<_>>();
        indices.sort_by_key(|&i| (Reverse(list[i].accuracy[head]), list[i].id));
        indices
    });
    let n = list.len();
    let mut output = Vec::new();
    for sum in 0..=3 * (n - 1) {
        for a in 0..n.min(sum + 1) {
            for b in 0..n.min(sum - a + 1) {
                let c = sum - a - b;
                if c < n {
                    output.push([ranked[0][a], ranked[1][b], ranked[2][c]]);
                    if output.len() == limit {
                        return output;
                    }
                }
            }
        }
    }
    output
}

#[derive(Default)]
struct Totals {
    rule_wins: i64,
    forge_wins: i64,
    rule_score: i64,
    forge_score: i64,
    rule_main: i64,
    rule_turn: i64,
    main: i64,
    turn: i64,
}

impl Totals {
    fn wins_delta(&self) -> i64 {
        self.forge_wins - self.rule_wins
    }
    fn points_delta(&self) -> i64 {
        self.forge_score - self.rule_score
    }
}

fn parse_pairs(text: &str, seed: u64, rounds: usize) -> Result<[Totals; 4]> {
    let mut lines = text.lines();
    if lines.next()
        != Some(
            "family,course,seed,rule_landed,forge_landed,rule_score,forge_score,rule_main_pct,forge_main_pct,rule_turn_pct,forge_turn_pct,rule_ticks,forge_ticks",
        )
    {
        return Err("Paired CSV has an unexpected header.".into());
    }
    let expected = rounds * COURSES.len();
    if lines.next_back() != Some(format!("# complete,{expected} pairs").as_str()) {
        return Err("Missing or incomplete paired CSV footer.".into());
    }
    let mut seen = HashSet::with_capacity(expected);
    let mut stats: [Totals; 4] = Default::default();
    for line in lines {
        let c: Vec<_> = line.split(',').collect();
        if c.len() != 13 || c[0] != "validation" {
            return Err("Unexpected family or column count in paired validation row.".into());
        }
        let idx = COURSES
            .iter()
            .position(|&name| name == c[1])
            .ok_or("Unknown paired course.")?;
        let s = c[2].parse::<u64>()?;
        if s.checked_sub(seed).is_none_or(|d| d >= rounds as u64) || !seen.insert((idx, s)) {
            return Err("Duplicate or unexpected seed in paired CSV.".into());
        }
        let stat = &mut stats[idx];
        let flag = |v: &str| match v {
            "0" => Ok(0),
            "1" => Ok(1),
            _ => Err("Invalid landing flag"),
        };
        let rule_won = flag(c[3])?;
        stat.rule_wins += rule_won;
        let won = flag(c[4])?;
        stat.forge_wins += won;
        stat.rule_score += c[5].parse::<i64>()?;
        stat.forge_score += c[6].parse::<i64>()?;
        stat.rule_main += rule_won * c[7].parse::<i64>()?;
        stat.rule_turn += rule_won * c[9].parse::<i64>()?;
        stat.main += won * c[8].parse::<i64>()?;
        stat.turn += won * c[10].parse::<i64>()?;
    }
    if seen.len() != expected {
        return Err("Missing paired rows.".into());
    }
    Ok(stats)
}

fn meets(delta: i64, course: usize) -> bool {
    if course == 3 { delta > 0 } else { delta >= 0 }
}

fn rank(stats: &[Totals; 4]) -> [i64; 7] {
    let landing = stats
        .iter()
        .enumerate()
        .filter(|(i, t)| meets(t.wins_delta(), *i))
        .count() as i64;
    let joint = stats
        .iter()
        .enumerate()
        .filter(|(i, t)| meets(t.wins_delta(), *i) && meets(t.points_delta(), *i))
        .count() as i64;
    let worst_score = stats[..3]
        .iter()
        .map(Totals::points_delta)
        .min()
        .unwrap_or(0);
    let total_score = stats.iter().map(|t| t.forge_score).sum();
    if landing == 4 {
        [
            1,
            joint,
            worst_score,
            stats[3].wins_delta(),
            stats[3].points_delta(),
            total_score,
            0,
        ]
    } else {
        [
            0,
            landing,
            stats.iter().map(Totals::wins_delta).min().unwrap_or(0),
            stats.iter().map(|t| t.forge_wins).sum(),
            joint,
            worst_score,
            total_score,
        ]
    }
}

fn write_new(path: &Path, contents: &[u8]) -> Result<()> {
    File::create_new(path)?.write_all(contents)?;
    Ok(())
}

fn run(opt: Options) -> Result<()> {
    let list = candidates(&opt)?;
    fs::create_dir(&opt.out).map_err(|e| {
        format!(
            "Create {}: {e}. Choose a fresh output directory.",
            opt.out.display()
        )
    })?;
    let picks = combinations(&list, opt.limit);
    write_new(
        &opt.out.join("settings.json"),
        &serde_json::to_vec_pretty(&json!({
            "family":"validation","seed":opt.seed,"rounds":opt.rounds,"game":opt.game,"models":opt.dir,
            "combinations":picks.len(),"candidate":opt.candidate,"limit":opt.limit
        }))?,
    )?;
    let mut card = File::create_new(opt.out.join("scorecard.csv"))?;
    writeln!(
        card,
        "main,rotate,right,course,rounds,rule_wins,forge_wins,rule_mean_score,forge_mean_score,rule_main_pct_per_win,forge_main_pct_per_win,rule_turn_pct_per_win,forge_turn_pct_per_win,landing_gate,score_gate"
    )?;
    let mut best: Option<([i64; 7], PathBuf, [usize; 3])> = None;
    for picks in picks {
        let ids = picks.map(|i| list[i].id);
        let id = format!("{}-{}-{}", ids[0], ids[1], ids[2]);
        let mut policy = list[picks[0]].manifest.clone();
        for (head, i) in HEADS.iter().zip(picks) {
            policy["models"][*head] = list[i].manifest["models"][*head].clone();
        }
        let manifest = opt.dir.join(format!("{}-{id}.json", opt.tag));
        write_new(&manifest, &serde_json::to_vec_pretty(&policy)?)?;
        let report = opt.out.join(format!("paired-{id}.csv"));
        let output = Command::new(&opt.game)
            .args([
                "bench", "--mode", "forge", "--engine", "exported", "--model",
            ])
            .arg(&manifest)
            .args([
                "--family",
                "validation",
                "--rounds",
                &opt.rounds.to_string(),
                "--seed",
                &opt.seed.to_string(),
                "--paired-out",
            ])
            .arg(&report)
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "Benchmark {id} exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        let stats = parse_pairs(&fs::read_to_string(report)?, opt.seed, opt.rounds)?;
        for (i, t) in stats.iter().enumerate() {
            let per_win = |v, wins| {
                if wins == 0 {
                    String::new()
                } else {
                    format!("{:.2}", v as f64 / wins as f64)
                }
            };
            writeln!(
                card,
                "{},{},{},{},{},{},{},{:.3},{:.3},{},{},{},{},{},{}",
                ids[0],
                ids[1],
                ids[2],
                COURSES[i],
                opt.rounds,
                t.rule_wins,
                t.forge_wins,
                t.rule_score as f64 / opt.rounds as f64,
                t.forge_score as f64 / opt.rounds as f64,
                per_win(t.rule_main, t.rule_wins),
                per_win(t.main, t.forge_wins),
                per_win(t.rule_turn, t.rule_wins),
                per_win(t.turn, t.forge_wins),
                meets(t.wins_delta(), i),
                meets(t.points_delta(), i)
            )?;
        }
        card.flush()?;
        let rating = rank(&stats);
        if best.as_ref().is_none_or(|(prev, _, _)| rating > *prev) {
            println!(
                "{id}: validation Forge wins {:?}, Rule wins {:?} per {} layouts",
                stats.each_ref().map(|t| t.forge_wins),
                stats.each_ref().map(|t| t.rule_wins),
                opt.rounds
            );
            best = Some((rating, manifest, ids));
        }
    }
    let (_, path, ids) = best.ok_or("No combinations were evaluated.")?;
    let selected = opt.dir.join(format!("{}-chosen.json", opt.tag));
    write_new(&selected, &fs::read(&path)?)?;
    write_new(
        &opt.out.join("result.json"),
        &serde_json::to_vec_pretty(
            &json!({"selected":selected,"head_candidates":ids,"family":"validation"}),
        )?,
    )?;
    println!(
        "Selected {}\nScorecard {}",
        selected.display(),
        opt.out.join("scorecard.csv").display()
    );
    Ok(())
}

fn main() -> ExitCode {
    if env::args().any(|s| s == "--help" || s == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match Options::parse().and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Forge selection: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_starts_with_best_observed_head_and_full_cross_has_no_duplicates() {
        let list: Vec<_> = [[30, 5, 15], [10, 40, 5], [20, 15, 30]]
            .into_iter()
            .enumerate()
            .map(|(id, accuracy)| Candidate {
                id,
                accuracy,
                manifest: Value::Null,
            })
            .collect();
        assert_eq!(combinations(&list, 1), vec![[0, 1, 2]]);
        let unique: HashSet<_> = combinations(&list, 100).into_iter().collect();
        assert_eq!(unique.len(), 27);
    }

    #[test]
    fn strict_fourth_and_joint_score_outrank_spare_points_on_one_course() {
        let mut board: [Totals; 4] = Default::default();
        for c in &mut board {
            c.rule_wins = 1;
            c.forge_wins = 1;
            c.rule_score = 100;
            c.forge_score = 110;
        }
        assert_eq!(rank(&board)[0], 0);
        board[3].forge_wins = 2;
        let all_met = rank(&board);
        assert_eq!(all_met[0..2], [1, 4]);
        board[1].forge_score = 99;
        board[3].forge_score = 1000;
        assert!(all_met > rank(&board));
    }
}
