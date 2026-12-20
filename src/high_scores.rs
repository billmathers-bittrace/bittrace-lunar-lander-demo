use std::{
    env,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use crate::{desktop::Mode, game::Course};

// Course rows and Human/Rule columns retain their v4 positions.
type Scores = [[i32; 4]; 4];
const SCORE_FILE: &str = "scores-v6.json";
const PC_SCORE_FILE: &str = "scores-v5.json";
const THREE_COURSE_FILE: &str = "scores-v4.json";

pub struct HighScores {
    scores: Scores,
    directory: Option<PathBuf>,
    pub warning: Option<String>,
}

fn slot(course: Course, player: Mode) -> (usize, usize) {
    let course = match course {
        Course::TrainingFlats => 0,
        Course::CraterRim => 1,
        Course::NeedleValley => 2,
        Course::SwitchbackBasin => 3,
    };
    let player = match player {
        Mode::Human => 0,
        Mode::Rule => 1,
        Mode::Forge => 2,
        Mode::ForgeAvr => 3,
    };
    (course, player)
}

fn read(dir: &Path) -> io::Result<Scores> {
    match File::open(dir.join(SCORE_FILE)) {
        Ok(file) => return serde_json::from_reader(file).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    match File::open(dir.join(PC_SCORE_FILE)) {
        Ok(file) => {
            // A four-course chart written before Forge live play has two
            // columns. Its values retain their slots when Forge is enabled.
            let rows: [Vec<i32>; 4] = serde_json::from_reader(file).map_err(io::Error::other)?;
            let columns = rows[0].len();
            if !matches!(columns, 2 | 3) || rows.iter().any(|row| row.len() != columns) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid course score columns.",
                ));
            }
            let mut scores = Scores::default();
            for (row, saved) in scores.iter_mut().zip(rows) {
                row[..columns].copy_from_slice(&saved);
            }
            Ok(scores)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut scores = Scores::default();
            match File::open(dir.join(THREE_COURSE_FILE)) {
                Ok(file) => {
                    let previous: [[i32; 2]; 3] =
                        serde_json::from_reader(file).map_err(io::Error::other)?;
                    for (row, old) in scores.iter_mut().zip(previous) {
                        row[..2].copy_from_slice(&old);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            Ok(scores)
        }
        Err(e) => Err(e),
    }
}

impl HighScores {
    pub fn local() -> Self {
        fn absolute_env(key: &str) -> Option<PathBuf> {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        }
        #[cfg(windows)]
        let base = absolute_env("LOCALAPPDATA");
        #[cfg(not(windows))]
        let base = absolute_env("XDG_DATA_HOME")
            .or_else(|| absolute_env("HOME").map(|p| p.join(".local/share")));
        Self::open(base.map(|p| p.join("bittrace-lunar-lander")))
    }

    fn open(directory: Option<PathBuf>) -> Self {
        let mut table = Self {
            scores: Scores::default(),
            directory,
            warning: None,
        };
        if let Some(dir) = &table.directory {
            match read(dir) {
                Ok(scores) => table.scores = scores,
                Err(e) => table.use_session_scores(e),
            }
        } else {
            table.warning = Some(
                "Could not locate the user data directory. Best scores will last for this session."
                    .into(),
            );
        }
        table
    }

    fn use_session_scores(&mut self, e: io::Error) {
        if let Some(dir) = self.directory.take() {
            self.warning = Some(format!(
                "Best scores will last for this session. Cannot use {}: {e}",
                dir.display()
            ));
        }
    }

    pub fn best(&self, course: Course, player: Mode) -> i32 {
        let (row, col) = slot(course, player);
        self.scores[row][col]
    }

    pub fn record(&mut self, course: Course, player: Mode, score: i32) -> bool {
        let (row, col) = slot(course, player);
        if let Some(dir) = &self.directory {
            match Self::save(dir, &mut self.scores, row, col, score) {
                Ok(new_best) => return new_best,
                Err(e) => self.use_session_scores(e),
            }
        }
        let new_best = score > self.scores[row][col];
        self.scores[row][col] = score.max(self.scores[row][col]);
        new_best
    }

    fn save(
        dir: &Path,
        session: &mut Scores,
        row: usize,
        col: usize,
        score: i32,
    ) -> io::Result<bool> {
        fs::create_dir_all(dir)?;
        // Keep the lock on a separate file because the JSON is atomically
        // replaced. File locks are released when a window exits or crashes.
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(Path::new(SCORE_FILE).with_extension("lock")))?;
        lock.lock()?;
        let disk = read(dir)?;
        for (local, stored) in session.iter_mut().flatten().zip(disk.into_iter().flatten()) {
            *local = (*local).max(stored);
        }
        if score <= session[row][col] {
            return Ok(false);
        }
        let mut next = *session;
        next[row][col] = score;
        let temp = dir.join(Path::new(SCORE_FILE).with_extension("tmp"));
        {
            let mut file = File::create(&temp)?;
            serde_json::to_writer(&mut file, &next).map_err(io::Error::other)?;
            file.sync_all()?;
        }
        fs::rename(temp, dir.join(SCORE_FILE))?;
        *session = next;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn unavailable_storage_keeps_session_records() {
        let mut table = HighScores::open(None);
        assert!(table.warning.is_some());
        assert!(table.record(Course::NeedleValley, Mode::Human, 500));
        assert!(!table.record(Course::NeedleValley, Mode::Human, 400));
        assert_eq!(table.best(Course::NeedleValley, Mode::Human), 500);
        assert_eq!(table.best(Course::NeedleValley, Mode::Rule), 0);
    }

    #[test]
    fn stale_windows_merge_maxima_per_player_and_course_across_relaunches() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "lander-scores-test-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let prior = dir.join("scores-v3.json");
        let prior_data = "[[2900,2900],[3150,3150],[3400,3400]]";
        fs::write(&prior, prior_data).unwrap();
        let legacy = dir.join(THREE_COURSE_FILE);
        let legacy_data = "[[1200,0],[500,350],[810,902]]";
        fs::write(&legacy, legacy_data).unwrap();
        let open = || HighScores::open(Some(dir.clone()));
        let mut a = open();
        let flats = Course::TrainingFlats;
        let rim = Course::CraterRim;
        assert_eq!(a.best(flats, Mode::Human), 1200);
        assert_eq!(a.best(Course::NeedleValley, Mode::Rule), 902);
        assert_eq!(a.best(Course::SwitchbackBasin, Mode::Human), 0);
        let pc = dir.join(PC_SCORE_FILE);
        let pc_data = "[[1200,0,1150],[500,350,0],[810,902,690],[0,0,1500]]";
        fs::write(&pc, pc_data).unwrap();
        let mut b = open();
        assert_eq!(b.best(flats, Mode::Forge), 1150);
        assert_eq!(b.best(flats, Mode::ForgeAvr), 0);
        assert!(a.record(flats, Mode::Human, 1250));
        assert!(b.record(flats, Mode::Rule, 2200));
        assert!(!b.record(flats, Mode::Human, 250));
        assert!(a.record(rim, Mode::Human, 750));
        assert!(!a.record(rim, Mode::Human, 750));
        assert!(b.record(Course::SwitchbackBasin, Mode::Rule, 1700));
        assert!(a.record(Course::SwitchbackBasin, Mode::Forge, 1600));
        assert!(b.record(Course::SwitchbackBasin, Mode::ForgeAvr, 1550));
        let fresh = open();
        assert_eq!(fresh.best(flats, Mode::Human), 1250);
        assert_eq!(fresh.best(flats, Mode::Rule), 2200);
        assert_eq!(fresh.best(rim, Mode::Human), 750);
        assert_eq!(fresh.best(rim, Mode::Rule), 350);
        assert_eq!(fresh.best(Course::NeedleValley, Mode::Human), 810);
        assert_eq!(fresh.best(Course::SwitchbackBasin, Mode::Rule), 1700);
        assert_eq!(fresh.best(Course::SwitchbackBasin, Mode::Forge), 1600);
        assert_eq!(fresh.best(Course::SwitchbackBasin, Mode::ForgeAvr), 1550);
        assert_eq!(fresh.best(Course::SwitchbackBasin, Mode::Human), 0);
        assert_eq!(fs::read_to_string(&prior).unwrap(), prior_data);
        assert_eq!(fs::read_to_string(&legacy).unwrap(), legacy_data);
        assert_eq!(fs::read_to_string(&pc).unwrap(), pc_data);
        fs::remove_file(pc).unwrap();
        fs::remove_file(legacy).unwrap();
        fs::remove_file(prior).unwrap();
        fs::remove_file(dir.join(SCORE_FILE)).unwrap();
        fs::remove_file(dir.join(Path::new(SCORE_FILE).with_extension("lock"))).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
