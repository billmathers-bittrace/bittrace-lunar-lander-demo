use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use minifb::{InputCallback, Key, ScaleMode, Window, WindowOptions};

use crate::{
    avr::{AvrPolicy, discover_port},
    features::{FeatureRow, History},
    forge_play::ForgePolicy,
    game::{Action, Course, Game, Observation, Outcome, TICKS_PER_SECOND},
    high_scores::HighScores,
    render, rule, runner,
};

pub use crate::runner::Player as Mode;

#[cfg(windows)]
#[path = "windows_display.rs"]
mod windows_display;
#[cfg(windows)]
#[path = "windows_input.rs"]
mod windows_input;

pub struct View<'a> {
    pub game: &'a Game,
    pub mode: Mode,
    pub ready: bool,
    pub paused: bool,
    /// Components that actually fired on the most recent physics tick.
    pub action: Action,
    pub anim: u32,
    pub best: i32,
    pub new_best: bool,
    pub policy_error: Option<&'a str>,
    pub connecting: bool,
    pub demo: bool,
}

#[derive(Default)]
pub struct PilotConfig {
    pub model: Option<PathBuf>,
    pub forge_exe: Option<PathBuf>,
    pub port: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ready,
    Playing,
    Paused,
}

const RESULT_HOLD: Duration = Duration::from_secs(3);

// minifb's sampled key state can miss an entire tap between two frames.
// Its callback supplies each native press/release in order.
struct KeyEvents(mpsc::Sender<(Key, bool)>);

impl InputCallback for KeyEvents {
    fn add_char(&mut self, _: u32) {}

    fn set_key_state(&mut self, key: Key, down: bool) {
        let _ = self.0.send((key, down));
    }
}

#[derive(Default)]
struct Keyboard {
    down: HashSet<Key>,
    flight_held: HashSet<Key>,
    flight_taps: HashSet<Key>,
}

#[derive(PartialEq, Eq)]
enum KeyEffect {
    None,
    Transition,
    Exit,
}

impl Keyboard {
    fn event(&mut self, cabinet: &mut Cabinet, key: Key, pressed: bool) -> KeyEffect {
        if !pressed {
            self.down.remove(&key);
            self.flight_held.remove(&key);
            return KeyEffect::None;
        }
        if !self.down.insert(key) {
            return KeyEffect::None; // Ignore repeated keydown while held.
        }
        if key == Key::Escape {
            return KeyEffect::Exit;
        }
        if cabinet.handle_key(key) {
            // Require a fresh press in a new round or after pause. Keep the
            // physical down set so an autorepeat cannot rearm an old arrow.
            self.flight_held.clear();
            self.flight_taps.clear();
            return KeyEffect::Transition;
        }
        if matches!(key, Key::Left | Key::Right | Key::Up | Key::Space)
            && cabinet.mode == Mode::Human
            && cabinet.phase == Phase::Playing
            && cabinet.flying()
        {
            self.flight_held.insert(key);
            self.flight_taps.insert(key);
        }
        KeyEffect::None
    }

    fn tick_action(&mut self) -> Action {
        let active = |key| self.flight_held.contains(&key) || self.flight_taps.contains(&key);
        let action = Action::from_input(
            active(Key::Left),
            active(Key::Right),
            active(Key::Up) || active(Key::Space),
        );
        self.flight_taps.clear();
        action
    }
}

type BoardPilot = Box<dyn FnMut(&FeatureRow) -> Result<Action, String> + Send>;
type BoardConnector = fn(&Path, Option<&str>, &Observation) -> Result<BoardPilot, String>;

fn verified_board(
    model: &Path,
    preferred: Option<&str>,
    observation: &Observation,
) -> Result<BoardPilot, String> {
    let port = discover_port(preferred)?;
    let mut board = AvrPolicy::connect(model, &port)?;
    board.verify_live_budget(observation)?;
    Ok(Box::new(move |row| Ok(board.step_row(row)?.action)))
}

struct ConnectionAttempt {
    result: mpsc::Receiver<Result<BoardPilot, String>>,
    obsolete: bool,
}

struct Cabinet {
    game: Game,
    mode: Mode,
    phase: Phase,
    demo: bool,
    result_elapsed: Duration,
    last_fired: Action,
    recorded: Vec<Action>,
    new_best: bool,
    config: PilotConfig,
    forge: Option<ForgePolicy>,
    avr: Option<BoardPilot>,
    open_board: BoardConnector,
    connecting: Option<ConnectionAttempt>,
    play_after_connection: bool,
    history: History,
    // A USB fault suspends the tick after its history was encoded. Resubmit
    // the same row on resume so one observation enters the history per tick.
    avr_pending: Option<FeatureRow>,
    policy_error: Option<String>,
}

impl Cabinet {
    fn new(course: Course, seed: u64, mode: Mode, config: PilotConfig) -> Self {
        let mut cabinet = Self {
            game: Game::new(course, seed),
            mode,
            phase: Phase::Ready,
            demo: false,
            result_elapsed: Duration::ZERO,
            last_fired: Action::Coast,
            recorded: Vec::new(),
            new_best: false,
            config,
            forge: None,
            avr: None,
            open_board: verified_board,
            connecting: None,
            play_after_connection: false,
            history: History::default(),
            avr_pending: None,
            policy_error: None,
        };
        cabinet.prepare_pilot();
        cabinet
    }

    fn restart(&mut self, phase: Phase) {
        self.game.restart();
        self.reset_round(phase);
    }

    fn reset_round(&mut self, phase: Phase) {
        self.phase = phase;
        self.result_elapsed = Duration::ZERO;
        self.last_fired = Action::Coast;
        self.recorded.clear();
        self.new_best = false;
        self.history = History::default();
        self.avr_pending = None;
        self.play_after_connection = false;
    }

    fn prepare_pilot(&mut self) {
        self.policy_error = None;
        let result = match self.mode {
            Mode::Forge if self.forge.is_none() => self.load_pc(),
            Mode::ForgeAvr if self.avr.is_none() && self.connecting.is_none() => self.connect_avr(),
            _ => Ok(()),
        };
        if let Err(reason) = result {
            self.halt_policy(reason);
        }
    }

    fn model_path(&self) -> Result<&Path, String> {
        self.config.model.as_deref().ok_or_else(|| {
            "Missing frozen model. Extract the whole ZIP so models/current/policy.json is beside the game, or use --model PATH.".into()
        })
    }

    fn load_pc(&mut self) -> Result<(), String> {
        let mut policy =
            ForgePolicy::load(self.model_path()?, self.config.forge_exe.as_deref(), false)?;
        policy.verify_live_budget(&self.game.observe())?;
        self.forge = Some(policy);
        Ok(())
    }

    fn connect_avr(&mut self) -> Result<(), String> {
        let model = self.model_path()?.to_owned();
        let preferred = self.config.port.clone();
        let observation = self.game.observe();
        let open = self.open_board;
        let (send, result) = mpsc::channel();
        thread::Builder::new()
            .name("avr-connect".into())
            .spawn(move || {
                let _ = send.send(open(&model, preferred.as_deref(), &observation));
            })
            .map_err(|e| format!("Could not start the USB connection check: {e}"))?;
        self.connecting = Some(ConnectionAttempt {
            result,
            obsolete: false,
        });
        Ok(())
    }

    fn poll_connection(&mut self) -> bool {
        let Some(worker) = &self.connecting else {
            return false;
        };
        let result = match worker.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The USB connection check stopped.".into())
            }
        };
        let obsolete = worker.obsolete;
        self.connecting = None;
        if self.mode != Mode::ForgeAvr {
            return false;
        }
        if obsolete {
            // The user left and selected AVR again. Close the previous handle
            // before opening a fresh session for the current selection.
            drop(result);
            self.prepare_pilot();
            return true;
        }
        match result {
            Ok(board) => {
                self.avr = Some(board);
                if std::mem::take(&mut self.play_after_connection) {
                    self.phase = Phase::Playing;
                }
            }
            Err(reason) => self.halt_policy(reason),
        }
        true
    }

    fn flying(&self) -> bool {
        self.game.observe().outcome == Outcome::Flying
    }

    fn pilot_ready(&self) -> bool {
        match self.mode {
            Mode::Forge => self.forge.is_some(),
            Mode::ForgeAvr => self.avr.is_some(),
            Mode::Human | Mode::Rule => true,
        }
    }

    fn demo_is_running(&self) -> bool {
        self.demo && self.phase == Phase::Playing && self.pilot_ready()
    }

    fn toggle_demo(&mut self) {
        self.demo = !self.demo;
        if !self.demo {
            self.restart(Phase::Ready);
            return;
        }
        if self.mode == Mode::Human {
            self.mode = if cfg!(all(windows, target_arch = "x86_64")) && self.config.model.is_some()
            {
                Mode::Forge
            } else {
                Mode::Rule
            };
            // Attribute scores and recordings to one pilot for the whole round.
            self.restart(Phase::Ready);
            self.prepare_pilot();
        }
        if self.pilot_ready() {
            self.phase = Phase::Playing;
        }
    }

    fn select_layout(&mut self, course: Course, seed: u64) {
        self.game = Game::new(course, seed);
        self.reset_round(if self.demo {
            Phase::Playing
        } else {
            Phase::Ready
        });
    }

    // Only terminal display time counts toward automatic advancement. A
    // successful initial USB handshake can release a demo waiting for its pilot.
    fn update_demo(&mut self, elapsed: Duration) -> bool {
        if self.demo && self.phase == Phase::Ready && self.pilot_ready() {
            self.phase = Phase::Playing;
            return true;
        }
        if !self.demo_is_running() || self.flying() {
            return false;
        }
        self.result_elapsed = self.result_elapsed.saturating_add(elapsed);
        if self.result_elapsed < RESULT_HOLD {
            return false;
        }
        self.select_layout(self.game.course(), self.game.seed().wrapping_add(1));
        true
    }

    fn lose_focus(&mut self) {
        if !self.demo && self.phase == Phase::Playing && self.flying() {
            self.phase = Phase::Paused;
        }
    }

    fn select_mode(&mut self, mode: Mode) {
        self.demo = false;
        self.avr = None;
        if let Some(worker) = &mut self.connecting {
            worker.obsolete = true;
        }
        self.mode = mode;
        self.restart(Phase::Ready);
        self.prepare_pilot();
    }

    // A transition starts a fresh timing interval. Time spent in menus, paused,
    // or in the previous round never becomes flight time in the new round.
    fn handle_key(&mut self, key: Key) -> bool {
        if key == Key::D {
            self.toggle_demo();
            return true;
        }
        if key == Key::Tab {
            self.select_mode(next_mode(self.mode));
            return true;
        }
        if self.mode == Mode::ForgeAvr && self.avr.is_none() {
            if key == Key::F {
                self.select_mode(Mode::Forge);
                return true;
            }
            if matches!(key, Key::R | Key::Enter) {
                // One request both validates the link and launches/resumes the
                // round. Further presses while checking share that attempt.
                self.play_after_connection = true;
                if self.connecting.is_none() {
                    self.prepare_pilot();
                }
                return true;
            }
            return false;
        }
        if self.policy_error.is_some() {
            if matches!(key, Key::R | Key::Enter) {
                // PC errors can advance history within a failed evaluation.
                self.restart(Phase::Ready);
                self.prepare_pilot();
                if self.pilot_ready() {
                    self.phase = Phase::Playing;
                }
                return true;
            }
            return false;
        }
        match key {
            Key::Enter if self.phase == Phase::Ready || !self.flying() => {
                self.restart(Phase::Playing);
            }
            Key::Enter if self.phase == Phase::Paused => self.phase = Phase::Playing,
            Key::R => self.restart(Phase::Playing),
            Key::P if (self.flying() || self.demo) && self.phase != Phase::Ready => {
                self.phase = if self.phase == Phase::Playing {
                    Phase::Paused
                } else {
                    Phase::Playing
                };
            }
            Key::Key1 | Key::Key2 | Key::Key3 | Key::Key4 | Key::N => {
                let course = match key {
                    Key::Key1 => Course::TrainingFlats,
                    Key::Key2 => Course::CraterRim,
                    Key::Key3 => Course::NeedleValley,
                    Key::Key4 => Course::SwitchbackBasin,
                    _ => self.game.course(),
                };
                let seed = self.game.seed().wrapping_add(u64::from(key == Key::N));
                self.select_layout(course, seed);
            }
            _ => return false,
        }
        true
    }

    fn step(&mut self, human: Action, recording: bool) -> Result<(), String> {
        let requested = match self.mode {
            Mode::Human => human,
            Mode::Rule => rule::decide(&self.game.observe()),
            Mode::Forge => self
                .forge
                .as_mut()
                .ok_or("Forge mode requires --model PATH")?
                .decide(&mut self.history, &self.game.observe())?,
            Mode::ForgeAvr => {
                let board = self
                    .avr
                    .as_mut()
                    .ok_or("No validated AVR board. Connect its USB cable and press R.")?;
                let row = self
                    .avr_pending
                    .get_or_insert_with(|| self.history.encode(&self.game.observe()));
                let action = board(row)?;
                self.avr_pending = None;
                action
            }
        };
        if recording {
            self.recorded.push(requested);
        }
        self.last_fired = self.game.step(requested);
        Ok(())
    }

    fn finish(&mut self, scores: &mut HighScores) {
        let state = self.game.observe();
        self.new_best = state.outcome == Outcome::Landed
            && scores.record(self.game.course(), self.mode, state.score);
    }

    fn halt_policy(&mut self, reason: String) {
        eprintln!(
            "{} stopped on tick {}: {reason}",
            mode_name(self.mode),
            self.game.observe().tick
        );
        match self.mode {
            Mode::Forge => self.forge = None,
            Mode::ForgeAvr => self.avr = None,
            _ => {}
        }
        if self.phase == Phase::Playing {
            self.phase = Phase::Paused;
        }
        self.last_fired = Action::Coast;
        self.play_after_connection = false;
        self.policy_error = Some(reason);
    }
}

fn next_mode(mode: Mode) -> Mode {
    match mode {
        Mode::Human => Mode::Rule,
        Mode::Rule => Mode::Forge,
        Mode::Forge => Mode::ForgeAvr,
        Mode::ForgeAvr => Mode::Human,
    }
}

pub(super) fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Human => "Human",
        Mode::Rule => "Rule (PC)",
        Mode::Forge => "Forge (PC)",
        Mode::ForgeAvr => "Forge (AVR)",
    }
}

// Fractional ticks accumulate exactly in nanoseconds x ticks/second. Clamp a
// single desktop stall (e.g. a dragged window) so restoring it is playable.
fn due_ticks(remainder: &mut u128, elapsed_ns: u128) -> usize {
    const SECOND_NS: u128 = 1_000_000_000;
    let accumulated = *remainder + elapsed_ns.min(SECOND_NS / 4) * u128::from(TICKS_PER_SECOND);
    *remainder = accumulated % SECOND_NS;
    (accumulated / SECOND_NS) as usize
}

pub fn play(
    course: Course,
    seed: u64,
    mode: Mode,
    mut record: Option<&Path>,
    config: PilotConfig,
) -> Result<(), String> {
    let mut cabinet = Cabinet::new(course, seed, mode, config);
    #[cfg(windows)]
    let _dpi = windows_display::DisplayPixels::enter();
    #[cfg(windows)]
    let mut awake = windows_display::DemoDisplay::default();
    let options = WindowOptions {
        resize: true,
        scale_mode: ScaleMode::AspectRatioStretch,
        ..WindowOptions::default()
    };
    let mut window = Window::new(
        "BitTrace Lunar Lander",
        render::WIDTH,
        render::HEIGHT,
        options,
    )
    .map_err(|e| format!("Could not open the game window. Start it in a desktop session: {e}"))?;
    #[cfg(windows)]
    {
        windows_input::install(&window)?;
        windows_display::fit_on_startup(&mut window);
    }
    window.set_target_fps(60);
    let (sender, events) = mpsc::channel();
    window.set_input_callback(Box::new(KeyEvents(sender)));
    let mut keyboard = Keyboard::default();
    let mut pixels = vec![0; render::WIDTH * render::HEIGHT];
    let mut scores = HighScores::local();
    let opened = Instant::now();
    let mut previous = opened;
    let mut remainder = 0;

    'play: while window.is_open() {
        let mut transition = cabinet.poll_connection();
        let now = Instant::now();
        let elapsed = now.duration_since(previous);
        previous = now;
        if window.is_active() {
            for (key, down) in events.try_iter() {
                match keyboard.event(&mut cabinet, key, down) {
                    KeyEffect::Exit => break 'play,
                    KeyEffect::Transition => transition = true,
                    KeyEffect::None => {}
                }
            }
        } else {
            // A release can be delivered to another app after focus moves.
            events.try_iter().for_each(drop);
            keyboard = Keyboard::default();
            cabinet.lose_focus();
        }

        if !transition {
            transition = cabinet.update_demo(elapsed);
        }
        if transition || cabinet.phase != Phase::Playing || !cabinet.flying() {
            remainder = 0;
            if transition {
                // Validation and menu work belong to the old timing interval.
                previous = Instant::now();
            }
        } else {
            for _ in 0..due_ticks(&mut remainder, elapsed.as_nanos()) {
                if let Err(reason) = cabinet.step(keyboard.tick_action(), record.is_some()) {
                    cabinet.halt_policy(reason);
                    remainder = 0;
                    break;
                }
                if !cabinet.flying() {
                    cabinet.finish(&mut scores);
                    if let Some(path) = record.take() {
                        runner::save_round(
                            path,
                            cabinet.game.course(),
                            cabinet.game.seed(),
                            cabinet.mode,
                            &cabinet.recorded,
                        )?;
                        println!("Saved round to {}", path.display());
                    }
                    break;
                }
            }
        }

        if let Some(message) = scores.warning.take() {
            eprintln!("{message}");
            window.set_title("BitTrace Lunar Lander - best scores last for this session");
        }
        #[cfg(windows)]
        awake.set_active(cabinet.demo_is_running());
        render::render(
            &mut pixels,
            &View {
                game: &cabinet.game,
                mode: cabinet.mode,
                ready: cabinet.phase == Phase::Ready,
                paused: cabinet.phase == Phase::Paused,
                action: cabinet.last_fired,
                anim: (now.duration_since(opened).as_millis() * 60 / 1000) as u32,
                best: scores.best(cabinet.game.course(), cabinet.mode),
                new_best: cabinet.new_best,
                policy_error: cabinet.policy_error.as_deref(),
                connecting: cabinet.mode == Mode::ForgeAvr && cabinet.connecting.is_some(),
                demo: cabinet.demo,
            },
        );
        window
            .update_with_buffer(&pixels, render::WIDTH, render::HEIGHT)
            .map_err(|e| format!("Could not update the game window: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for_usb(cabinet: &mut Cabinet) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while cabinet.connecting.is_some() {
            cabinet.poll_connection();
            assert!(
                Instant::now() < deadline,
                "test USB worker failed to return"
            );
            thread::yield_now();
        }
    }

    fn unplug_after_first_move(
        _: &Path,
        _: Option<&str>,
        _: &Observation,
    ) -> Result<BoardPilot, String> {
        let mut first = true;
        Ok(Box::new(move |_| {
            if std::mem::take(&mut first) {
                Ok(Action::ThrustRight)
            } else {
                Err("USB unplugged".into())
            }
        }))
    }

    fn restored_link(
        _: &Path,
        _: Option<&str>,
        suspended: &Observation,
    ) -> Result<BoardPilot, String> {
        let mut history = History::default();
        history.encode(&Game::new(Course::TrainingFlats, 7).observe());
        let expected = history.encode(suspended);
        Ok(Box::new(move |row| {
            if *row == expected {
                Ok(Action::RotateLeft)
            } else {
                Err("Reconnected board received a different suspended tick.".into())
            }
        }))
    }

    fn unplug_in_flight(model: PathBuf) -> Cabinet {
        let config = PilotConfig {
            model: Some(model),
            ..PilotConfig::default()
        };
        let mut cabinet = Cabinet::new(Course::TrainingFlats, 7, Mode::Human, config);
        cabinet.open_board = unplug_after_first_move;
        cabinet.select_mode(Mode::ForgeAvr);
        wait_for_usb(&mut cabinet);
        assert!(cabinet.handle_key(Key::Enter));
        cabinet.step(Action::Coast, true).unwrap();
        let error = cabinet.step(Action::Coast, true).unwrap_err();
        cabinet.halt_policy(error);
        assert!(cabinet.avr.is_none());
        assert!(cabinet.avr_pending.is_some());
        assert_eq!(cabinet.game.observe().tick, 1);
        cabinet
    }

    #[test]
    fn unplug_and_retry_resumes_once_on_the_exact_suspended_input() {
        for retry in [Key::R, Key::Enter] {
            let mut cabinet = unplug_in_flight(PathBuf::from("test-policy"));
            let at_fault = cabinet.game.observe();
            cabinet.open_board = restored_link;
            assert!(cabinet.handle_key(retry));
            // A second press while checking shares the same attempt.
            assert!(cabinet.handle_key(retry));
            assert_eq!(cabinet.game.observe(), at_fault);
            wait_for_usb(&mut cabinet);
            assert!(cabinet.phase == Phase::Playing);
            assert!(cabinet.policy_error.is_none());
            cabinet.step(Action::Coast, true).unwrap();
            assert_eq!(cabinet.game.observe().tick, 2);
            assert_eq!(cabinet.recorded, [Action::ThrustRight, Action::RotateLeft]);
            assert!(cabinet.avr_pending.is_none());
        }
    }

    #[test]
    fn returning_to_avr_ignores_old_usb_session_and_queues_launch_on_the_fresh_one() {
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            7,
            Mode::ForgeAvr,
            PilotConfig::default(),
        );
        let (old, result) = mpsc::channel();
        cabinet.connecting = Some(ConnectionAttempt {
            result,
            obsolete: false,
        });
        cabinet.policy_error = None;
        cabinet.config.model = Some(PathBuf::from("test-policy"));
        cabinet.open_board = unplug_after_first_move;
        assert!(cabinet.handle_key(Key::F));
        assert_eq!(cabinet.mode, Mode::Forge);
        assert!(cabinet.handle_key(Key::Tab));
        assert_eq!(cabinet.mode, Mode::ForgeAvr);
        assert!(cabinet.handle_key(Key::Enter));
        assert!(old.send(Ok(Box::new(|_| Ok(Action::RotateLeft)))).is_ok());
        wait_for_usb(&mut cabinet);
        assert!(cabinet.phase == Phase::Playing);
        cabinet.step(Action::Coast, true).unwrap();
        assert_eq!(cabinet.recorded, [Action::ThrustRight]);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires the locally installed frozen Windows policy"]
    fn real_forge_pc_flies_while_a_replug_request_is_pending() {
        let model = std::env::var_os("BITTRACE_TEST_MODEL")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("models-local/current/policy.json")
            });
        let mut cabinet = unplug_in_flight(model);
        let (old, result) = mpsc::channel();
        cabinet.connecting = Some(ConnectionAttempt {
            result,
            obsolete: false,
        });
        cabinet.policy_error = None;
        assert!(cabinet.handle_key(Key::F));
        assert_eq!(cabinet.mode, Mode::Forge);
        assert!(cabinet.forge.is_some(), "{:?}", cabinet.policy_error);
        assert!(cabinet.phase == Phase::Ready);
        assert!(cabinet.handle_key(Key::Enter));
        cabinet.step(Action::Coast, true).unwrap();
        assert!(old.send(Err("Disconnected old USB session".into())).is_ok());
        cabinet.poll_connection();
        assert!(cabinet.policy_error.is_none());
        while cabinet.flying() {
            cabinet.step(Action::Coast, true).unwrap();
        }
        assert_eq!(cabinet.recorded.len(), cabinet.game.observe().tick as usize);
    }

    #[test]
    fn demo_from_human_starts_a_fresh_automated_round_and_ignores_held_d() {
        let mut cabinet = Cabinet::new(
            Course::NeedleValley,
            37,
            Mode::Human,
            PilotConfig::default(),
        );
        let mut keys = Keyboard::default();
        cabinet.handle_key(Key::Enter);
        cabinet.step(Action::ThrustLeft, true).unwrap();
        assert!(keys.event(&mut cabinet, Key::D, true) == KeyEffect::Transition);
        assert_eq!(cabinet.mode, Mode::Rule);
        assert_eq!(cabinet.game.observe().tick, 0);
        assert!(cabinet.recorded.is_empty());
        assert!(keys.event(&mut cabinet, Key::D, true) == KeyEffect::None);
        assert!(cabinet.demo_is_running());
        cabinet.lose_focus();
        assert!(cabinet.demo_is_running());
        assert!(cabinet.handle_key(Key::Key4));
        assert_eq!(cabinet.game.course(), Course::SwitchbackBasin);
        assert_eq!(cabinet.game.seed(), 37);
        assert!(cabinet.demo_is_running());
        keys.event(&mut cabinet, Key::D, false);
        keys.event(&mut cabinet, Key::D, true);
        assert!(!cabinet.demo);
        assert!(cabinet.phase == Phase::Ready);
        assert_eq!(cabinet.mode, Mode::Rule);
        cabinet.handle_key(Key::Enter);
        cabinet.lose_focus();
        assert!(cabinet.phase == Phase::Paused);
    }

    #[test]
    fn configured_windows_showcase_selects_forge_and_surfaces_a_bad_model() {
        let config = PilotConfig {
            model: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")),
            ..PilotConfig::default()
        };
        let mut cabinet = Cabinet::new(Course::TrainingFlats, 0, Mode::Human, config);
        cabinet.handle_key(Key::D);
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(cabinet.mode, Mode::Forge);
            assert!(cabinet.policy_error.is_some());
            assert!(!cabinet.demo_is_running());
            assert!(!cabinet.update_demo(Duration::from_secs(10)));
            assert_eq!(cabinet.game.observe().tick, 0);
        } else {
            assert_eq!(cabinet.mode, Mode::Rule);
            assert!(cabinet.demo_is_running());
        }
    }

    #[test]
    fn a_demo_keeps_its_active_round_and_holds_both_results_for_unpaused_time() {
        for win in [true, false] {
            let mut cabinet =
                Cabinet::new(Course::TrainingFlats, 7, Mode::Rule, PilotConfig::default());
            cabinet.handle_key(Key::Enter);
            cabinet.step(Action::Coast, true).unwrap();
            if win {
                // Enable demo on a selected pilot in flight.
                cabinet.handle_key(Key::D);
                assert_eq!(cabinet.game.observe().tick, 1);
                assert_eq!(cabinet.recorded.len(), 1);
            }
            while cabinet.flying() {
                if win {
                    cabinet.step(Action::Coast, true).unwrap();
                } else {
                    cabinet.game.step(Action::Coast);
                }
            }
            if !win {
                // Enable demo on an already completed crash.
                cabinet.handle_key(Key::D);
            }
            let result = cabinet.game.observe();
            assert_eq!(result.outcome == Outcome::Landed, win);
            assert!(!cabinet.update_demo(Duration::from_millis(1500)));
            cabinet.handle_key(Key::P);
            assert!(!cabinet.update_demo(Duration::from_secs(60)));
            cabinet.handle_key(Key::P);
            assert!(!cabinet.update_demo(Duration::from_millis(1499)));
            assert_eq!(cabinet.game.observe(), result);
            assert!(cabinet.update_demo(Duration::from_millis(1)));
            assert_eq!(cabinet.mode, Mode::Rule);
            assert_eq!(cabinet.game.course(), Course::TrainingFlats);
            assert_eq!(cabinet.game.seed(), 8);
            assert_eq!(cabinet.game.observe().tick, 0);
            assert!(cabinet.recorded.is_empty());
            assert!(cabinet.demo_is_running());
        }
    }

    #[test]
    fn a_demo_never_launches_or_changes_pilots_during_a_forge_fault() {
        for mode in [Mode::Forge, Mode::ForgeAvr] {
            let mut cabinet = Cabinet::new(Course::TrainingFlats, 23, mode, PilotConfig::default());
            let reason = cabinet.policy_error.clone();
            assert!(reason.is_some());
            cabinet.handle_key(Key::D);
            assert!(cabinet.demo);
            assert!(!cabinet.demo_is_running());
            assert!(!cabinet.update_demo(Duration::from_secs(90)));
            assert_eq!(cabinet.game.seed(), 23);
            assert_eq!(cabinet.mode, mode);
            cabinet.handle_key(Key::D);
            assert!(!cabinet.demo);
            assert!(cabinet.phase == Phase::Ready);
            assert_eq!(cabinet.policy_error, reason);
            assert!(cabinet.handle_key(Key::Enter));
            assert!(cabinet.policy_error.is_some());
        }
    }

    #[test]
    fn taps_between_frames_launch_and_apply_one_flight_tick() {
        let (tx, events) = mpsc::channel();
        let mut callback = KeyEvents(tx);
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            7,
            Mode::Human,
            PilotConfig::default(),
        );
        let mut keys = Keyboard::default();
        for key in [Key::Enter, Key::Right, Key::Up] {
            callback.set_key_state(key, true);
            callback.set_key_state(key, false);
        }
        for (key, down) in events.try_iter() {
            keys.event(&mut cabinet, key, down);
        }
        assert!(cabinet.phase == Phase::Playing);
        assert_eq!(keys.tick_action(), Action::ThrustRight);
        assert_eq!(keys.tick_action(), Action::Coast);
    }

    #[test]
    fn repeats_do_not_toggle_modes_or_carry_held_thrust_into_a_new_round() {
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            0,
            Mode::Human,
            PilotConfig::default(),
        );
        let mut keys = Keyboard::default();
        keys.event(&mut cabinet, Key::Enter, true);
        keys.event(&mut cabinet, Key::Up, true);
        assert_eq!(keys.tick_action(), Action::Thrust);
        assert_eq!(keys.tick_action(), Action::Thrust);
        keys.event(&mut cabinet, Key::Tab, true);
        keys.event(&mut cabinet, Key::Tab, true);
        assert_eq!(cabinet.mode, Mode::Rule);
        for _ in 0..3 {
            keys.event(&mut cabinet, Key::Tab, false);
            keys.event(&mut cabinet, Key::Tab, true);
        }
        assert_eq!(cabinet.mode, Mode::Human);
        keys.event(&mut cabinet, Key::R, true);
        keys.event(&mut cabinet, Key::Up, true);
        assert_eq!(keys.tick_action(), Action::Coast);
        keys.event(&mut cabinet, Key::Up, false);
        keys.event(&mut cabinet, Key::Up, true);
        assert_eq!(keys.tick_action(), Action::Thrust);
    }

    #[test]
    fn either_engine_key_can_tap_or_stay_held_while_rotating() {
        for (first, second) in [(Key::Space, Key::Up), (Key::Up, Key::Space)] {
            let mut cabinet = Cabinet::new(
                Course::TrainingFlats,
                0,
                Mode::Human,
                PilotConfig::default(),
            );
            let mut keys = Keyboard::default();
            keys.event(&mut cabinet, Key::Enter, true);
            keys.event(&mut cabinet, Key::Left, true);
            keys.event(&mut cabinet, first, true);
            keys.event(&mut cabinet, first, false);
            assert_eq!(keys.tick_action(), Action::ThrustLeft);
            assert_eq!(keys.tick_action(), Action::RotateLeft);
            keys.event(&mut cabinet, first, true);
            keys.event(&mut cabinet, second, true);
            assert_eq!(keys.tick_action(), Action::ThrustLeft);
            keys.event(&mut cabinet, first, false);
            assert_eq!(keys.tick_action(), Action::ThrustLeft);
            keys.event(&mut cabinet, second, false);
            assert_eq!(keys.tick_action(), Action::RotateLeft);
        }
    }

    #[test]
    fn retry_and_course_selection_clear_the_round_record_indicator() {
        for key in [Key::R, Key::Key2, Key::Tab, Key::N] {
            let mut cabinet = Cabinet::new(
                Course::TrainingFlats,
                0,
                Mode::Human,
                PilotConfig::default(),
            );
            cabinet.new_best = true;
            assert!(cabinet.handle_key(key));
            assert!(!cabinet.new_best);
        }
    }

    #[test]
    fn fourth_course_key_selects_basin_and_keeps_mode_and_seed() {
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            17,
            Mode::Rule,
            PilotConfig::default(),
        );
        cabinet.handle_key(Key::Enter);
        assert!(cabinet.handle_key(Key::Key4));
        assert_eq!(cabinet.game.course(), Course::SwitchbackBasin);
        assert_eq!(cabinet.game.seed(), 17);
        assert_eq!(cabinet.mode, Mode::Rule);
        assert!(cabinet.phase == Phase::Ready);
    }

    #[test]
    fn both_forge_modes_are_selectable_offline_with_a_visible_fault_and_retry() {
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            0,
            Mode::Human,
            PilotConfig::default(),
        );
        for expected in [Mode::Rule, Mode::Forge, Mode::ForgeAvr, Mode::Human] {
            assert!(cabinet.handle_key(Key::Tab));
            assert_eq!(cabinet.mode, expected);
            if matches!(expected, Mode::Forge | Mode::ForgeAvr) {
                assert!(cabinet.policy_error.as_deref().unwrap().contains("--model"));
                assert!(cabinet.handle_key(Key::R));
                assert!(cabinet.handle_key(Key::Enter));
                for key in [Key::P, Key::Up] {
                    assert!(!cabinet.handle_key(key));
                }
                assert!(cabinet.phase == Phase::Ready);
                assert!(cabinet.policy_error.is_some());
                assert_eq!(cabinet.game.observe().tick, 0);
            } else {
                assert!(cabinet.policy_error.is_none());
            }
        }
        assert!(cabinet.handle_key(Key::Enter));
        cabinet.step(Action::Thrust, true).unwrap();
        assert_eq!(cabinet.game.observe().tick, 1);
    }

    #[test]
    fn slow_usb_check_never_launches_or_overwrites_a_different_pilot() {
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            0,
            Mode::ForgeAvr,
            PilotConfig::default(),
        );
        let (reply, pending) = mpsc::channel();
        cabinet.policy_error = None;
        cabinet.connecting = Some(ConnectionAttempt {
            result: pending,
            obsolete: false,
        });
        cabinet.poll_connection();
        cabinet.handle_key(Key::D);
        assert!(cabinet.demo);
        assert!(!cabinet.update_demo(Duration::from_secs(60)));
        assert!(!cabinet.demo_is_running());
        cabinet.handle_key(Key::D);
        assert!(!cabinet.demo);
        assert!(cabinet.connecting.is_some());
        assert!(cabinet.handle_key(Key::Enter));
        assert!(cabinet.handle_key(Key::R));
        assert_eq!(cabinet.game.observe().tick, 0);
        assert!(cabinet.handle_key(Key::Tab));
        assert_eq!(cabinet.mode, Mode::Human);
        assert!(cabinet.handle_key(Key::Enter));
        assert!(reply.send(Err("USB detached".into())).is_ok());
        cabinet.poll_connection();
        assert!(cabinet.connecting.is_none());
        assert!(cabinet.policy_error.is_none());
        cabinet.step(Action::Coast, true).unwrap();
        assert_eq!(cabinet.game.observe().tick, 1);
    }

    #[test]
    fn mid_flight_usb_fault_keeps_the_requested_tick_until_reconnect() {
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            0,
            Mode::Human,
            PilotConfig::default(),
        );
        cabinet.handle_key(Key::Enter);
        cabinet.step(Action::Thrust, true).unwrap();
        cabinet.mode = Mode::ForgeAvr;
        let frozen = cabinet.game.observe();
        let row = cabinet.history.encode(&frozen);
        cabinet.avr_pending = Some(row);
        cabinet.halt_policy("USB disconnected".into());
        assert!(cabinet.phase == Phase::Paused);
        assert!(!cabinet.handle_key(Key::P));
        assert!(cabinet.handle_key(Key::R));
        assert_eq!(cabinet.game.observe(), frozen);
        assert_eq!(cabinet.avr_pending, Some(row));
        assert_eq!(cabinet.recorded, [Action::Thrust]);
        assert_eq!(cabinet.last_fired, Action::Coast);
        cabinet.handle_key(Key::Tab);
        assert!(cabinet.avr_pending.is_none());
        assert_eq!(cabinet.mode, Mode::Human);
    }

    #[test]
    fn last_jet_pulse_fires_and_replay_keeps_the_next_unfulfilled_request() {
        let course = Course::TrainingFlats;
        let mut cabinet = Cabinet::new(course, 0, Mode::Human, PilotConfig::default());
        cabinet.handle_key(Key::Enter);
        // Alternate short turns and arrest drift vertically to drain the jets
        // without landing first. The four-tick pattern cancels angle and spin.
        for i in 0..course.turn_capacity() {
            let right = matches!(i % 4, 0 | 3);
            let requested = Action::from_input(!right, right, cabinet.game.observe().vy > 0);
            cabinet.step(requested, true).unwrap();
            assert_eq!(cabinet.last_fired, requested);
        }
        let state = cabinet.game.observe();
        assert_eq!(state.outcome, Outcome::Flying);
        assert_eq!(state.turn_fuel, 0);
        assert!(state.fuel > 0 && cabinet.last_fired.rotation() != 0);
        cabinet.step(Action::ThrustRight, true).unwrap();
        assert_eq!(cabinet.last_fired, Action::Thrust);
        assert_eq!(cabinet.recorded.last(), Some(&Action::ThrustRight));
    }

    #[test]
    fn ticks_are_independent_of_normal_render_intervals() {
        for (frames, ns) in [(4, 250_000_000), (50, 20_000_000), (125, 8_000_000)] {
            let mut rem = 0;
            let ticks: usize = (0..frames).map(|_| due_ticks(&mut rem, ns)).sum();
            assert_eq!(ticks, TICKS_PER_SECOND as usize);
            assert_eq!(rem, 0);
        }
    }

    #[test]
    fn instant_retry_discards_previous_input_and_partial_recording() {
        let mut cabinet = Cabinet::new(
            Course::TrainingFlats,
            7,
            Mode::Human,
            PilotConfig::default(),
        );
        cabinet.handle_key(Key::Enter);
        cabinet.step(Action::ThrustRight, true).unwrap();
        assert_eq!(cabinet.recorded.len(), 1);
        cabinet.handle_key(Key::R);
        assert!(cabinet.phase == Phase::Playing);
        assert_eq!(cabinet.game.observe().tick, 0);
        assert_eq!(cabinet.last_fired, Action::Coast);
        assert!(cabinet.recorded.is_empty());
    }
}
